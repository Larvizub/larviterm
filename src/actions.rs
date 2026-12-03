//! Acciones y atajos de teclado.

use gpui::{App, KeyBinding, actions};

actions!(
    larviterm,
    [
        Quit,
        Hide,
        HideOthers,
        OpenSettings,
        OpenConfig,
        ReloadConfig,
        CycleTheme,
        Copy,
        Paste,
        SelectAll,
        Find,
        ClearBuffer,
        PreviousBlock,
        NextBlock,
        ScrollPageUp,
        ScrollPageDown,
        ScrollTop,
        ScrollBottom,
        NewRootTab,
        RenameProject,
        CloseWorkspace,
        NextWorkspace,
        PreviousWorkspace,
        AddProject,
        AddCurrentProject,
        OpenProject,
        SavedCommands,
        GroupTabs,
        NewTab,
        NewManualTab,
        CloseTab,
        NextTab,
        PreviousTab,
        SplitRight,
        SplitDown,
        ClosePane,
        ToggleZoom,
        EqualizePanes,
        FocusLeft,
        FocusRight,
        FocusUp,
        FocusDown,
        NextPane,
        PreviousPane,
        GrowLeft,
        GrowRight,
        GrowUp,
        GrowDown,
        SwapNext,
        LayoutColumns,
        LayoutThreeColumns,
        LayoutRows,
        LayoutGrid,
        LayoutMainStack,
        ToggleSidebar,
        ToggleStats,
        ToggleChanges,
        ToggleSessions,
        ToggleFiles,
        TogglePullRequests,
        SaveFile,
        GithubAccount,
        TogglePalette,
        CommandHistory,
        NextAgent,
        IncreaseFont,
        DecreaseFont,
        ResetFont,
        Minimize,
        ToggleFullscreen
    ]
);

#[derive(Clone, PartialEq, Debug, serde::Deserialize, gpui::Action)]
#[action(namespace = larviterm, no_json)]
pub struct SelectWorkspace(pub usize);

#[derive(Clone, PartialEq, Debug, serde::Deserialize, gpui::Action)]
#[action(namespace = larviterm, no_json)]
pub struct SelectProject(pub usize);

pub fn bind(cx: &mut App) {
    const T: Option<&str> = Some("Terminal");
    const E: Option<&str> = Some("Editor");
    let mut keys = Vec::new();
    // Cada atajo se escribe como en macOS y se traduce al de esta plataforma.
    macro_rules! key {
        ($mac:expr, $action:expr, $context:expr) => {
            if let Some(k) = shortcut($mac, $context) {
                keys.push(KeyBinding::new(&k, $action, $context));
            }
        };
    }
    key!("cmd-q", Quit, None);
    key!("cmd-h", Hide, None);
    key!("cmd-alt-h", HideOthers, None);
    key!("cmd-,", OpenSettings, None);
    key!("cmd-shift-,", ReloadConfig, None);
    key!("cmd-shift-t", CycleTheme, None);
    key!("cmd-m", Minimize, None);
    key!("ctrl-cmd-f", ToggleFullscreen, None);
    // Terminal
    key!("cmd-c", Copy, T);
    key!("cmd-v", Paste, T);
    key!("cmd-a", SelectAll, T);
    key!("cmd-f", Find, T);
    key!("cmd-k", ClearBuffer, T);
    key!("cmd-up", PreviousBlock, T);
    key!("cmd-down", NextBlock, T);
    key!("shift-pageup", ScrollPageUp, T);
    key!("shift-pagedown", ScrollPageDown, T);
    key!("cmd-home", ScrollTop, T);
    key!("cmd-end", ScrollBottom, T);
    // Raíz y proyectos
    key!("cmd-n", NewRootTab, None);
    key!("cmd-shift-r", RenameProject, None);
    key!("cmd-shift-]", NextWorkspace, None);
    key!("cmd-shift-[", PreviousWorkspace, None);
    key!("cmd-o", OpenProject, None);
    // Pestañas
    key!("cmd-t", NewTab, None);
    key!("cmd-shift-w", CloseTab, None);
    key!("ctrl-tab", NextTab, None);
    key!("ctrl-shift-tab", PreviousTab, None);
    // Paneles
    key!("cmd-d", SplitRight, None);
    key!("cmd-shift-d", SplitDown, None);
    key!("cmd-w", ClosePane, None);
    key!("cmd-shift-enter", ToggleZoom, None);
    key!("cmd-alt-left", FocusLeft, None);
    key!("cmd-alt-right", FocusRight, None);
    key!("cmd-alt-up", FocusUp, None);
    key!("cmd-alt-down", FocusDown, None);
    key!("cmd-]", NextPane, None);
    key!("cmd-[", PreviousPane, None);
    key!("cmd-ctrl-left", GrowLeft, None);
    key!("cmd-ctrl-right", GrowRight, None);
    key!("cmd-ctrl-up", GrowUp, None);
    key!("cmd-ctrl-down", GrowDown, None);
    key!("cmd-ctrl-=", EqualizePanes, None);
    // Vistas
    key!("cmd-b", ToggleSidebar, None);
    key!("cmd-u", ToggleStats, None);
    key!("cmd-shift-g", ToggleChanges, None);
    key!("cmd-shift-h", ToggleSessions, None);
    key!("cmd-shift-e", ToggleFiles, None);
    key!("cmd-alt-g", TogglePullRequests, None);
    // Editor
    key!("cmd-s", SaveFile, None);
    key!("cmd-c", Copy, E);
    key!("cmd-v", Paste, E);
    key!("cmd-a", SelectAll, E);
    key!("cmd-f", Find, E);
    key!("cmd-p", TogglePalette, None);
    key!("cmd-shift-p", TogglePalette, None);
    key!("cmd-r", CommandHistory, None);
    key!("cmd-alt-p", SavedCommands, None);
    key!("cmd-j", NextAgent, None);
    key!("cmd-=", IncreaseFont, None);
    key!("cmd-+", IncreaseFont, None);
    key!("cmd--", DecreaseFont, None);
    key!("cmd-0", ResetFont, None);
    for i in 1..=9 {
        key!(&format!("cmd-{i}"), SelectWorkspace(i - 1), None);
        key!(&format!("cmd-alt-{i}"), SelectProject(i - 1), None);
    }
    // Los de siempre en Windows, además de los que vienen de macOS.
    if cfg!(not(target_os = "macos")) {
        keys.extend([
            KeyBinding::new("ctrl-v", Paste, T),
            KeyBinding::new("shift-insert", Paste, T),
            KeyBinding::new("ctrl-insert", Copy, T),
            KeyBinding::new("ctrl-s", SaveFile, E),
            KeyBinding::new("ctrl-f4", CloseTab, None),
        ]);
    }
    cx.bind_keys(keys);
}

/// Modificadores al editar texto, según la plataforma.
pub mod text {
    use gpui::Modifiers;

    /// Copiar, pegar, deshacer…: ⌘ en macOS, Ctrl en Windows.
    pub fn command(m: &Modifiers) -> bool {
        m.secondary()
    }

    /// Saltar o borrar por palabras: ⌥ en macOS, Ctrl en Windows.
    pub fn word(m: &Modifiers) -> bool {
        if cfg!(target_os = "macos") {
            m.alt
        } else {
            m.control
        }
    }

    /// Ir al borde de la línea con las flechas (⌘). En Windows, Inicio y Fin.
    pub fn line(m: &Modifiers) -> bool {
        cfg!(target_os = "macos") && m.platform
    }

    /// Los de Emacs (⌃A, ⌃E…) que macOS ofrece en todos los campos.
    pub fn emacs(m: &Modifiers) -> bool {
        cfg!(target_os = "macos") && m.control
    }

    /// Ctrl+Inicio y Ctrl+Fin: al principio o al final del texto (Windows).
    pub fn document(m: &Modifiers) -> bool {
        !cfg!(target_os = "macos") && m.control
    }
}

/// Equivalentes en Windows. Ctrl sin más pertenece al programa del panel
/// (Ctrl+C, Ctrl+R…), así que, como en Windows Terminal, los de la app usan
/// Ctrl+Mayús o Alt; nunca Ctrl+Alt, que en teclados españoles es AltGr (@, #, €).
/// Vacío: sin atajo (está en la paleta de comandos).
const WINDOWS: &[(&str, &str)] = &[
    ("cmd-q", "alt-f4"),
    ("cmd-h", ""),
    ("cmd-alt-h", ""),
    ("cmd-,", "ctrl-,"),
    ("cmd-shift-,", ""),
    ("cmd-shift-t", "alt-shift-t"),
    ("cmd-m", ""),
    ("ctrl-cmd-f", "f11"),
    ("cmd-c", "ctrl-shift-c"),
    ("cmd-v", "ctrl-shift-v"),
    ("cmd-a", "ctrl-shift-a"),
    ("cmd-f", "ctrl-shift-f"),
    ("cmd-k", "ctrl-shift-k"),
    ("cmd-up", "ctrl-shift-up"),
    ("cmd-down", "ctrl-shift-down"),
    ("cmd-home", "ctrl-shift-home"),
    ("cmd-end", "ctrl-shift-end"),
    ("cmd-n", "ctrl-shift-n"),
    ("cmd-shift-r", "alt-shift-r"),
    ("cmd-shift-]", "ctrl-shift-pagedown"),
    ("cmd-shift-[", "ctrl-shift-pageup"),
    ("cmd-o", "ctrl-shift-o"),
    ("cmd-t", "ctrl-shift-t"),
    ("cmd-shift-w", "alt-shift-w"),
    ("cmd-d", "ctrl-shift-d"),
    ("cmd-shift-d", "alt-shift-d"),
    ("cmd-w", "ctrl-shift-w"),
    ("cmd-shift-enter", "ctrl-shift-enter"),
    ("cmd-alt-left", "alt-left"),
    ("cmd-alt-right", "alt-right"),
    ("cmd-alt-up", "alt-up"),
    ("cmd-alt-down", "alt-down"),
    ("cmd-]", "f6"),
    ("cmd-[", "shift-f6"),
    ("cmd-ctrl-left", "alt-shift-left"),
    ("cmd-ctrl-right", "alt-shift-right"),
    ("cmd-ctrl-up", "alt-shift-up"),
    ("cmd-ctrl-down", "alt-shift-down"),
    ("cmd-ctrl-=", ""),
    ("cmd-b", "ctrl-shift-b"),
    ("cmd-u", "ctrl-shift-u"),
    ("cmd-shift-g", "alt-shift-g"),
    ("cmd-shift-h", "alt-shift-h"),
    ("cmd-shift-e", "alt-shift-e"),
    ("cmd-alt-g", "ctrl-shift-g"),
    // Guardar va con Ctrl+S, solo en el editor (ver `bind`).
    ("cmd-s", ""),
    ("cmd-p", "ctrl-shift-p"),
    ("cmd-shift-p", "ctrl-shift-p"),
    ("cmd-r", "ctrl-shift-r"),
    ("cmd-alt-p", "alt-shift-p"),
    ("cmd-j", "ctrl-shift-j"),
    ("cmd-=", "ctrl-="),
    ("cmd-+", "ctrl-+"),
    ("cmd--", "ctrl--"),
    ("cmd-0", "ctrl-0"),
    // En los campos de texto, como en cualquier app de Windows.
    ("cmd-enter", "ctrl-enter"),
];

/// Modificadores (ordenados) y tecla de un atajo como `cmd-shift-d`.
fn parts(binding: &str) -> (Vec<&str>, &str) {
    let (mods, key) = match binding.rsplit_once('-') {
        Some((m, k)) if !k.is_empty() => (m, k),
        // «cmd--»: la tecla es el propio guion.
        Some((m, _)) => (m.trim_end_matches('-'), "-"),
        None => ("", binding),
    };
    let mut mods: Vec<&str> = mods.split('-').filter(|m| !m.is_empty()).collect();
    mods.sort_unstable();
    (mods, key)
}

/// El atajo de macOS traducido a esta plataforma; `None` si aquí no tiene.
pub fn shortcut(mac: &str, context: Option<&str>) -> Option<String> {
    if cfg!(target_os = "macos") {
        return Some(mac.to_string());
    }
    windows_shortcut(mac, context)
}

fn windows_shortcut(mac: &str, context: Option<&str>) -> Option<String> {
    // En el editor, ⌘ es Ctrl como en cualquier editor de Windows.
    if context == Some("Editor") {
        return Some(mac.replace("cmd-", "ctrl-"));
    }
    let (mods, key) = parts(mac);
    if key.len() == 1 && key.chars().all(|c| c.is_ascii_digit()) {
        match mods[..] {
            ["cmd"] => return Some(format!("ctrl-{key}")),
            ["alt", "cmd"] => return Some(format!("alt-{key}")),
            _ => {}
        }
    }
    match WINDOWS
        .iter()
        .find(|(m, _)| parts(m) == (mods.clone(), key))
    {
        Some((_, w)) => (!w.is_empty()).then(|| w.to_string()),
        // Los que no usan ⌘ valen igual.
        None => (!mac.contains("cmd")).then(|| mac.to_string()),
    }
}

/// Texto del atajo para ayudas y tooltips («⇧⌘D», «Ctrl+Mayús+D»).
pub fn label(mac: &str) -> String {
    label_in(mac, None)
}

pub fn label_in(mac: &str, context: Option<&str>) -> String {
    shortcut(mac, context)
        .map(|k| crate::ui::palette::pretty_keys(&k))
        .unwrap_or_default()
}

/// «Cerrar ⌘W» o, si aquí no tiene atajo, solo «Cerrar».
pub fn with_key(text: &str, mac: &str) -> String {
    match label(mac) {
        k if k.is_empty() => text.to_string(),
        k => format!("{text} {k}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_keeps_ctrl_for_the_terminal() {
        let w = |m: &str| windows_shortcut(m, None);
        assert_eq!(w("cmd-d").as_deref(), Some("ctrl-shift-d"));
        assert_eq!(w("ctrl-cmd-right").as_deref(), Some("alt-shift-right"));
        assert_eq!(w("alt-cmd-p").as_deref(), Some("alt-shift-p"));
        assert_eq!(w("cmd-3").as_deref(), Some("ctrl-3"));
        assert_eq!(w("alt-cmd-3").as_deref(), Some("alt-3"));
        assert_eq!(w("cmd--").as_deref(), Some("ctrl--"));
        assert_eq!(w("cmd-h"), None);
        assert_eq!(w("shift-enter").as_deref(), Some("shift-enter"));
        assert_eq!(w("cmd-zz"), None, "uno de macOS sin traducir");
        assert_eq!(
            windows_shortcut("cmd-shift-k", Some("Editor")).as_deref(),
            Some("ctrl-shift-k")
        );
        // Ningún atajo de la app con Ctrl+Alt (AltGr) ni con Ctrl y una letra sola.
        for (_, k) in WINDOWS {
            let (mods, key) = parts(k);
            assert!(!(mods.contains(&"ctrl") && mods.contains(&"alt")), "{k}");
            assert!(
                !(mods == ["ctrl"]
                    && key.len() == 1
                    && key.chars().all(|c| c.is_ascii_alphabetic())),
                "{k}"
            );
        }
    }
}
