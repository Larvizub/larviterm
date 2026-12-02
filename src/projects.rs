//! Carpetas guardadas como accesos directos en la barra lateral.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub path: PathBuf,
    /// Nombre elegido; si no, el de la carpeta.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl Project {
    pub fn label(&self) -> String {
        self.name.clone().unwrap_or_else(|| folder_name(&self.path))
    }

    /// Ruta abreviada de la carpeta que lo contiene.
    pub fn location(&self) -> String {
        let parent = self.path.parent().unwrap_or(&self.path);
        match dirs::home_dir() {
            Some(home) if parent == home => "~".into(),
            Some(home) => match parent.strip_prefix(&home) {
                Ok(rest) => format!("~/{}", rest.display()),
                Err(_) => parent.display().to_string(),
            },
            None => parent.display().to_string(),
        }
    }
}

pub fn folder_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Lista ordenada de proyectos, con su archivo.
#[derive(Debug, Default)]
pub struct Projects {
    file: PathBuf,
    list: Vec<Project>,
}

impl Projects {
    /// Lee la lista. Un archivo dañado se aparta en lugar de sobrescribirlo.
    pub fn load(file: PathBuf) -> (Self, Option<String>) {
        let mut notice = None;
        let list = match std::fs::read_to_string(&file) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|_| {
                let aside = file.with_extension("json.dañado");
                let _ = std::fs::rename(&file, &aside);
                notice = Some(format!(
                    "La lista de proyectos estaba dañada; se guardó en {}",
                    aside.display()
                ));
                Vec::new()
            }),
            Err(_) => Vec::new(),
        };
        (Self { file, list }, notice)
    }

    /// Escritura atómica: un cierre a medias no pierde la lista.
    fn save(&self) -> std::io::Result<()> {
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.file.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&self.list)?)?;
        std::fs::rename(&tmp, &self.file)
    }

    pub fn list(&self) -> &[Project] {
        &self.list
    }

    pub fn get(&self, path: &Path) -> Option<&Project> {
        self.list.iter().find(|p| p.path == path)
    }

    /// Añade una carpeta. Devuelve `false` si ya estaba.
    pub fn add(&mut self, path: &Path) -> std::io::Result<bool> {
        // La ruta real evita duplicados por enlaces, `..` o una barra final.
        let path = crate::platform::canonicalize(path)?;
        if !path.is_dir() {
            return Err(std::io::Error::other("no es una carpeta"));
        }
        if self.get(&path).is_some() {
            return Ok(false);
        }
        self.list.push(Project { path, name: None });
        self.save()?;
        Ok(true)
    }

    pub fn remove(&mut self, path: &Path) -> std::io::Result<()> {
        self.list.retain(|p| p.path != path);
        self.save()
    }

    /// Un nombre vacío, o igual al de la carpeta, vuelve al original.
    pub fn rename(&mut self, path: &Path, name: &str) -> std::io::Result<()> {
        if let Some(p) = self.list.iter_mut().find(|p| p.path == path) {
            let name = name.trim();
            p.name = (!name.is_empty() && name != folder_name(path)).then(|| name.to_string());
        }
        self.save()
    }

    /// Coloca `moved` en el lugar de `target`.
    pub fn reorder(&mut self, moved: &Path, target: &Path) -> std::io::Result<()> {
        let find = |list: &[Project], p: &Path| list.iter().position(|x| x.path == p);
        let (Some(from), Some(to)) = (find(&self.list, moved), find(&self.list, target)) else {
            return Ok(());
        };
        if from != to {
            let project = self.list.remove(from);
            self.list.insert(to, project);
            self.save()?;
        }
        Ok(())
    }

    /// Proyecto al que pertenece una carpeta: el más específico que la contiene.
    pub fn owner(&self, dir: &Path) -> Option<&Project> {
        self.list
            .iter()
            .filter(|p| dir.starts_with(&p.path))
            .max_by_key(|p| p.path.components().count())
    }
}

/// Orden en que se ven los espacios: primero Raíz y después los de los proyectos,
/// según la lista. Recibe el proyecto de cada espacio.
pub fn sidebar_order(spaces: &[Option<&Path>], projects: &[Project]) -> Vec<usize> {
    let root = spaces.iter().position(|s| s.is_none());
    let owned = projects
        .iter()
        .filter_map(|p| spaces.iter().position(|s| *s == Some(&p.path)));
    root.into_iter().chain(owned).collect()
}

/// Lo que se averigua mirando el disco.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub exists: bool,
    pub branch: Option<String>,
}

pub fn inspect(path: &Path) -> Info {
    Info {
        exists: path.is_dir(),
        branch: branch(path),
    }
}

/// Raíz del repositorio que contiene la carpeta.
pub fn repository(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .take(12)
        .find(|d| d.join(".git").exists())
        .map(Path::to_path_buf)
}

/// Rama actual leyendo `.git` directamente: más barato que lanzar git, y sin
/// ejecutar nada de un repositorio ajeno.
fn branch(path: &Path) -> Option<String> {
    let dir = repository(path)?;
    let dot = dir.join(".git");
    let git_dir = if dot.is_file() {
        // Worktrees y submódulos: el archivo apunta a la carpeta real.
        let text = std::fs::read_to_string(&dot).ok()?;
        dir.join(text.trim().strip_prefix("gitdir: ")?)
    } else {
        dot
    };
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let head = head.trim();
    Some(match head.strip_prefix("ref: refs/heads/") {
        Some(name) => name.to_string(),
        None => head.chars().take(7).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spaces_follow_the_sidebar() {
        let p = |s: &str| Project {
            path: s.into(),
            name: None,
        };
        let projects = [p("/a"), p("/b"), p("/c")];
        let (a, c) = (Path::new("/a"), Path::new("/c"));
        let spaces = [Some(c), None, Some(a)];
        assert_eq!(sidebar_order(&spaces, &projects), vec![1, 2, 0]);
        assert_eq!(sidebar_order(&[Some(c)], &projects), vec![0]);
        assert!(sidebar_order(&[], &projects).is_empty());
    }

    fn setup() -> (tempfile::TempDir, PathBuf, Projects) {
        let dir = tempfile::tempdir().unwrap();
        let root = crate::platform::canonicalize(dir.path()).unwrap();
        for d in ["uno", "dos/sub", "tres ñ"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let (projects, notice) = Projects::load(root.join("datos/projects.json"));
        assert!(notice.is_none());
        (dir, root, projects)
    }

    fn names(p: &Projects) -> Vec<String> {
        p.list().iter().map(Project::label).collect()
    }

    #[cfg(unix)]
    #[test]
    fn add_without_duplicates_and_persist() {
        let (_d, root, mut p) = setup();
        assert!(p.add(&root.join("uno")).unwrap());
        assert!(!p.add(&root.join("uno/")).unwrap());
        assert!(!p.add(&root.join("dos/../uno")).unwrap());
        std::os::unix::fs::symlink(root.join("uno"), root.join("enlace")).unwrap();
        assert!(!p.add(&root.join("enlace")).unwrap());
        assert!(p.add(&root.join("tres ñ")).unwrap());
        assert!(p.add(&root.join("no existe")).is_err());
        std::fs::write(root.join("archivo"), "x").unwrap();
        assert!(p.add(&root.join("archivo")).is_err());
        let (again, _) = Projects::load(root.join("datos/projects.json"));
        assert_eq!(names(&again), vec!["uno", "tres ñ"]);
    }

    #[test]
    fn rename_reorder_and_remove() {
        let (_d, root, mut p) = setup();
        let paths = ["uno", "dos", "tres ñ"].map(|d| root.join(d));
        for path in &paths {
            p.add(path).unwrap();
        }
        p.rename(&paths[0], "  Mi tienda ").unwrap();
        assert_eq!(p.get(&paths[0]).unwrap().label(), "Mi tienda");
        p.rename(&paths[0], "uno").unwrap();
        assert_eq!(p.get(&paths[0]).unwrap().name, None);
        p.reorder(&paths[2], &paths[0]).unwrap();
        assert_eq!(names(&p), vec!["tres ñ", "uno", "dos"]);
        p.reorder(&paths[2], &paths[1]).unwrap();
        assert_eq!(names(&p), vec!["uno", "dos", "tres ñ"]);
        p.reorder(Path::new("/nada"), &paths[0]).unwrap();
        p.remove(&paths[1]).unwrap();
        assert_eq!(names(&p), vec!["uno", "tres ñ"]);
        assert!(paths[1].is_dir(), "quitar el acceso no toca la carpeta");
    }

    #[test]
    fn owner_is_the_most_specific() {
        let (_d, root, mut p) = setup();
        p.add(&root.join("dos")).unwrap();
        p.add(&root.join("dos/sub")).unwrap();
        let owner = |d: &str| p.owner(&root.join(d)).map(Project::label);
        assert_eq!(owner("dos/x").as_deref(), Some("dos"));
        assert_eq!(owner("dos/sub/y").as_deref(), Some("sub"));
        assert_eq!(owner("dosier"), None, "no basta con el prefijo del texto");
    }

    #[test]
    fn damaged_file_is_kept_aside() {
        let (_d, root, _) = setup();
        let file = root.join("projects.json");
        std::fs::write(&file, "{ roto").unwrap();
        let (p, notice) = Projects::load(file.clone());
        assert!(p.list().is_empty() && notice.is_some());
        assert_eq!(
            std::fs::read_to_string(file.with_extension("json.dañado")).unwrap(),
            "{ roto"
        );
    }

    #[test]
    fn branches() {
        let (_d, root, _) = setup();
        let repo = root.join("uno");
        assert_eq!(
            inspect(&repo),
            Info {
                exists: true,
                branch: None
            }
        );
        assert_eq!(inspect(&root.join("nada")), Info::default());
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("src")).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/feat/x\n").unwrap();
        assert_eq!(inspect(&repo.join("src")).branch.as_deref(), Some("feat/x"));
        std::fs::write(repo.join(".git/HEAD"), "0123456789abcdef\n").unwrap();
        assert_eq!(inspect(&repo).branch.as_deref(), Some("0123456"));
        // worktree: `.git` es un archivo que apunta a otra carpeta
        let tree = root.join("dos");
        std::fs::create_dir_all(root.join("real")).unwrap();
        std::fs::write(root.join("real/HEAD"), "ref: refs/heads/rama\n").unwrap();
        std::fs::write(tree.join(".git"), "gitdir: ../real\n").unwrap();
        assert_eq!(inspect(&tree).branch.as_deref(), Some("rama"));
    }
}
