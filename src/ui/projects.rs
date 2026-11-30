//! Sección «Proyectos» de la barra lateral.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, ClickEvent, ClipboardItem, Context, ExternalPaths, MouseButton, MouseDownEvent,
    PathPromptOptions, Pixels, Point, Render, SharedString, Window, anchored, deferred, div,
    prelude::*, px, relative,
};

use super::components::{Ellipsis, agent_badge, dot, icon, icon_button, tip};
use super::controls::{menu_item, menu_panel, menu_separator};
use super::label::label;
use super::palette::{Command, Entry, Palette};
use super::workspace::{RenameTarget, Root, Side};
use crate::actions::AddProject;
use crate::agents::AgentKind;
use crate::assets::Icon;
use crate::layout::{Axis, PaneId};
use crate::projects::{Info, Project, folder_name};
use crate::theme::{ActiveTheme, Theme, alpha, hex};

/// Menú contextual de un proyecto.
pub struct ProjectMenu {
    pub path: PathBuf,
    pub position: Point<Pixels>,
}

/// Dónde se abre la terminal de un proyecto.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum OpenIn {
    Tab,
    SplitRight,
    SplitDown,
    Workspace,
}

/// Proyecto que se está arrastrando para reordenarlo.
#[derive(Clone)]
struct DraggedProject {
    path: PathBuf,
    name: SharedString,
}

impl Render for DraggedProject {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.theme();
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(10.))
            .h(px(32.))
            .rounded(px(8.))
            .bg(hex(t.raised))
            .border_1()
            .border_color(hex(t.border_strong))
            .shadow_lg()
            .text_size(px(12.))
            .text_color(hex(t.text))
            .child(icon(Icon::Folder, 14., hex(t.accent)))
            .child(self.name.clone())
    }
}

impl Root {
    // --- Acciones -----------------------------------------------------------------

    /// Abre una terminal en el proyecto. Devuelve el panel nuevo.
    pub(super) fn open_project(
        &mut self,
        path: &Path,
        place: OpenIn,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PaneId> {
        self.project_menu = None;
        if !path.is_dir() {
            self.show_toast(
                format!("La carpeta «{}» ya no existe", folder_name(path)),
                cx,
            );
            return None;
        }
        let cwd = Some(path.to_path_buf());
        match place {
            OpenIn::Tab => self.new_tab_in(cwd, window, cx),
            OpenIn::SplitRight => {
                self.split_in(self.active_pane(), Axis::Horizontal, cwd, window, cx)?;
            }
            OpenIn::SplitDown => {
                self.split_in(self.active_pane(), Axis::Vertical, cwd, window, cx)?;
            }
            OpenIn::Workspace => {
                let name = self
                    .projects
                    .get(path)
                    .map(Project::label)
                    .unwrap_or_else(|| folder_name(path));
                self.new_workspace_in(name, cwd, window, cx);
            }
        }
        Some(self.active_pane())
    }

    fn open_project_with(
        &mut self,
        path: &Path,
        kind: AgentKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = self.open_project(path, OpenIn::Tab, window, cx) {
            self.run_in(id, kind.id_command().into(), cx);
        }
    }

    /// Proyecto número `index` de la lista (⌥⌘1–9).
    pub(super) fn open_nth_project(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(path) = self.projects.list().get(index).map(|p| p.path.clone()) {
            self.open_project(&path, OpenIn::Tab, window, cx);
        }
    }

    /// Va a la terminal abierta del proyecto; si ya está en una, a la siguiente.
    fn visit_project(&mut self, panes: &[PaneId], window: &mut Window, cx: &mut Context<Self>) {
        self.project_menu = None;
        let current = panes.iter().position(|p| *p == self.active_pane());
        let next = current.map_or(0, |i| (i + 1) % panes.len().max(1));
        if let Some(id) = panes.get(next) {
            self.reveal(*id, window, cx);
        }
    }

    pub(super) fn add_project_folders(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        let mut added = Vec::new();
        let mut failed = None;
        for path in paths {
            match self.projects.add(path) {
                Ok(true) => added.push(folder_name(path)),
                Ok(false) => {}
                Err(e) => failed = Some(format!("No se pudo añadir «{}»: {e}", folder_name(path))),
            }
        }
        let text = match (failed, added.as_slice()) {
            (Some(e), _) => e,
            (None, []) => "Ya estaba en tus proyectos".into(),
            (None, [one]) => format!("«{one}» añadido a proyectos"),
            (None, many) => format!("{} proyectos añadidos", many.len()),
        };
        self.show_toast(text, cx);
        self.sidebar = true;
        self.refresh_projects(cx);
        cx.notify();
    }

    /// Selector de carpetas de macOS.
    pub(super) fn choose_project_folder(&mut self, cx: &mut Context<Self>) {
        let answer = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("Añadir".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = answer.await {
                let _ = this.update(cx, |r, cx| r.add_project_folders(&paths, cx));
            }
        })
        .detach();
    }

    pub(super) fn add_current_folder(&mut self, cx: &mut Context<Self>) {
        if let Some(dir) = self.current_folder(cx) {
            self.add_project_folders(&[dir], cx);
        }
    }

    fn remove_project(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        self.project_menu = None;
        // Quitar el acceso directo no toca la carpeta ni sus terminales.
        if let Err(e) = self.projects.remove(path) {
            self.show_toast(format!("No se pudo guardar la lista: {e}"), cx);
        }
        self.project_info.remove(path);
        self.focus_active(window, cx);
    }

    fn reorder_project(
        &mut self,
        moved: &Path,
        target: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Err(e) = self.projects.reorder(moved, target) {
            self.show_toast(format!("No se pudo guardar la lista: {e}"), cx);
        }
        self.focus_active(window, cx);
    }

    /// Paleta con los proyectos (⌘O).
    pub(super) fn pick_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut entries = self.project_entries("");
        entries.push(Entry {
            icon: Icon::Plus,
            label: "Añadir carpeta…".into(),
            detail: "".into(),
            command: Command::Action(Box::new(AddProject)),
            mono: false,
        });
        let palette = cx.new(|cx| Palette::new("Abrir proyecto…", entries, window, cx));
        self.show_palette(palette, window, cx);
    }

    pub(super) fn project_entries(&self, prefix: &str) -> Vec<Entry> {
        self.projects
            .list()
            .iter()
            .map(|p| Entry {
                icon: Icon::Folder,
                label: format!("{prefix}{}", p.label()).into(),
                detail: p.location().into(),
                command: Command::Project(p.path.clone()),
                mono: false,
            })
            .collect()
    }

    /// Terminales abiertas de cada proyecto, según su carpeta actual.
    fn panes_by_project(&self, cx: &gpui::App) -> HashMap<PathBuf, Vec<PaneId>> {
        let mut out: HashMap<PathBuf, Vec<PaneId>> = HashMap::new();
        for id in self.workspaces.iter().flat_map(|w| w.panes()) {
            let cwd = self.pane(id).and_then(|v| v.read(cx).cwd());
            if let Some(owner) = cwd.and_then(|c| self.projects.owner(&c)) {
                out.entry(owner.path.clone()).or_default().push(id);
            }
        }
        out
    }

    // --- Dibujo -----------------------------------------------------------------------

    pub(super) fn render_projects(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let open = self.panes_by_project(cx);
        let rows: Vec<AnyElement> = self
            .projects
            .list()
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let panes = open.get(&p.path).cloned().unwrap_or_default();
                self.render_project(i, p, panes, theme, cx)
            })
            .collect();
        let empty = rows.is_empty();
        let suggestion = empty
            .then(|| self.current_folder(cx))
            .flatten()
            // La carpeta personal no es un proyecto.
            .filter(|d| Some(d) != dirs::home_dir().as_ref());
        let tint = alpha(theme.accent, 0.12);

        div()
            .id("projects")
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(2.))
            .px(px(8.))
            .max_h(relative(0.34))
            .overflow_y_scroll()
            .rounded(px(8.))
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(tint))
            .on_drop(cx.listener(|r, paths: &ExternalPaths, _, cx| {
                let folders: Vec<PathBuf> = paths
                    .paths()
                    .iter()
                    .filter(|p| p.is_dir())
                    .cloned()
                    .collect();
                if folders.is_empty() {
                    r.show_toast("Solo se pueden añadir carpetas", cx);
                } else {
                    r.add_project_folders(&folders, cx);
                }
            }))
            .children(rows)
            .when(empty, |d| {
                d.child(
                    div()
                        .px(px(8.))
                        .py(px(4.))
                        .text_size(px(12.))
                        .text_color(hex(theme.faint))
                        .child("Añade carpetas con + o arrástralas aquí desde Finder."),
                )
            })
            .children(suggestion.map(|dir| {
                div()
                    .id("suggest-project")
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(30.))
                    .px(px(8.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.wash(0.1)))
                    .text_size(px(12.))
                    .text_color(hex(theme.accent))
                    .child(icon(Icon::Plus, 12., hex(theme.accent)))
                    .child(
                        div()
                            .flex_1()
                            .ellipsis()
                            .child(label(format!("Añadir «{}»", folder_name(&dir)))),
                    )
                    .on_click(cx.listener(move |r, _, _, cx| {
                        r.add_project_folders(std::slice::from_ref(&dir), cx)
                    }))
            }))
    }

    fn render_project(
        &self,
        index: usize,
        project: &Project,
        panes: Vec<PaneId>,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let path = project.path.clone();
        // Hasta la primera comprobación se supone que existe.
        let info = self.project_info.get(&path).cloned().unwrap_or(Info {
            exists: true,
            branch: None,
        });
        let name = project.label();
        let renaming = self
            .rename
            .as_ref()
            .filter(|r| r.target == RenameTarget::Project(path.clone()));
        let detail = match (&info.branch, info.exists) {
            (_, false) => "la carpeta no existe".to_string(),
            (Some(b), _) => b.clone(),
            (None, _) => project.location(),
        };
        let mut kinds: Vec<AgentKind> = Vec::new();
        for id in &panes {
            let agent = self
                .pane(*id)
                .and_then(|v| v.read(cx).process.agent.clone());
            if let Some(a) = agent
                && !kinds.contains(&a.kind)
            {
                kinds.push(a.kind);
            }
        }
        let hint: SharedString = format!("{}/{}", project.location(), folder_name(&path)).into();
        let group = format!("project-{index}");
        let count = panes.len();
        let menu_open = self.project_menu.as_ref().is_some_and(|m| m.path == path);
        let tint = alpha(theme.accent, 0.14);
        let drag = DraggedProject {
            path: path.clone(),
            name: name.clone().into(),
        };
        let (p_click, p_drop, p_menu, p_tab, p_split) =
            (path.clone(), path.clone(), path.clone(), path.clone(), path);

        div()
            .id(("project", index))
            .group(group.clone())
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(9.))
            .h(px(40.))
            .px(px(8.))
            .rounded(px(8.))
            .cursor_pointer()
            .when(menu_open, |d| d.bg(theme.wash(0.12)))
            .hover(|s| s.bg(theme.wash(0.1)))
            .when(!info.exists, |d| d.opacity(0.5))
            // Con un menú abierto, la ayuda emergente lo taparía.
            .when(self.project_menu.is_none(), |d| {
                d.tooltip(move |_, cx| tip(hint.clone(), cx))
            })
            .child(icon(
                if info.branch.is_some() {
                    Icon::Branch
                } else {
                    Icon::Folder
                },
                15.,
                hex(if count > 0 { theme.accent } else { theme.muted }),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(match renaming {
                        Some(r) => div()
                            .flex()
                            .text_size(px(13.))
                            .child(r.input.clone())
                            .into_any_element(),
                        None => div()
                            .ellipsis()
                            .text_size(px(13.))
                            .text_color(hex(if count > 0 { theme.text } else { theme.muted }))
                            .child(label(name))
                            .into_any_element(),
                    })
                    .child(
                        div()
                            .ellipsis()
                            .text_size(px(11.))
                            .text_color(hex(theme.faint))
                            .child(label(detail)),
                    ),
            )
            .children(
                kinds
                    .into_iter()
                    .take(2)
                    .map(|k| agent_badge(k, px(18.), theme)),
            )
            .when(count > 0, |d| {
                let text: SharedString = if count == 1 {
                    "1 terminal abierta · clic para ir".into()
                } else {
                    format!("{count} terminales abiertas · clic para ir").into()
                };
                d.child(
                    div()
                        .id(("project-open", index))
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(5.))
                        .h(px(20.))
                        .px(px(7.))
                        .rounded_full()
                        .bg(theme.wash(0.1))
                        .hover(|s| s.bg(theme.wash(0.2)))
                        .text_size(px(10.))
                        .text_color(hex(theme.muted))
                        .tooltip(move |_, cx| tip(text.clone(), cx))
                        .child(dot(hex(theme.accent), 5.))
                        .child(count.to_string())
                        .on_click(cx.listener(move |r, _, w, cx| {
                            cx.stop_propagation();
                            r.visit_project(&panes, w, cx);
                        })),
                )
            })
            .when(info.exists, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_none()
                        .invisible()
                        .absolute()
                        .right(px(if count > 0 { 48. } else { 6. }))
                        .rounded(px(6.))
                        .bg(hex(theme.raised))
                        .group_hover(group, |s| s.visible())
                        .child(
                            icon_button(("project-tab", index), Icon::Plus, "Nueva pestaña", theme)
                                .on_click(cx.listener(move |r, _, w, cx| {
                                    cx.stop_propagation();
                                    r.open_project(&p_tab, OpenIn::Tab, w, cx);
                                })),
                        )
                        .child(
                            icon_button(
                                ("project-split", index),
                                Icon::SplitRight,
                                "Dividir a la derecha",
                                theme,
                            )
                            .on_click(cx.listener(
                                move |r, _, w, cx| {
                                    cx.stop_propagation();
                                    r.open_project(&p_split, OpenIn::SplitRight, w, cx);
                                },
                            )),
                        ),
                )
            })
            .on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
            .drag_over::<DraggedProject>(move |s, _, _, _| s.bg(tint))
            .on_drop(cx.listener(move |r, d: &DraggedProject, w, cx| {
                r.reorder_project(&d.path, &p_drop, w, cx)
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |r, e: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    r.project_menu = Some(ProjectMenu {
                        path: p_menu.clone(),
                        position: e.position,
                    });
                    cx.notify();
                }),
            )
            .on_click(cx.listener(move |r, e: &ClickEvent, w, cx| {
                // GPUI también avisa aquí del clic derecho, que abre el menú.
                if r.rename.is_none() && !e.is_right_click() {
                    r.open_project(&p_click, OpenIn::Tab, w, cx);
                }
            }))
            .into_any_element()
    }

    /// Menú contextual; se dibuja sobre toda la ventana.
    pub(super) fn render_project_menu(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let menu = self.project_menu.as_ref()?;
        let theme = cx.theme().clone();
        let path = menu.path.clone();
        let exists = self.project_info.get(&path).is_none_or(|i| i.exists);
        let panes = self.panes_by_project(cx).remove(&path).unwrap_or_default();
        let agents: Vec<AgentKind> = self.installed_agents().iter().copied().take(4).collect();

        let open = |id: &'static str, text: &'static str, place: OpenIn, cx: &mut Context<Self>| {
            let path = path.clone();
            menu_item(id, text, exists, &theme).when(exists, |d| {
                d.on_click(cx.listener(move |r, _, w, cx| {
                    r.open_project(&path, place, w, cx);
                }))
            })
        };
        let mut panel = menu_panel(&theme)
            .child(open("p-tab", "Abrir en pestaña nueva", OpenIn::Tab, cx))
            .child(open(
                "p-right",
                "Dividir a la derecha",
                OpenIn::SplitRight,
                cx,
            ))
            .child(open("p-down", "Dividir hacia abajo", OpenIn::SplitDown, cx))
            .child(open("p-space", "Abrir como espacio", OpenIn::Workspace, cx));
        if !panes.is_empty() {
            panel = panel.child(
                menu_item("p-visit", "Ir a la terminal abierta", true, &theme)
                    .on_click(cx.listener(move |r, _, w, cx| r.visit_project(&panes, w, cx))),
            );
        }
        if !agents.is_empty() {
            panel = panel.child(menu_separator(&theme));
            for kind in agents {
                let path = path.clone();
                panel = panel.child(
                    menu_item(
                        ("p-agent", kind as usize),
                        format!("Abrir con {}", kind.label()),
                        exists,
                        &theme,
                    )
                    .when(exists, |d| {
                        d.on_click(
                            cx.listener(move |r, _, w, cx| r.open_project_with(&path, kind, w, cx)),
                        )
                    }),
                );
            }
        }
        let (history, finder, copy, rename, remove) = (
            path.clone(),
            path.clone(),
            path.clone(),
            path.clone(),
            path.clone(),
        );
        panel = panel
            .child(menu_separator(&theme))
            .child(
                menu_item("p-sessions", "Ver sesiones de agentes", true, &theme).on_click(
                    cx.listener(move |r, _, w, cx| {
                        r.project_menu = None;
                        r.show_side(Some(Side::Sessions), w, cx);
                        r.sessions.update(cx, |s, cx| s.show_folder(&history, cx));
                    }),
                ),
            )
            .child(
                menu_item("p-finder", "Mostrar en Finder", exists, &theme).when(exists, |d| {
                    d.on_click(cx.listener(move |r, _, w, cx| {
                        r.project_menu = None;
                        cx.reveal_path(&finder);
                        r.focus_active(w, cx);
                    }))
                }),
            )
            .child(
                menu_item("p-copy", "Copiar ruta", true, &theme).on_click(cx.listener(
                    move |r, _, w, cx| {
                        r.project_menu = None;
                        cx.write_to_clipboard(ClipboardItem::new_string(
                            copy.display().to_string(),
                        ));
                        r.focus_active(w, cx);
                    },
                )),
            )
            .child(
                menu_item("p-rename", "Cambiar nombre", true, &theme).on_click(cx.listener(
                    move |r, _, w, cx| {
                        r.project_menu = None;
                        r.begin_project_rename(&rename, w, cx);
                    },
                )),
            )
            .child(
                menu_item("p-remove", "Quitar de la barra lateral", true, &theme)
                    .on_click(cx.listener(move |r, _, w, cx| r.remove_project(&remove, w, cx))),
            )
            .on_mouse_down_out(cx.listener(|r, _, w, cx| {
                r.project_menu = None;
                r.focus_active(w, cx);
            }));
        Some(deferred(
            anchored()
                .position(menu.position)
                .snap_to_window_with_margin(px(8.))
                .child(panel),
        ))
    }
}
