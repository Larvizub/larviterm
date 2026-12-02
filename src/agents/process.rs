//! Inspección de procesos sin lanzar `ps`: libproc y sysctl en macOS, la API de
//! procesos de Windows (vía `sysinfo`) en Windows.

use std::path::PathBuf;

#[cfg(target_os = "macos")]
pub use mac::*;
#[cfg(windows)]
pub use win::*;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProcessInfo {
    pub pid: i32,
    pub args: Vec<String>,
    pub started_ms: i64,
    /// Tiempo total de CPU consumido, en milisegundos.
    pub cpu_ms: u64,
    pub memory: u64,
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use std::ffi::c_void;
    use std::mem::{MaybeUninit, size_of};
    use std::os::fd::RawFd;
    use std::sync::OnceLock;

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
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::collections::{HashMap, VecDeque};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

    struct Table {
        system: System,
        listed: Option<Instant>,
    }

    /// Una sola tabla para toda la app.
    fn with_table<R>(f: impl FnOnce(&mut Table) -> Option<R>) -> Option<R> {
        static TABLE: Mutex<Option<Table>> = Mutex::new(None);
        let mut guard = TABLE.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            *guard = Some(Table {
                system: System::new().ok()?,
                listed: None,
            });
        }
        guard.as_mut().and_then(f)
    }

    /// La lista completa se renueva como mucho cada medio segundo aunque haya
    /// muchos paneles que inspeccionar.
    fn list(t: &mut Table) {
        if t.listed
            .is_some_and(|at| at.elapsed() < Duration::from_millis(500))
        {
            return;
        }
        t.system.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing(),
        );
        t.listed = Some(Instant::now());
    }

    /// Lo que corre en el panel: los descendientes del shell, con sus hijos
    /// directos delante. Sin ninguno, el propio shell (está en el prompt).
    pub fn group_members(shell: i32) -> Vec<i32> {
        let found = with_table(|t| {
            list(t);
            let mut children: HashMap<Pid, Vec<Pid>> = HashMap::new();
            for (pid, p) in t.system.processes() {
                if let Some(parent) = p.parent() {
                    children.entry(parent).or_default().push(*pid);
                }
            }
            let mut out: Vec<i32> = Vec::new();
            let mut queue = VecDeque::from([Pid::from_u32(shell as u32)]);
            while let Some(pid) = queue.pop_front() {
                let mut kids = children.get(&pid).cloned().unwrap_or_default();
                kids.sort();
                for child in kids {
                    let id = child.as_u32() as i32;
                    // Un PID reutilizado podría cerrar un ciclo.
                    if id != shell && !out.contains(&id) && out.len() < 256 {
                        out.push(id);
                        queue.push_back(child);
                    }
                }
            }
            Some(out)
        });
        match found {
            Some(out) if !out.is_empty() => out,
            _ => vec![shell],
        }
    }

    pub fn info(pid: i32) -> Option<ProcessInfo> {
        let id = Pid::from_u32(pid as u32);
        with_table(|t| {
            t.system.refresh_processes_specifics(
                ProcessesToUpdate::Some(&[id]),
                false,
                ProcessRefreshKind::nothing()
                    .with_cmd(UpdateKind::OnlyIfNotSet)
                    .with_cpu()
                    .with_memory(),
            );
            let p = t.system.process(id)?;
            Some(ProcessInfo {
                pid,
                args: p
                    .cmd()
                    .iter()
                    .map(|a| a.to_string_lossy().into_owned())
                    .collect(),
                started_ms: p.start_time() as i64 * 1000,
                cpu_ms: p.accumulated_cpu_time(),
                memory: p.memory(),
            })
        })
    }

    /// Directorio de trabajo actual de un proceso.
    pub fn cwd(pid: i32) -> Option<PathBuf> {
        let id = Pid::from_u32(pid as u32);
        with_table(|t| {
            t.system.refresh_processes_specifics(
                ProcessesToUpdate::Some(&[id]),
                false,
                ProcessRefreshKind::nothing().with_cwd(UpdateKind::Always),
            );
            t.system
                .process(id)?
                .cwd()
                .filter(|p| !p.as_os_str().is_empty())
                .map(PathBuf::from)
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn inspects_itself() {
            let me = std::process::id() as i32;
            let i = info(me).unwrap();
            assert!(!i.args.is_empty());
            assert!(i.memory > 1_000_000);
            let age = chrono::Utc::now().timestamp_millis() - i.started_ms;
            assert!((0..600_000).contains(&age), "{age}");
            assert_eq!(cwd(me).unwrap(), std::env::current_dir().unwrap());
            assert!(info(0x7fff_0000).is_none());
        }

        #[test]
        fn children_come_from_the_tree() {
            let mut child = std::process::Command::new("cmd")
                .args(["/C", "ping -n 30 127.0.0.1 > NUL"])
                .spawn()
                .unwrap();
            std::thread::sleep(Duration::from_millis(700));
            let members = group_members(std::process::id() as i32);
            child.kill().unwrap();
            child.wait().unwrap();
            assert!(members.contains(&(child.id() as i32)), "{members:?}");
        }
    }
}
