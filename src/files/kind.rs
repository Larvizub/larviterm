//! Icono y color de cada tipo de archivo.

use gpui::Hsla;

use crate::assets::Icon;
use crate::theme::{Theme, hex};

/// Color de un icono, siempre de la paleta del tema.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tint {
    Red,
    Orange,
    Yellow,
    Green,
    Cyan,
    Blue,
    Magenta,
    Muted,
    Faint,
}

impl Tint {
    pub fn color(self, theme: &Theme) -> Hsla {
        hex(match self {
            Tint::Red => theme.ansi[1],
            Tint::Green => theme.ansi[2],
            Tint::Yellow => theme.ansi[3],
            Tint::Blue => theme.ansi[4],
            Tint::Magenta => theme.ansi[5],
            Tint::Cyan => theme.ansi[6],
            Tint::Orange => theme.series[0],
            Tint::Muted => theme.muted,
            Tint::Faint => theme.faint,
        })
    }
}

/// Icono de una carpeta según su nombre.
pub fn folder(name: &str, open: bool) -> (Icon, Tint) {
    let tint = match name.to_lowercase().as_str() {
        "src" | "app" | "lib" | "source" | "sources" | "packages" | "pages" | "components"
        | "views" | "modules" => Tint::Blue,
        "test" | "tests" | "__tests__" | "spec" | "specs" | "e2e" | "cypress" => Tint::Green,
        "doc" | "docs" | "documentation" | "wiki" => Tint::Cyan,
        "assets" | "public" | "static" | "images" | "img" | "icons" | "media" | "fonts"
        | "resources" => Tint::Magenta,
        "scripts" | "bin" | "tools" => Tint::Yellow,
        "config" | "configs" | ".config" | ".vscode" | ".github" | ".claude" | ".idea" => {
            Tint::Orange
        }
        "node_modules" | "target" | "dist" | "build" | "out" | ".next" | "vendor" | "venv"
        | ".venv" | "__pycache__" | ".git" | "coverage" | "pods" => Tint::Faint,
        _ => Tint::Muted,
    };
    let icon = if open { Icon::FolderOpen } else { Icon::Folder };
    (icon, tint)
}

/// Icono de un archivo por su nombre o su extensión.
pub fn file(name: &str) -> (Icon, Tint) {
    let name = name.to_lowercase();
    if let Some(found) = by_name(&name) {
        return found;
    }
    // Pruebas: se reconocen antes que su lenguaje.
    let stem_is_test = [".test.", ".spec.", "_test.", "_spec."]
        .iter()
        .any(|m| name.contains(m));
    if stem_is_test {
        return (Icon::Flask, Tint::Green);
    }
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
    by_extension(ext)
}

fn by_name(name: &str) -> Option<(Icon, Tint)> {
    Some(match name {
        "package.json" | "cargo.toml" | "go.mod" | "pyproject.toml" | "requirements.txt"
        | "gemfile" | "composer.json" | "pom.xml" | "build.gradle" | "build.gradle.kts"
        | "podfile" | "pubspec.yaml" | "package.swift" | "deno.json" => {
            (Icon::Package, Tint::Orange)
        }
        "package-lock.json" | "cargo.lock" | "yarn.lock" | "pnpm-lock.yaml" | "poetry.lock"
        | "gemfile.lock" | "composer.lock" | "go.sum" | "bun.lockb" | "bun.lock"
        | "podfile.lock" | "uv.lock" => (Icon::Lock, Tint::Faint),
        "claude.md" | "agents.md" | "gemini.md" | ".cursorrules" => (Icon::Agent, Tint::Orange),
        "dockerfile"
        | "containerfile"
        | ".dockerignore"
        | "docker-compose.yml"
        | "docker-compose.yaml"
        | "compose.yml"
        | "compose.yaml" => (Icon::Docker, Tint::Blue),
        "makefile" | "gnumakefile" | "cmakelists.txt" | "justfile" | "rakefile" => {
            (Icon::Hammer, Tint::Yellow)
        }
        "firebase.json"
        | ".firebaserc"
        | "firestore.rules"
        | "firestore.indexes.json"
        | "storage.rules"
        | "database.rules.json"
        | "dataconnect.yaml" => (Icon::Flame, Tint::Orange),
        ".gitignore" | ".gitattributes" | ".gitmodules" | ".gitkeep" | ".mailmap" => {
            (Icon::Branch, Tint::Orange)
        }
        ".editorconfig" | ".prettierrc" | ".eslintrc" | ".npmrc" | ".nvmrc" | ".babelrc"
        | ".tool-versions" => (Icon::Settings, Tint::Muted),
        _ if name.starts_with("dockerfile.") => (Icon::Docker, Tint::Blue),
        _ if name == ".env" || name.starts_with(".env.") => (Icon::Key, Tint::Yellow),
        _ if name.starts_with("license") || name.starts_with("licence") || name == "copying" => {
            (Icon::Scale, Tint::Yellow)
        }
        _ if name.starts_with("readme") || name.starts_with("changelog") => {
            (Icon::Book, Tint::Cyan)
        }
        _ => return None,
    })
}

fn by_extension(ext: &str) -> (Icon, Tint) {
    use Icon::*;
    match ext {
        "rs" => (Rust, Tint::Orange),
        "js" | "mjs" | "cjs" => (Js, Tint::Yellow),
        "ts" | "mts" | "cts" => (Ts, Tint::Blue),
        "jsx" | "tsx" => (React, Tint::Cyan),
        "vue" => (Vue, Tint::Green),
        "svelte" => (Svelte, Tint::Orange),
        "py" | "pyi" | "pyw" | "ipynb" => (Python, Tint::Blue),
        "go" => (Go, Tint::Cyan),
        "java" | "jar" => (Java, Tint::Red),
        "kt" | "kts" => (Kotlin, Tint::Magenta),
        "swift" => (Swift, Tint::Orange),
        "c" | "h" | "m" => (CLang, Tint::Blue),
        "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" | "mm" => (Cpp, Tint::Blue),
        "cs" => (CSharp, Tint::Green),
        "rb" | "erb" | "rake" | "gemspec" => (Ruby, Tint::Red),
        "php" => (Php, Tint::Magenta),
        "lua" => (Lua, Tint::Blue),
        "hs" | "ml" | "ex" | "exs" | "erl" | "clj" | "elm" => (Lambda, Tint::Magenta),
        "html" | "htm" | "xhtml" => (Html, Tint::Orange),
        "css" => (Css, Tint::Blue),
        "scss" | "sass" | "less" => (Css, Tint::Magenta),
        "json" | "jsonc" | "json5" | "webmanifest" => (Braces, Tint::Yellow),
        "graphql" | "gql" => (Graphql, Tint::Magenta),
        "md" | "mdx" | "markdown" => (Markdown, Tint::Cyan),
        "yml" | "yaml" => (Settings, Tint::Magenta),
        "toml" | "ini" | "cfg" | "conf" | "properties" | "plist" | "tf" | "tfvars" | "hcl" => {
            (Settings, Tint::Muted)
        }
        "sh" | "bash" | "zsh" | "fish" | "command" | "ps1" | "bat" => (Terminal, Tint::Green),
        "sql" | "db" | "sqlite" | "sqlite3" | "prisma" => (Database, Tint::Yellow),
        "csv" | "tsv" | "xls" | "xlsx" | "parquet" => (Table, Tint::Green),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "ico" | "icns" | "bmp" | "heic"
        | "avif" | "tiff" => (Image, Tint::Magenta),
        "mp3" | "wav" | "ogg" | "flac" | "m4a" => (Music, Tint::Magenta),
        "mp4" | "mov" | "webm" | "mkv" | "avi" => (Video, Tint::Magenta),
        "ttf" | "otf" | "woff" | "woff2" => (Font, Tint::Red),
        "zip" | "gz" | "tgz" | "tar" | "bz2" | "xz" | "7z" | "rar" | "dmg" => {
            (Archive, Tint::Yellow)
        }
        "pem" | "key" | "crt" | "cer" | "p12" | "env" => (Key, Tint::Yellow),
        "lock" => (Lock, Tint::Faint),
        "xml" | "xsl" | "xsd" => (Code, Tint::Orange),
        "diff" | "patch" => (Branch, Tint::Orange),
        "txt" | "text" | "rtf" | "doc" | "docx" | "odt" => (FileText, Tint::Muted),
        "pdf" => (FileText, Tint::Red),
        "log" => (FileText, Tint::Faint),
        "dart" | "scala" | "zig" | "nix" | "r" | "jl" | "pl" | "vim" | "proto" | "wasm"
        | "cmake" | "gradle" | "asm" | "s" => (Code, Tint::Cyan),
        _ => (File, Tint::Muted),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_win_over_extensions() {
        assert_eq!(file("package.json").0, Icon::Package);
        assert_eq!(file("datos.json").0, Icon::Braces);
        assert_eq!(file("Cargo.lock").0, Icon::Lock);
        assert_eq!(file("CLAUDE.md").0, Icon::Agent);
        assert_eq!(file("README.es.md").0, Icon::Book);
        assert_eq!(file("notas.md").0, Icon::Markdown);
        assert_eq!(file("Dockerfile.dev").0, Icon::Docker);
        assert_eq!(file("firebase.json").0, Icon::Flame);
        assert_eq!(file(".env.local").0, Icon::Key);
        assert_eq!(file("app.test.ts").0, Icon::Flask);
        assert_eq!(file("MAIN.RS").0, Icon::Rust);
        assert_eq!(file("sin_extension").0, Icon::File);
        assert_eq!(file("").0, Icon::File);
    }

    #[test]
    fn folders() {
        assert_eq!(folder("src", false), (Icon::Folder, Tint::Blue));
        assert_eq!(
            folder("node_modules", true),
            (Icon::FolderOpen, Tint::Faint)
        );
        assert_eq!(folder("lo que sea", false).1, Tint::Muted);
    }
}
