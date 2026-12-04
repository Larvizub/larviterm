//! Sesión guardada: proyectos, pestañas, divisiones y carpetas.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::layout::{Node, PaneId};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Session {
    pub workspaces: Vec<WorkspaceState>,
    pub active: usize,
    pub sidebar: Option<bool>,
    pub theme: Option<String>,
    pub font_size: Option<f32>,
    pub changes_open: bool,
    pub sessions_open: bool,
    pub files_open: bool,
    pub pulls_open: bool,
    /// Ancho del panel derecho (cambios o sesiones).
    pub changes_width: Option<f32>,
    /// x, y, ancho, alto
    pub window: Option<[f32; 4]>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceState {
    pub name: String,
    /// Carpeta del proyecto; sin ella es Raíz.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<PathBuf>,
    pub tabs: Vec<TabState>,
    #[serde(default)]
    pub active: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TabState {
    pub root: Node,
    pub active: PaneId,
    #[serde(default)]
    pub cwds: HashMap<PaneId, PathBuf>,
    /// Paneles que son editores, con su archivo.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub files: HashMap<PaneId, PathBuf>,
    /// Paneles en Modo Manual. Se reabren en su carpeta, con su modelo, pero sin
    /// la conversación.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub manual: HashMap<PaneId, ManualState>,
    /// Paneles con un agente abierto. Al restaurar se vuelve a lanzar, con su
    /// conversación si se sabe cuál era.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub agents: HashMap<PaneId, AgentRun>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AgentRun {
    /// Identificador del agente (`claude`, `codex`…).
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ManualState {
    pub cwd: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

impl Session {
    pub fn load(path: &Path) -> Self {
        let mut session: Session = std::fs::read_to_string(path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        session.sanitize();
        session
    }

    /// Descarta lo que un archivo dañado o editado a mano pueda traer.
    fn sanitize(&mut self) {
        for w in &mut self.workspaces {
            w.tabs.retain(|t| t.root.is_valid());
            for t in &mut w.tabs {
                let panes = t.root.panes();
                if !panes.contains(&t.active) {
                    t.active = panes[0];
                }
            }
            w.active = w.active.min(w.tabs.len().saturating_sub(1));
        }
        self.workspaces.retain(|w| !w.tabs.is_empty());
        self.active = self.active.min(self.workspaces.len().saturating_sub(1));
    }

    /// Deja un solo espacio por proyecto y uno para Raíz, que recibe lo que no es
    /// de ningún proyecto conocido. No pierde pestañas.
    pub fn group(&mut self, known: impl Fn(&Path) -> bool) {
        let active = self.active;
        self.active = 0;
        let mut out: Vec<WorkspaceState> = Vec::new();
        for (i, mut w) in std::mem::take(&mut self.workspaces).into_iter().enumerate() {
            w.project = w.project.filter(|p| known(p));
            let at = match out.iter().position(|o| o.project == w.project) {
                Some(at) => {
                    let offset = out[at].tabs.len();
                    out[at].tabs.append(&mut w.tabs);
                    if i == active {
                        out[at].active = offset + w.active;
                    }
                    at
                }
                None => {
                    out.push(w);
                    out.len() - 1
                }
            };
            if i == active {
                self.active = at;
            }
        }
        self.workspaces = out;
    }

    /// Escritura atómica: un cierre a medias no corrompe la sesión.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Axis, Preset};

    #[test]
    fn roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a/session.json");
        let s = Session {
            workspaces: vec![WorkspaceState {
                name: "Principal".into(),
                project: Some(PathBuf::from("/p")),
                tabs: vec![TabState {
                    root: Node::from_preset(Preset::Grid, &[1, 2, 3, 4]).unwrap(),
                    active: 3,
                    cwds: HashMap::from([(1, PathBuf::from("/tmp"))]),
                    files: HashMap::from([(2, PathBuf::from("/tmp/a.rs"))]),
                    manual: HashMap::from([(
                        4,
                        ManualState {
                            cwd: PathBuf::from("/p"),
                            model: Some("sonnet".into()),
                        },
                    )]),
                    agents: HashMap::from([(
                        1,
                        AgentRun {
                            kind: "claude".into(),
                            session: Some("abc".into()),
                        },
                    )]),
                }],
                active: 0,
            }],
            active: 0,
            sidebar: Some(false),
            theme: Some("papel".into()),
            font_size: Some(14.0),
            changes_open: false,
            sessions_open: true,
            files_open: false,
            pulls_open: true,
            changes_width: Some(400.0),
            window: Some([1.0, 2.0, 3.0, 4.0]),
        };
        s.save(&path).unwrap();
        assert_eq!(Session::load(&path), s);
    }

    #[test]
    fn loose_spaces_become_one_root() {
        let tab = |n: PaneId| TabState {
            root: Node::leaf(n),
            active: n,
            cwds: HashMap::new(),
            files: HashMap::new(),
            manual: HashMap::new(),
            agents: HashMap::new(),
        };
        let space = |project: Option<&str>, tabs: &[PaneId], active| WorkspaceState {
            name: "x".into(),
            project: project.map(PathBuf::from),
            tabs: tabs.iter().map(|n| tab(*n)).collect(),
            active,
        };
        let mut s = Session {
            workspaces: vec![
                space(Some("/a"), &[1], 0),
                space(None, &[2, 3], 1),
                space(Some("/quitado"), &[4], 0),
                space(Some("/b"), &[5], 0),
                space(None, &[6, 7], 1),
                space(Some("/a"), &[8], 0),
            ],
            active: 4,
            ..Default::default()
        };
        s.group(|p| p != Path::new("/quitado"));
        assert_eq!(
            s.workspaces,
            vec![
                space(Some("/a"), &[1, 8], 0),
                // Sigue delante la pestaña en la que se estaba: la 7.
                space(None, &[2, 3, 4, 6, 7], 4),
                space(Some("/b"), &[5], 0),
            ]
        );
        assert_eq!(s.active, 1);

        let before = s.clone();
        s.group(|_| true);
        assert_eq!(s, before, "lo ya agrupado no cambia");
        let mut empty = Session::default();
        empty.group(|_| true);
        assert_eq!(empty, Session::default());
    }

    #[test]
    fn damaged_files_do_not_break_startup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("session.json");
        assert_eq!(Session::load(&path), Session::default());
        std::fs::write(&path, "{ no json").unwrap();
        assert_eq!(Session::load(&path), Session::default());

        let bad = Session {
            workspaces: vec![
                WorkspaceState {
                    name: "roto".into(),
                    project: None,
                    tabs: vec![TabState {
                        root: Node::Split {
                            axis: Axis::Vertical,
                            children: vec![],
                            weights: vec![],
                        },
                        active: 1,
                        cwds: HashMap::new(),
                        files: HashMap::new(),
                        manual: HashMap::new(),
                        agents: HashMap::new(),
                    }],
                    active: 9,
                },
                WorkspaceState {
                    name: "bien".into(),
                    project: None,
                    tabs: vec![TabState {
                        root: Node::leaf(5),
                        active: 77,
                        cwds: HashMap::new(),
                        files: HashMap::new(),
                        manual: HashMap::new(),
                        agents: HashMap::new(),
                    }],
                    active: 9,
                },
            ],
            active: 9,
            ..Default::default()
        };
        bad.save(&path).unwrap();
        let s = Session::load(&path);
        assert_eq!(s.workspaces.len(), 1);
        assert_eq!((s.active, s.workspaces[0].active), (0, 0));
        assert_eq!(s.workspaces[0].tabs[0].active, 5);
    }
}
