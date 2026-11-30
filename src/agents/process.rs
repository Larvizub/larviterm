//! Inspección de procesos de macOS (libproc y sysctl), sin lanzar `ps`.

use std::ffi::c_void;
use std::mem::{MaybeUninit, size_of};
use std::os::fd::RawFd;
use std::path::PathBuf;
use std::sync::OnceLock;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProcessInfo {
    pub pid: i32,
    pub args: Vec<String>,
    pub started_ms: i64,
    /// Tiempo total de CPU consumido, en milisegundos.
    pub cpu_ms: u64,
    pub memory: u64,
}

/// Grupo de procesos en primer plano del terminal.
pub fn foreground_group(fd: RawFd) -> Option<i32> {
    let pgid = unsafe { libc::tcgetpgrp(fd) };
    (pgid > 0).then_some(pgid)
}

fn list_pids(f: impl Fn(*mut c_void, i32) -> i32) -> Vec<i32> {
    let mut pids = vec![0i32; 256];
    let bytes = (pids.len() * size_of::<i32>()) as i32;
    let n = f(pids.as_mut_ptr().cast(), bytes).max(0) as usize;
    pids.truncate(n);
    pids.retain(|p| *p > 0);
    pids
}

/// PID de todos los miembros de un grupo, con el líder primero.
pub fn group_members(pgid: i32) -> Vec<i32> {
    let mut pids = list_pids(|buf, size| unsafe { libc::proc_listpgrppids(pgid, buf, size) });
    pids.sort_by_key(|p| (*p != pgid, *p));
    if pids.is_empty() {
        pids.push(pgid);
    }
    pids
}

/// Argumentos completos de un proceso, vía `KERN_PROCARGS2`.
pub fn arguments(pid: i32) -> Option<Vec<String>> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut size: libc::size_t = 0;
    unsafe {
        if libc::sysctl(
            mib.as_mut_ptr(),
            3,
            std::ptr::null_mut(),
            &mut size,
            std::ptr::null_mut(),
            0,
        ) != 0
        {
            return None;
        }
        let mut buf = vec![0u8; size];
        if libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buf.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        ) != 0
        {
            return None;
        }
        buf.truncate(size);
        parse_procargs(&buf)
    }
}

/// Formato: argc (i32) · ruta del ejecutable · relleno de ceros · argv… · entorno.
fn parse_procargs(buf: &[u8]) -> Option<Vec<String>> {
    let argc = i32::from_ne_bytes(buf.get(..4)?.try_into().ok()?);
    let rest = &buf[4..];
    let exe_end = rest.iter().position(|b| *b == 0)?;
    let args_start = exe_end + rest[exe_end..].iter().position(|b| *b != 0)?;
    Some(
        rest[args_start..]
            .split(|b| *b == 0)
            .take(argc.max(0) as usize)
            .map(|s| String::from_utf8_lossy(s).into_owned())
            .collect(),
    )
}

fn pid_info<T>(pid: i32, flavor: i32) -> Option<T> {
    let mut info = MaybeUninit::<T>::zeroed();
    let size = size_of::<T>() as i32;
    let n = unsafe { libc::proc_pidinfo(pid, flavor, 0, info.as_mut_ptr().cast(), size) };
    (n == size).then(|| unsafe { info.assume_init() })
}

fn timebase() -> f64 {
    static RATIO: OnceLock<f64> = OnceLock::new();
    *RATIO.get_or_init(|| {
        #[allow(deprecated)]
        let mut info = MaybeUninit::<libc::mach_timebase_info>::zeroed();
        #[allow(deprecated)]
        unsafe {
            libc::mach_timebase_info(info.as_mut_ptr());
            let info = info.assume_init();
            info.numer as f64 / info.denom.max(1) as f64
        }
    })
}

pub fn info(pid: i32) -> Option<ProcessInfo> {
    let bsd: libc::proc_bsdinfo = pid_info(pid, libc::PROC_PIDTBSDINFO)?;
    let task: Option<libc::proc_taskinfo> = pid_info(pid, libc::PROC_PIDTASKINFO);
    let (cpu_ms, memory) = task
        .map(|t| {
            let ticks = (t.pti_total_user + t.pti_total_system) as f64;
            ((ticks * timebase() / 1e6) as u64, t.pti_resident_size)
        })
        .unwrap_or_default();
    Some(ProcessInfo {
        pid,
        args: arguments(pid).unwrap_or_default(),
        started_ms: bsd.pbi_start_tvsec as i64 * 1000 + bsd.pbi_start_tvusec as i64 / 1000,
        cpu_ms,
        memory,
    })
}

/// Directorio de trabajo actual de un proceso.
pub fn cwd(pid: i32) -> Option<PathBuf> {
    let info: libc::proc_vnodepathinfo = pid_info(pid, libc::PROC_PIDVNODEPATHINFO)?;
    let raw = unsafe {
        std::slice::from_raw_parts(
            (&raw const info.pvi_cdir.vip_path).cast::<u8>(),
            size_of_val(&info.pvi_cdir.vip_path),
        )
    };
    let end = raw.iter().position(|b| *b == 0).unwrap_or(raw.len());
    (end > 0).then(|| PathBuf::from(String::from_utf8_lossy(&raw[..end]).into_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_procargs_layout() {
        let mut buf = 2i32.to_ne_bytes().to_vec();
        buf.extend(b"/bin/x\0\0\0\0claude\0--resume\0HOME=/h\0");
        assert_eq!(parse_procargs(&buf).unwrap(), vec!["claude", "--resume"]);
        assert!(parse_procargs(&[1, 2]).is_none());
    }

    #[test]
    fn inspects_itself() {
        let me = std::process::id() as i32;
        let i = info(me).unwrap();
        assert!(!i.args.is_empty());
        assert!(i.memory > 1_000_000);
        let age = chrono::Utc::now().timestamp_millis() - i.started_ms;
        assert!((0..600_000).contains(&age), "{age}");
        assert_eq!(cwd(me).unwrap(), std::env::current_dir().unwrap());
        let pgid = unsafe { libc::getpgrp() };
        assert!(group_members(pgid).contains(&me));
        assert!(info(0x7fff_0000).is_none());
    }
}
