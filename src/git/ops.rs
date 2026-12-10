//! Operaciones que cambian el repositorio.

use super::status::{Operation, Status};
use super::{Git, GitError, Result};

/// Divide listas largas para no superar el límite de argumentos del sistema.
const CHUNK: usize = 400;

fn with_paths(git: &Git, args: &[&str], paths: &[String]) -> Result<()> {
    for chunk in paths.chunks(CHUNK) {
        let mut full = args.to_vec();
        full.push("--");
        full.extend(chunk.iter().map(String::as_str));
        git.run(&full)?;
    }
    Ok(())
}

pub fn stage(git: &Git, paths: &[String]) -> Result<()> {
    with_paths(git, &["add", "-A"], paths)
}

pub fn stage_all(git: &Git) -> Result<()> {
    git.run(&["add", "-A"]).map(|_| ())
}

pub fn unstage(git: &Git, paths: &[String]) -> Result<()> {
    if git
        .query(&["rev-parse", "--verify", "-q", "HEAD"])
        .is_none()
    {
        // Antes del primer commit no hay con qué restaurar.
        return with_paths(git, &["rm", "-q", "-r", "--cached"], paths);
    }
    with_paths(git, &["restore", "--staged"], paths)
}

/// Devuelve archivos con seguimiento a como están en el índice.
pub fn discard(git: &Git, paths: &[String]) -> Result<()> {
    with_paths(git, &["restore", "--worktree"], paths)
}

pub fn commit(git: &Git, message: &str, amend: bool) -> Result<()> {
    let mut args = vec!["commit", "-F", "-"];
    if amend {
        args.push("--amend");
    }
    git.run_input(&args, message.as_bytes()).map(|_| ())
}

/// Commit solo de esas rutas, tal como están en disco: lo preparado de otras
/// rutas sigue preparado y el resto no se toca. `untracked` son las que git
/// aún no sigue (también deben ir en `paths`).
pub fn commit_only(git: &Git, message: &str, paths: &[String], untracked: &[String]) -> Result<()> {
    if paths.is_empty() {
        return Err(GitError::new("No hay archivos para el commit."));
    }
    // Las rutas van por la entrada estándar, sin límite de longitud, y se toman
    // al pie de la letra: `[id].tsx` no es un patrón.
    let from_stdin = ["--pathspec-from-file=-", "--pathspec-file-nul"];
    if !untracked.is_empty() {
        // `commit --only` solo acepta rutas que git ya conoce.
        let mut args = vec!["--literal-pathspecs", "add"];
        args.extend(from_stdin);
        git.run_input(&args, &nul_list(untracked))?;
    }
    let mut args = vec!["--literal-pathspecs", "commit", "--only", "-m", message];
    args.extend(from_stdin);
    let result = git.run_input(&args, &nul_list(paths));
    if result.is_err() && !untracked.is_empty() {
        // Que un hook que falla no deje preparados archivos que no lo estaban.
        let has_head = git
            .query(&["rev-parse", "--verify", "-q", "HEAD"])
            .is_some();
        let mut args = if has_head {
            vec!["--literal-pathspecs", "restore", "--staged"]
        } else {
            vec!["--literal-pathspecs", "rm", "-q", "--cached"]
        };
        args.extend(from_stdin);
        let _ = git.run_input(&args, &nul_list(untracked));
    }
    result.map(|_| ())
}

fn nul_list(paths: &[String]) -> Vec<u8> {
    paths.iter().flat_map(|p| p.bytes().chain([0])).collect()
}

pub fn last_message(git: &Git) -> Option<String> {
    git.query(&["log", "-1", "--format=%B"])
}

/// `true` si el último commit ya está en algún remoto.
pub fn last_is_pushed(git: &Git) -> bool {
    git.query(&["branch", "-r", "--contains", "HEAD"]).is_some()
}

pub fn fetch(git: &Git) -> Result<()> {
    git.run_remote(&["fetch", "--all", "--prune"]).map(|_| ())
}

pub fn push(git: &Git, status: &Status) -> Result<()> {
    if status.head.upstream.is_some() && !status.head.upstream_gone {
        return git.run_remote(&["push"]).map(|_| ());
    }
    let branch = status
        .head
        .branch
        .as_deref()
        .ok_or_else(|| GitError::new("HEAD está separado: crea una rama antes de subir."))?;
    let remote = status
        .publish_remote()
        .ok_or_else(|| GitError::new("El repositorio no tiene ningún remoto."))?;
    git.run_remote(&["push", "-u", remote, branch]).map(|_| ())
}

/// Reescribe la rama remota solo si nadie la movió desde la última vez que la vimos.
pub fn force_push(git: &Git) -> Result<()> {
    git.run_remote(&["push", "--force-with-lease", "--force-if-includes"])
        .map(|_| ())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PullMode {
    /// Solo avanza; falla si las historias divergen.
    FastForward,
    Rebase,
    Merge,
}

pub fn pull(git: &Git, mode: PullMode) -> Result<()> {
    let args: &[&str] = match mode {
        PullMode::FastForward => &["pull", "--ff-only"],
        PullMode::Rebase => &["pull", "--rebase", "--autostash"],
        PullMode::Merge => &["pull", "--no-rebase", "--no-edit"],
    };
    git.run_remote(args).map(|_| ())
}

pub fn continue_operation(git: &Git, op: Operation) -> Result<()> {
    git.run(&[op.command(), "--continue"]).map(|_| ())
}

pub fn abort_operation(git: &Git, op: Operation) -> Result<()> {
    git.run(&[op.command(), "--abort"]).map(|_| ())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Branch {
    pub name: String,
    pub current: bool,
    /// Rama remota sin copia local (`origin/x`).
    pub remote: bool,
}

pub fn branches(git: &Git) -> Result<Vec<Branch>> {
    let text = git.run(&[
        "for-each-ref",
        "--sort=-committerdate",
        "--format=%(HEAD)%09%(refname)",
        "refs/heads",
        "refs/remotes",
    ])?;
    let mut out: Vec<Branch> = Vec::new();
    for line in text.lines() {
        let Some((head, name)) = line.split_once('\t') else {
            continue;
        };
        if let Some(local) = name.strip_prefix("refs/heads/") {
            out.push(Branch {
                name: local.into(),
                current: head == "*",
                remote: false,
            });
        } else if let Some(remote) = name.strip_prefix("refs/remotes/")
            && !remote.ends_with("/HEAD")
        {
            out.push(Branch {
                name: remote.into(),
                current: false,
                remote: true,
            });
        }
    }
    let locals: Vec<String> = out
        .iter()
        .filter(|b| !b.remote)
        .map(|b| b.name.clone())
        .collect();
    out.retain(|b| {
        let short = b.name.split_once('/').map(|p| p.1).unwrap_or(&b.name);
        !b.remote || !locals.iter().any(|l| l == short)
    });
    Ok(out)
}

pub fn switch(git: &Git, branch: &Branch) -> Result<()> {
    if branch.remote {
        git.run(&["switch", "--track", &branch.name]).map(|_| ())
    } else {
        git.run(&["switch", &branch.name]).map(|_| ())
    }
}

/// Convierte un texto libre en un nombre de rama válido.
pub fn branch_name(text: &str) -> String {
    let mut out = String::new();
    for c in text.trim().chars() {
        let c = match c {
            c if c.is_alphanumeric() || "._/-".contains(c) => c,
            _ => '-',
        };
        if !(c == '-' && out.ends_with('-')) {
            out.push(c);
        }
    }
    out.trim_matches(|c| "-./".contains(c)).to_string()
}

pub fn create_branch(git: &Git, name: &str) -> Result<()> {
    git.run(&["check-ref-format", "--branch", name])
        .map_err(|_| GitError::new(format!("«{name}» no es un nombre de rama válido.")))?;
    git.run(&["switch", "-c", name]).map(|_| ())
}

pub fn revert(git: &Git, hash: &str) -> Result<()> {
    git.run(&["revert", "--no-edit", hash]).map(|_| ())
}

pub fn cherry_pick(git: &Git, hash: &str) -> Result<()> {
    git.run(&["cherry-pick", hash]).map(|_| ())
}

pub fn branch_at(git: &Git, name: &str, hash: &str) -> Result<()> {
    git.run(&["check-ref-format", "--branch", name])
        .map_err(|_| GitError::new(format!("«{name}» no es un nombre de rama válido.")))?;
    git.run(&["switch", "-c", name, hash]).map(|_| ())
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Identity {
    pub name: String,
    pub email: String,
}

/// Con qué nombre y correo se firmarán los commits fuera de un repositorio.
pub fn global_identity() -> Identity {
    let get = |key: &str| {
        crate::platform::command("git")
            .args(["config", "--global", "--get", key])
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default()
    };
    Identity {
        name: get("user.name"),
        email: get("user.email"),
    }
}

pub fn set_global_identity(key: &str, value: &str) -> Result<()> {
    let output = crate::platform::command("git")
        .args(["config", "--global", key, value])
        .output()
        .map_err(|e| GitError::new(e.to_string()))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(GitError::from_output(&output.stderr, &output.stdout))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::status::{self, Area, Primary, primary};
    use crate::git::testing::Repo;

    fn paths(p: &[&str]) -> Vec<String> {
        p.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn stage_unstage_commit_before_and_after_first() {
        let r = Repo::new();
        r.write("a ñ.txt", "1\n");
        r.write("b.txt", "1\n");
        stage(&r.git, &paths(&["a ñ.txt", "b.txt"])).unwrap();
        unstage(&r.git, &paths(&["b.txt"])).unwrap();
        let s = status::read(&r.git).unwrap();
        assert_eq!((s.count(Area::Staged), s.count(Area::Untracked)), (1, 1));
        commit(&r.git, "asunto\n\ncuerpo con «ñ»", false).unwrap();
        assert_eq!(last_message(&r.git).unwrap(), "asunto\n\ncuerpo con «ñ»");
        r.write("a ñ.txt", "2\n");
        std::fs::remove_file(r.git.root().join("a ñ.txt")).unwrap();
        stage_all(&r.git).unwrap();
        unstage(&r.git, &paths(&["a ñ.txt"])).unwrap();
        discard(&r.git, &paths(&["a ñ.txt"])).unwrap();
        assert_eq!(r.read("a ñ.txt"), "1\n");
    }

    #[test]
    fn paths_that_look_like_options() {
        let r = Repo::new();
        r.write("--force", "x");
        stage(&r.git, &paths(&["--force"])).unwrap();
        assert_eq!(status::read(&r.git).unwrap().count(Area::Staged), 1);
    }

    #[cfg(unix)]
    #[test]
    fn empty_message_is_rejected_and_hooks_run() {
        let r = Repo::new();
        r.write("a", "1");
        stage_all(&r.git).unwrap();
        assert!(commit(&r.git, "   \n", false).is_err());
        let hook = r.git.root().join(".git/hooks/pre-commit");
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, "#!/bin/sh\necho 'lint: faltan pruebas'\nexit 1\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        let e = commit(&r.git, "x", false).unwrap_err();
        assert!(e.output.contains("faltan pruebas"));
    }

    #[test]
    fn amend_replaces_the_last_commit() {
        let r = Repo::new();
        r.write("a", "1");
        r.commit("uno");
        assert!(!last_is_pushed(&r.git));
        commit(&r.git, "uno corregido", true).unwrap();
        assert_eq!(r.git.query(&["rev-list", "--count", "HEAD"]).unwrap(), "1");
        assert_eq!(last_message(&r.git).unwrap(), "uno corregido");
    }

    #[test]
    fn publish_push_pull_and_divergence() {
        let origin = Repo::bare();
        let r = Repo::clone_of(origin.path());
        r.write("a", "1\n");
        r.commit("uno");
        push(&r.git, &status::read(&r.git).unwrap()).unwrap();
        let s = status::read(&r.git).unwrap();
        assert_eq!(primary(&s), Primary::UpToDate);
        assert!(last_is_pushed(&r.git));

        let other = Repo::clone_of(origin.path());
        other.write("b", "2\n");
        other.commit("ajeno");
        push(&other.git, &status::read(&other.git).unwrap()).unwrap();

        fetch(&r.git).unwrap();
        pull(&r.git, PullMode::FastForward).unwrap();
        assert_eq!(r.read("b"), "2\n");

        other.write("b", "3\n");
        other.commit("ajeno 2");
        push(&other.git, &status::read(&other.git).unwrap()).unwrap();
        r.write("a", "propio\n");
        r.commit("propio");
        // El remoto avanzó: un push normal se rechaza, nunca se fuerza solo.
        let e = push(&r.git, &status::read(&r.git).unwrap()).unwrap_err();
        assert!(e.output.contains("rejected"), "{}", e.output);
        assert!(pull(&r.git, PullMode::FastForward).is_err());
        pull(&r.git, PullMode::Rebase).unwrap();
        push(&r.git, &status::read(&r.git).unwrap()).unwrap();
        assert_eq!(primary(&status::read(&r.git).unwrap()), Primary::UpToDate);
    }

    #[test]
    fn force_push_refuses_to_overwrite_unseen_work() {
        let origin = Repo::bare();
        let r = Repo::clone_of(origin.path());
        r.write("a", "1\n");
        r.commit("uno");
        push(&r.git, &status::read(&r.git).unwrap()).unwrap();
        let other = Repo::clone_of(origin.path());
        other.write("b", "2\n");
        other.commit("ajeno");
        push(&other.git, &status::read(&other.git).unwrap()).unwrap();
        commit(&r.git, "reescrito", true).unwrap();
        assert!(force_push(&r.git).is_err());
        // Sin trabajo ajeno de por medio sí se permite.
        pull(&r.git, PullMode::Rebase).unwrap();
        commit(&r.git, "reescrito otra vez", true).unwrap();
        force_push(&r.git).unwrap();
    }

    #[test]
    fn branches_and_switching() {
        let origin = Repo::bare();
        let r = Repo::clone_of(origin.path());
        r.write("a", "1\n");
        r.commit("uno");
        push(&r.git, &status::read(&r.git).unwrap()).unwrap();
        create_branch(&r.git, "función/nueva").unwrap();
        assert!(create_branch(&r.git, "con espacio").is_err());
        let b = branches(&r.git).unwrap();
        assert!(b.iter().any(|b| b.name == "función/nueva" && b.current));
        // `origin/main` no se lista aparte: ya hay `main` local.
        assert!(!b.iter().any(|b| b.remote));
        let main = b.iter().find(|b| b.name == "main").unwrap().clone();
        switch(&r.git, &main).unwrap();
        r.git
            .run(&["push", "-q", "origin", "main:solo-remota"])
            .unwrap();
        fetch(&r.git).unwrap();
        let remote = branches(&r.git)
            .unwrap()
            .into_iter()
            .find(|b| b.remote)
            .unwrap();
        assert_eq!(remote.name, "origin/solo-remota");
        switch(&r.git, &remote).unwrap();
        assert_eq!(
            status::read(&r.git).unwrap().head.branch.as_deref(),
            Some("solo-remota")
        );
    }

    #[test]
    fn suggested_branch_names() {
        assert_eq!(branch_name("  Arreglar el login!! "), "Arreglar-el-login");
        assert_eq!(branch_name("feat/añadir cosas"), "feat/añadir-cosas");
        assert_eq!(branch_name("--x/"), "x");
    }

    #[test]
    fn merge_conflict_can_be_aborted_or_continued() {
        let r = Repo::new();
        r.write("a", "base\n");
        r.commit("base");
        create_branch(&r.git, "otra").unwrap();
        r.write("a", "otra\n");
        r.commit("otra");
        r.git.run(&["switch", "-q", "main"]).unwrap();
        r.write("a", "main\n");
        r.commit("main");
        assert!(r.git.run(&["merge", "otra"]).is_err());
        abort_operation(&r.git, Operation::Merge).unwrap();
        assert_eq!(status::read(&r.git).unwrap().operation, None);
        assert!(r.git.run(&["merge", "otra"]).is_err());
        r.write("a", "resuelto\n");
        stage(&r.git, &paths(&["a"])).unwrap();
        continue_operation(&r.git, Operation::Merge).unwrap();
        assert!(status::read(&r.git).unwrap().is_clean());
    }

    #[test]
    fn revert_and_cherry_pick() {
        let r = Repo::new();
        r.write("a", "1\n");
        r.commit("uno");
        r.write("a", "2\n");
        r.commit("dos");
        revert(&r.git, "HEAD").unwrap();
        assert_eq!(r.read("a"), "1\n");
        branch_at(&r.git, "desde-uno", "HEAD~2").unwrap();
        cherry_pick(&r.git, "main~1").unwrap();
        assert_eq!(r.read("a"), "2\n");
    }
}
