//! Sección «Proyectos» de la barra lateral.

use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, ClickEvent, ClipboardItem, Context, ExternalPaths, FontWeight, MouseButton,
    MouseDownEvent, PathPromptOptions, Pixels, Point, Render, SharedString, Window, anchored,
    deferred, div, prelude::*, px, relative,
};

use super::components::{Ellipsis, agent_badge, icon, icon_button, tip};
use super::controls::{menu_item, menu_panel, menu_separator};
use super::label::label;
use super::palette::{Command, Entry, Palette};
use super::scrollbar::scrollbar;
use super::workspace::{ROOT_NAME, Root, Side};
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

    /// Va al espacio del proyecto, o lo crea si aún no está abierto.
    pub(super) fn visit_project(
        &mut self,
        path: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.project_menu = None;
        match self.space_of(Some(path)) {
            Some(i) => self.select_workspace(i, window, cx),
            None => {
                self.open_project(path, OpenIn::Tab, window, cx);
            }
        }
    }

    /// Va a Raíz, o la abre en la carpeta personal.
    pub(super) fn visit_root(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.space_of(None) {
            Some(i) => self.select_workspace(i, window, cx),
            None => self.open_root(window, cx),
        }
    }

    /// Terminal nueva en la carpeta personal, como en cualquier terminal.
    pub(super) fn open_root(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_in(
            None,
            ROOT_NAME.into(),
            dirs::home_dir(),
            OpenIn::Tab,
            window,
            cx,
        );
    }

    /// Abre una terminal en la carpeta: en su proyecto o, si no es de ninguno, en
    /// Raíz. Devuelve el panel nuevo.
    pub(super) fn open_project(
        &mut self,
        folder: &Path,
        place: OpenIn,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PaneId> {
        self.project_menu = None;
        if !folder.is_dir() {
            self.show_toast(
                format!("La carpeta «{}» ya no existe", folder_name(folder)),
                cx,
            );
            return None;
        }
        let (project, name) = match self.projects.owner(folder) {
            Some(p) => (Some(p.path.clone()), p.label()),
            None => (None, ROOT_NAME.into()),
        };
        let cwd = Some(folder.to_path_buf());
        self.open_in(project, name, cwd, place, window, cx)
    }

    fn open_in(
        &mut self,
        project: Option<PathBuf>,
        name: String,
        cwd: Option<PathBuf>,
        place: OpenIn,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PaneId> {
        match self.space_of(project.as_deref()) {
            Some(i) => self.select_workspace(i, window, cx),
            None => {
                self.new_workspace_in(name, project, cwd, window, cx);
                return Some(self.active_pane());
            }
        }
        match place {
            OpenIn::SplitRight => {
                self.split_in(self.active_pane(), Axis::Horizontal, cwd, window, cx)?;
            }
            OpenIn::SplitDown => {
                self.split_in(self.active_pane(), Axis::Vertical, cwd, window, cx)?;
            }
            OpenIn::Tab => self.new_tab_in(cwd, window, cx),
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
            self.visit_project(&path, window, cx);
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
        // Sus pestañas siguen abiertas, en Raíz.
        if let Some(i) = self.space_of(Some(path)) {
            self.move_to_root(i, cx);
        }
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

    // --- Dibujo -----------------------------------------------------------------------

    pub(super) fn render_projects(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let rows: Vec<AnyElement> = self
            .projects
            .list()
            .iter()
            .enumerate()
            .map(|(i, p)| self.render_project(i, p, theme, cx))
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
            .max_h(relative(0.4))
            .overflow_y_scroll()
            .track_scroll(&self.projects_scroll)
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
                        .child(format!(
                            "Añade carpetas con + o arrástralas aquí desde {}.",
                            crate::platform::FILE_MANAGER
                        )),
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
            .child(scrollbar("projects-bar", &self.projects_scroll))
    }

    /// Fila de un proyecto: es también la de su espacio.
    fn render_project(
        &self,
        index: usize,
        project: &Project,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let path = project.path.clone();
        // Hasta la primera comprobación se supone que existe.
        let info = self.project_info.get(&path).cloned().unwrap_or(Info {
            exists: true,
            branch: None,
        });
        let space = self.space_of(Some(&path));
        let open = space.is_some();
        let active = space == Some(self.active) && self.overlay.is_none();
        let tabs = space.map_or(0, |i| self.workspaces[i].tabs.len());
        let panes = space
            .map(|i| self.workspaces[i].panes())
            .unwrap_or_default();
        let name = project.label();
        let renaming = self.rename.as_ref().filter(|r| r.project == path);
        let mut detail = match (&info.branch, info.exists) {
            (_, false) => "la carpeta no existe".to_string(),
            (Some(b), _) => b.clone(),
            (None, _) => project.location(),
        };
        if tabs > 1 {
            detail = format!("{tabs} pestañas · {detail}");
        }
        let mut kinds: Vec<AgentKind> = Vec::new();
        let mut attention = false;
        for id in &panes {
            attention |= self.manual_waits(*id, cx);
            let Some(view) = self.pane(*id).map(|v| v.read(cx)) else {
                continue;
            };
            attention |= view.attention;
            if let Some(a) = &view.process.agent
                && !kinds.contains(&a.kind)
            {
                kinds.push(a.kind);
            }
        }
        let hint: SharedString = format!("{}/{}", project.location(), folder_name(&path)).into();
        let group = format!("project-{index}");
        let menu_open = self.project_menu.as_ref().is_some_and(|m| m.path == path);
        let tint = alpha(theme.accent, 0.14);
        let drag = DraggedProject {
            path: path.clone(),
            name: name.clone().into(),
        };
        let (p_click, p_drop, p_menu, p_tab) = (path.clone(), path.clone(), path.clone(), path);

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
            .when(active, |d| d.bg(theme.wash(0.14)))
            .when(menu_open && !active, |d| d.bg(theme.wash(0.12)))
            .hover(|s| s.bg(theme.wash(0.1)))
            .when(!info.exists, |d| d.opacity(0.5))
            // Con un menú abierto, la ayuda emergente lo taparía.
            .when(self.project_menu.is_none(), |d| {
                d.tooltip(move |_, cx| tip(hint.clone(), cx))
            })
            .when(active, |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(-4.))
                        .top(px(11.))
                        .w(px(3.))
                        .h(px(18.))
                        .rounded_full()
                        .bg(hex(theme.accent)),
                )
            })
            .child(icon(
                if info.branch.is_some() {
                    Icon::Branch
                } else {
                    Icon::Folder
                },
                15.,
                hex(if open { theme.accent } else { theme.faint }),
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
                            .font_weight(if active {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(hex(if open { theme.text } else { theme.muted }))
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
            .when(attention, |d| {
                d.child(icon(Icon::Bell, 12., hex(theme.warning)))
            })
            .children(
                kinds
                    .into_iter()
                    .take(3)
                    .map(|k| agent_badge(k, px(18.), theme)),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .invisible()
                    .absolute()
                    .right(px(6.))
                    .rounded(px(6.))
                    .bg(hex(theme.raised))
                    .group_hover(group, |s| s.visible())
                    .when(info.exists, |d| {
                        d.child(
                            icon_button(
                                ("project-tab", index),
                                Icon::Plus,
                                "Nueva pestaña en este proyecto",
                                theme,
                            )
                            .on_click(cx.listener(
                                move |r, _, w, cx| {
                                    cx.stop_propagation();
                                    r.open_project(&p_tab, OpenIn::Tab, w, cx);
                                },
                            )),
                        )
                    })
                    .children(space.map(|i| {
                        icon_button(
                            ("project-close", index),
                            Icon::Close,
                            "Cerrar sus pestañas",
                            theme,
                        )
                        .on_click(cx.listener(move |r, _, w, cx| {
                            cx.stop_propagation();
                            r.close_workspace(i, w, cx);
                        }))
                    })),
            )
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
                if r.rename.is_some() || e.is_right_click() {
                    return;
                }
                if e.click_count() == 2 {
                    r.begin_project_rename(&p_click, w, cx);
                } else {
                    r.visit_project(&p_click, w, cx);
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
        let space = self.space_of(Some(&path));
        let agents: Vec<AgentKind> = self.installed_agents().iter().copied().take(4).collect();

        let open = |id: &'static str, text: &'static str, place: OpenIn, cx: &mut Context<Self>| {
            let path = path.clone();
            menu_item(id, text, exists, &theme).when(exists, |d| {
                d.on_click(cx.listener(move |r, _, w, cx| {
                    r.open_project(&path, place, w, cx);
                }))
            })
        };
        let visit = path.clone();
        let mut panel = menu_panel(&theme)
            .child(
                menu_item(
                    "p-visit",
                    if space.is_some() {
                        "Ir al proyecto"
                    } else {
                        "Abrir proyecto"
                    },
                    exists || space.is_some(),
                    &theme,
                )
                .on_click(cx.listener(move |r, _, w, cx| r.visit_project(&visit, w, cx))),
            )
            .child(open("p-tab", "Nueva pestaña", OpenIn::Tab, cx))
            .child(open(
                "p-right",
                "Dividir a la derecha",
                OpenIn::SplitRight,
                cx,
            ))
            .child(open("p-down", "Dividir hacia abajo", OpenIn::SplitDown, cx));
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
                menu_item(
                    "p-finder",
                    format!("Mostrar en {}", crate::platform::FILE_MANAGER),
                    exists,
                    &theme,
                )
                .when(exists, |d| {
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
            .children(space.map(|i| {
                menu_item("p-close", "Cerrar sus pestañas", true, &theme).on_click(cx.listener(
                    move |r, _, w, cx| {
                        r.project_menu = None;
                        r.close_workspace(i, w, cx);
                    },
                ))
            }))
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
