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
        NewWorkspace,
        RenameWorkspace,
        CloseWorkspace,
        NextWorkspace,
        PreviousWorkspace,
        AddProject,
        AddCurrentProject,
        OpenProject,
        SavedCommands,
        GroupTabs,
        NewTab,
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
    let mut keys = vec![
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("cmd-alt-h", HideOthers, None),
        KeyBinding::new("cmd-,", OpenSettings, None),
        KeyBinding::new("cmd-shift-,", ReloadConfig, None),
        KeyBinding::new("cmd-shift-t", CycleTheme, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("ctrl-cmd-f", ToggleFullscreen, None),
        // Terminal
        KeyBinding::new("cmd-c", Copy, T),
        KeyBinding::new("cmd-v", Paste, T),
        KeyBinding::new("cmd-a", SelectAll, T),
        KeyBinding::new("cmd-f", Find, T),
        KeyBinding::new("cmd-k", ClearBuffer, T),
        KeyBinding::new("cmd-up", PreviousBlock, T),
        KeyBinding::new("cmd-down", NextBlock, T),
        KeyBinding::new("shift-pageup", ScrollPageUp, T),
        KeyBinding::new("shift-pagedown", ScrollPageDown, T),
        KeyBinding::new("cmd-home", ScrollTop, T),
        KeyBinding::new("cmd-end", ScrollBottom, T),
        // Espacios
        KeyBinding::new("cmd-n", NewWorkspace, None),
        KeyBinding::new("cmd-shift-r", RenameWorkspace, None),
        KeyBinding::new("cmd-shift-]", NextWorkspace, None),
        KeyBinding::new("cmd-shift-[", PreviousWorkspace, None),
        // Proyectos
        KeyBinding::new("cmd-o", OpenProject, None),
        // Pestañas
        KeyBinding::new("cmd-t", NewTab, None),
        KeyBinding::new("cmd-shift-w", CloseTab, None),
        KeyBinding::new("ctrl-tab", NextTab, None),
        KeyBinding::new("ctrl-shift-tab", PreviousTab, None),
        // Paneles
        KeyBinding::new("cmd-d", SplitRight, None),
        KeyBinding::new("cmd-shift-d", SplitDown, None),
        KeyBinding::new("cmd-w", ClosePane, None),
        KeyBinding::new("cmd-shift-enter", ToggleZoom, None),
        KeyBinding::new("cmd-alt-left", FocusLeft, None),
        KeyBinding::new("cmd-alt-right", FocusRight, None),
        KeyBinding::new("cmd-alt-up", FocusUp, None),
        KeyBinding::new("cmd-alt-down", FocusDown, None),
        KeyBinding::new("cmd-]", NextPane, None),
        KeyBinding::new("cmd-[", PreviousPane, None),
        KeyBinding::new("cmd-ctrl-left", GrowLeft, None),
        KeyBinding::new("cmd-ctrl-right", GrowRight, None),
        KeyBinding::new("cmd-ctrl-up", GrowUp, None),
        KeyBinding::new("cmd-ctrl-down", GrowDown, None),
        KeyBinding::new("cmd-ctrl-=", EqualizePanes, None),
        // Vistas
        KeyBinding::new("cmd-b", ToggleSidebar, None),
        KeyBinding::new("cmd-u", ToggleStats, None),
        KeyBinding::new("cmd-shift-g", ToggleChanges, None),
        KeyBinding::new("cmd-shift-h", ToggleSessions, None),
        KeyBinding::new("cmd-shift-e", ToggleFiles, None),
        // Editor
        KeyBinding::new("cmd-s", SaveFile, None),
        KeyBinding::new("cmd-c", Copy, E),
        KeyBinding::new("cmd-v", Paste, E),
        KeyBinding::new("cmd-a", SelectAll, E),
        KeyBinding::new("cmd-f", Find, E),
        KeyBinding::new("cmd-p", TogglePalette, None),
        KeyBinding::new("cmd-shift-p", TogglePalette, None),
        KeyBinding::new("cmd-r", CommandHistory, None),
        KeyBinding::new("cmd-alt-p", SavedCommands, None),
        KeyBinding::new("cmd-j", NextAgent, None),
        KeyBinding::new("cmd-=", IncreaseFont, None),
        KeyBinding::new("cmd-+", IncreaseFont, None),
        KeyBinding::new("cmd--", DecreaseFont, None),
        KeyBinding::new("cmd-0", ResetFont, None),
    ];
    for i in 1..=9 {
        keys.push(KeyBinding::new(
            &format!("cmd-{i}"),
            SelectWorkspace(i - 1),
            None,
        ));
        keys.push(KeyBinding::new(
            &format!("cmd-alt-{i}"),
            SelectProject(i - 1),
            None,
        ));
    }
    cx.bind_keys(keys);
}
