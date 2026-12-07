//! Larviterm: terminal nativa para macOS y Windows con espacios divididos y
//! estadísticas de agentes de IA.

// En Windows, sin ventana de consola detrás de la app.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod actions;
mod agents;
mod assets;
#[cfg(feature = "automation")]
mod automation;
mod commands;
mod config;
mod editor;
mod files;
mod git;
mod layout;
mod limits;
mod manual;
mod platform;
mod projects;
mod session;
mod sessions;
mod terminal;
mod theme;
mod ui;
mod update;
mod usage;

use gpui::{
    App, Application, Bounds, Menu, MenuItem, OsAction, SharedString, TitlebarOptions,
    WindowBounds, WindowOptions, point, prelude::*, px, size,
};

use actions::*;
use config::{Config, Settings};
use session::Session;
use theme::Theme;
use ui::dashboard::UsageModel;
use ui::workspace::{Root, apply_background, background_for, session_path};

fn main() {
    // Claude Code llama al ejecutable para su línea de estado (ver `limits`).
    #[cfg(windows)]
    {
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        if args.len() == 2 && args[0] == "--claude-status" {
            let code = limits::windows::status_line(std::path::Path::new(&args[1]));
            std::process::exit(code);
        }
    }
    clean_environment();
    let app = Application::new().with_assets(assets::Assets);
    app.run(|cx: &mut App| {
        let data = config::data_dir();
        git::env::warm_up();
        let mut session = Session::load(&session_path());
        migrate_session(&mut session);
        let (config, mut notice) = Config::load();

        cx.set_global(Theme::by_id(&config.theme));
        let fonts = cx.text_system().all_font_names();
        let shell_dir = match terminal::shell::install_integration(&data) {
            Ok(dir) => Some(dir),
            Err(e) => {
                notice.get_or_insert(format!("Sin integración de shell: {e}"));
                None
            }
        };
        let background = background_for(&config);
        let track_usage = config.agents.track_usage;
        let prices = config.prices();
        cx.set_global(Settings {
            font_family: Settings::resolve_font(&config.font.family, &fonts),
            font_size: config.font.size,
            shell_dir,
            claude_settings: limits::install(&limits::dir(), limits::own_status_line().as_ref())
                .ok(),
            config,
        });

        actions::bind(cx);
        set_menus(cx);
        cx.on_action(|_: &Hide, cx| cx.hide());
        cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
        // Larviterm vive en una ventana: al cerrarla, termina.
        cx.on_window_closed(|cx| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();

        let bounds = match session.window {
            Some([x, y, w, h]) if w >= 400.0 && h >= 300.0 => {
                Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
            }
            _ => Bounds::centered(None, size(px(1280.), px(820.)), cx),
        };
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some(SharedString::from("Larviterm")),
                appears_transparent: true,
                traffic_light_position: Some(point(px(15.), px(14.))),
            }),
            window_background: background,
            window_min_size: Some(size(px(560.), px(360.))),
            ..Default::default()
        };
        let usage = cx.new(|cx| {
            let service = track_usage.then(|| {
                usage::Service::start(data.join("usage.db"), usage::Sources::detect(), prices)
            });
            UsageModel::new(service, cx)
        });
        #[cfg(target_os = "macos")]
        platform::disable_native_window_drag();
        let window = cx
            .open_window(options, |window, cx| {
                apply_background(&Settings::get(cx).config, window);
                let root = cx.new(|cx| Root::new(session, usage, notice, window, cx));
                let weak = root.downgrade();
                window.on_window_should_close(cx, move |window, cx| {
                    weak.update(cx, |r, cx| r.should_close(window, cx))
                        .unwrap_or(true)
                });
                root
            })
            .expect("no se pudo abrir la ventana");
        cx.activate(true);

        #[cfg(feature = "automation")]
        automation::start(window, cx);
        #[cfg(not(feature = "automation"))]
        let _ = window;
    });
}

/// Antes el tema y el tamaño elegidos al vuelo vivían en la sesión; ahora todo
/// está en config.toml.
fn migrate_session(session: &mut Session) {
    if let Some(theme) = session.theme.take() {
        let _ = Config::store("theme", theme);
    }
    if let Some(size) = session.font_size.take() {
        let _ = Config::store("font.size", size as f64);
    }
}

/// Quita variables que identifican a *otra* terminal o agente: si se heredan,
/// los programas de los paneles creerían correr dentro de ellos.
fn clean_environment() {
    let stale: Vec<String> = std::env::vars()
        .map(|(k, _)| k)
        .filter(|k| {
            k == "CLAUDECODE"
                || k.starts_with("CLAUDE_CODE_")
                || k == "LARVITERM_PANE"
                || k == "LARVITERM_CLAUDE_SETTINGS"
                || k.starts_with("ITERM_")
                || k.starts_with("KITTY_")
                || k.starts_with("WARP_")
                || k.starts_with("GHOSTTY_")
                || [
                    "TERM_SESSION_ID",
                    "LC_TERMINAL",
                    "LC_TERMINAL_VERSION",
                    "TMUX",
                    "TMUX_PANE",
                ]
                .contains(&k.as_str())
        })
        .collect();
    for key in stale {
        // SAFETY: se ejecuta al inicio de `main`, antes de crear ningún hilo.
        unsafe { std::env::remove_var(key) };
    }
}

fn set_menus(cx: &mut App) {
    cx.set_menus(vec![
        Menu {
            name: "Larviterm".into(),
            items: vec![
                MenuItem::action("Configuración…", OpenSettings),
                MenuItem::action("Cuenta de GitHub…", GithubAccount),
                MenuItem::action("Editar config.toml", OpenConfig),
                MenuItem::action("Recargar configuración", ReloadConfig),
                MenuItem::action("Cambiar tema", CycleTheme),
                MenuItem::separator(),
                MenuItem::action("Ocultar Larviterm", Hide),
                MenuItem::action("Ocultar los demás", HideOthers),
                MenuItem::separator(),
                MenuItem::action("Salir de Larviterm", Quit),
            ],
        },
        Menu {
            name: "Archivo".into(),
            items: vec![
                MenuItem::action("Nueva terminal en Raíz", NewRootTab),
                MenuItem::action("Nueva pestaña", NewTab),
                MenuItem::action("Nueva pestaña en Modo Manual", NewManualTab),
                MenuItem::separator(),
                MenuItem::action("Guardar archivo", SaveFile),
                MenuItem::separator(),
                MenuItem::action("Abrir proyecto…", OpenProject),
                MenuItem::action("Añadir carpeta a proyectos…", AddProject),
                MenuItem::action("Añadir la carpeta actual", AddCurrentProject),
                MenuItem::action("Repartir pestañas en sus proyectos", GroupTabs),
                MenuItem::separator(),
                MenuItem::action("Renombrar proyecto", RenameProject),
                MenuItem::separator(),
                MenuItem::action("Cerrar panel", ClosePane),
                MenuItem::action("Cerrar pestaña", CloseTab),
                MenuItem::action("Cerrar todas sus pestañas", CloseWorkspace),
            ],
        },
        Menu {
            name: "Edición".into(),
            items: vec![
                MenuItem::os_action("Copiar", Copy, OsAction::Copy),
                MenuItem::os_action("Pegar", Paste, OsAction::Paste),
                MenuItem::os_action("Seleccionar todo", SelectAll, OsAction::SelectAll),
                MenuItem::separator(),
                MenuItem::action("Buscar", Find),
                MenuItem::action("Limpiar panel", ClearBuffer),
                MenuItem::separator(),
                MenuItem::action("Bloque anterior", PreviousBlock),
                MenuItem::action("Bloque siguiente", NextBlock),
            ],
        },
        Menu {
            name: "Paneles".into(),
            items: vec![
                MenuItem::action("Dividir a la derecha", SplitRight),
                MenuItem::action("Dividir hacia abajo", SplitDown),
                MenuItem::separator(),
                MenuItem::action("Ampliar o restaurar", ToggleZoom),
                MenuItem::action("Igualar tamaños", EqualizePanes),
                MenuItem::action("Intercambiar con el siguiente", SwapNext),
                MenuItem::separator(),
                MenuItem::action("Dos columnas", LayoutColumns),
                MenuItem::action("Tres columnas", LayoutThreeColumns),
                MenuItem::action("Dos filas", LayoutRows),
                MenuItem::action("Cuadrícula 2×2", LayoutGrid),
                MenuItem::action("Principal y pila", LayoutMainStack),
            ],
        },
        Menu {
            name: "Agentes".into(),
            items: vec![
                MenuItem::action("Estadísticas", ToggleStats),
                MenuItem::action("Historial de sesiones", ToggleSessions),
                MenuItem::action("Ir al agente que espera", NextAgent),
            ],
        },
        Menu {
            name: "Ver".into(),
            items: vec![
                MenuItem::action("Paleta de comandos", TogglePalette),
                MenuItem::action("Historial de comandos", CommandHistory),
                MenuItem::action("Comandos guardados", SavedCommands),
                MenuItem::action("Barra lateral", ToggleSidebar),
                MenuItem::action("Archivos", ToggleFiles),
                MenuItem::action("Panel de cambios", ToggleChanges),
                MenuItem::action("Pull requests", TogglePullRequests),
                MenuItem::separator(),
                MenuItem::action("Aumentar letra", IncreaseFont),
                MenuItem::action("Reducir letra", DecreaseFont),
                MenuItem::action("Tamaño original", ResetFont),
                MenuItem::separator(),
                MenuItem::action("Pantalla completa", ToggleFullscreen),
            ],
        },
        Menu {
            name: "Ventana".into(),
            items: vec![
                MenuItem::action("Minimizar", Minimize),
                MenuItem::action("Proyecto siguiente", NextWorkspace),
                MenuItem::action("Proyecto anterior", PreviousWorkspace),
            ],
        },
    ]);
}
