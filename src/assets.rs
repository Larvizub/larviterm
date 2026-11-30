//! Iconos SVG incrustados. Trazo simple de 1.5 px en una rejilla de 16×16.

use std::borrow::Cow;

use anyhow::Result;
use gpui::{AssetSource, SharedString};

macro_rules! icons {
    ($($name:ident = $file:literal => $body:literal;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Icon { $($name),* }

        impl Icon {
            pub fn path(self) -> &'static str {
                match self { $(Icon::$name => concat!("icons/", $file, ".svg")),* }
            }
        }

        fn source(path: &str) -> Option<&'static str> {
            match path {
                $(concat!("icons/", $file, ".svg") => Some(concat!(
                    r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="#000" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">"##,
                    $body,
                    "</svg>"
                )),)*
                _ => None,
            }
        }

        #[cfg(test)]
        const ALL: &[Icon] = &[$(Icon::$name),*];
    };
}

icons! {
    Sidebar = "sidebar" => r#"<rect x="2" y="3" width="12" height="10" rx="2"/><path d="M6.5 3v10"/>"#;
    Plus = "plus" => r#"<path d="M8 3.5v9M3.5 8h9"/>"#;
    Close = "close" => r#"<path d="M4.5 4.5l7 7M11.5 4.5l-7 7"/>"#;
    SplitRight = "split-right" => r#"<rect x="2" y="3" width="12" height="10" rx="2"/><path d="M8 3v10"/>"#;
    SplitDown = "split-down" => r#"<rect x="2" y="3" width="12" height="10" rx="2"/><path d="M2 8h12"/>"#;
    Grid = "grid" => r#"<rect x="2.5" y="2.5" width="4.5" height="4.5" rx="1"/><rect x="9" y="2.5" width="4.5" height="4.5" rx="1"/><rect x="2.5" y="9" width="4.5" height="4.5" rx="1"/><rect x="9" y="9" width="4.5" height="4.5" rx="1"/>"#;
    Search = "search" => r#"<circle cx="7" cy="7" r="4"/><path d="M10 10l3.5 3.5"/>"#;
    Chart = "chart" => r#"<path d="M3 13V8.5M8 13V3M13 13V6"/>"#;
    Terminal = "terminal" => r#"<path d="M3.5 4.5L7 8l-3.5 3.5M8.5 11.5h4"/>"#;
    Folder = "folder" => r#"<path d="M2.500 5A1.500 1.500 0 0 1 4 3.500h2.200l1.500 1.700H12a1.500 1.500 0 0 1 1.500 1.500v4.800A1.500 1.500 0 0 1 12 13H4a1.500 1.500 0 0 1-1.500-1.500z"/>"#;
    Maximize = "maximize" => r#"<path d="M9.500 3H13v3.500M6.500 13H3V9.500M13 3L9 7M3 13l4-4"/>"#;
    Minimize = "minimize" => r#"<path d="M13 6.500H9.500V3M3 9.500h3.500V13M9.500 6.500L13.500 2.500M6.500 9.500l-4 4"/>"#;
    Copy = "copy" => r#"<rect x="5.500" y="5.500" width="8" height="8" rx="1.500"/><path d="M10.500 3.500v-.5A1 1 0 0 0 9.500 2H3.500A1.500 1.500 0 0 0 2 3.500v6a1 1 0 0 0 1 1h.5"/>"#;
    Rerun = "rerun" => r#"<path d="M13 8a5 5 0 1 1-1.600-3.700M13 2.500v3h-3"/>"#;
    ChevronDown = "chevron-down" => r#"<path d="M4 6.500L8 10.500l4-4"/>"#;
    ChevronUp = "chevron-up" => r#"<path d="M4 9.500L8 5.500l4 4"/>"#;
    Agent = "agent" => r#"<path d="M8 2v3M8 11v3M2 8h3M11 8h3M4 4l1.800 1.800M10.200 10.200L12 12M12 4l-1.800 1.800M5.800 10.200L4 12"/>"#;
    Bell = "bell" => r#"<path d="M4 11V7a4 4 0 0 1 8 0v4l1 1.200H3zM6.800 14h2.400"/>"#;
    Clock = "clock" => r#"<circle cx="8" cy="8" r="5.500"/><path d="M8 5v3.200l2 1.300"/>"#;
    Check = "check" => r#"<path d="M3.500 8.500l3 3 6-7"/>"#;
    Settings = "settings" => r#"<path d="M2.500 5h6M11.500 5h2M2.500 11h2M7.500 11h6"/><circle cx="10" cy="5" r="1.500"/><circle cx="6" cy="11" r="1.500"/>"#;
    Layers = "layers" => r#"<path d="M8 2.500l5.500 3L8 8.500l-5.500-3zM2.500 8.500L8 11.500l5.500-3M2.500 11L8 14l5.500-3"/>"#;
    Branch = "branch" => r#"<circle cx="4.500" cy="4" r="1.750"/><circle cx="4.500" cy="12" r="1.750"/><circle cx="11.500" cy="5.500" r="1.750"/><path d="M4.500 5.750v4.500M11.500 7.250c0 2.500-3 2.500-5.500 3.500"/>"#;
    Minus = "minus" => r#"<path d="M3.500 8h9"/>"#;
    Undo = "undo" => r#"<path d="M5.500 3L2.500 6l3 3M3 6h6a4 4 0 0 1 0 8H6.500"/>"#;
    Refresh = "refresh" => r#"<path d="M13 6.500A5.200 5.200 0 0 0 3.400 5.500M3 9.500a5.200 5.200 0 0 0 9.600 1M3.200 2.500v3h3M12.800 13.500v-3h-3"/>"#;
    User = "user" => r#"<circle cx="8" cy="5.500" r="2.750"/><path d="M2.800 13.500c.6-2.500 2.700-3.800 5.200-3.800s4.600 1.300 5.200 3.800"/>"#;
    Trash = "trash" => r#"<path d="M3 4.500h10M6.500 4.500V3h3v1.500M4.500 4.500l.6 8.500h5.800l.6-8.500"/>"#;
    External = "external" => r#"<path d="M9 3h4v4M13 3L7.500 8.500M11.500 9.500V13H3V4.500h3.500"/>"#;
    PullRequest = "pull-request" => r#"<circle cx="4.500" cy="4" r="1.750"/><circle cx="4.500" cy="12" r="1.750"/><circle cx="11.500" cy="12" r="1.750"/><path d="M4.500 5.750v4.500M11.500 10.250V6.500A2.500 2.500 0 0 0 9 4H7.500M9 2.500L7.500 4 9 5.500"/>"#;
    History = "history" => r#"<path d="M3.200 5.200A5.500 5.500 0 1 1 2.500 8M3 2.500v2.900h2.900M8 5v3.200l2 1.300"/>"#;
    Play = "play" => r#"<path d="M5.500 3.800v8.400l6.500-4.200z"/>"#;
    Arrow = "arrow" => r#"<path d="M3 8h10M9 4l4 4-4 4"/>"#;
}

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(source(path).map(|s| Cow::Borrowed(s.as_bytes())))
    }

    fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_resolves() {
        for icon in ALL {
            assert!(Assets.load(icon.path()).unwrap().is_some(), "{icon:?}");
        }
        assert!(Assets.load("icons/nope.svg").unwrap().is_none());
    }
}
