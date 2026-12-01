//! Lo que el editor necesita saber de cada lenguaje.

use std::path::Path;

use super::buffer::Indent;

#[derive(Debug)]
pub struct Language {
    /// Nombre visible y, salvo en `syntax`, el de su gramática.
    pub name: &'static str,
    /// Extensiones en minúsculas, o nombres completos con `=` delante.
    files: &'static [&'static str],
    /// Apertura y cierre de comentario (cierre vacío si es hasta fin de línea).
    pub comment: Option<(&'static str, &'static str)>,
    pub indent: Indent,
    /// Finales de línea que abren un bloque, además de llaves y paréntesis.
    pub opens: &'static [char],
    /// Cerrar paréntesis y comillas al escribir.
    pub pairs: bool,
    /// Nombre de la gramática, si no coincide con `name`.
    syntax: Option<&'static str>,
}

impl Language {
    pub fn syntax(&self) -> &'static str {
        self.syntax.unwrap_or(self.name)
    }
}

const S2: Indent = Indent::Spaces(2);
const S4: Indent = Indent::Spaces(4);
const SLASH: Option<(&str, &str)> = Some(("//", ""));
const HASH: Option<(&str, &str)> = Some(("#", ""));
const DASH: Option<(&str, &str)> = Some(("--", ""));
const XML: Option<(&str, &str)> = Some(("<!--", "-->"));

macro_rules! languages {
    ($($name:literal $files:expr, $comment:expr, $indent:expr $(, opens $opens:expr)? $(, pairs $pairs:expr)? $(, syntax $syntax:literal)?;)*) => {
        static LANGUAGES: &[Language] = &[$(Language {
            name: $name,
            files: $files,
            comment: $comment,
            indent: $indent,
            opens: { let _o: &[char] = &[]; $(let _o: &[char] = $opens;)? _o },
            pairs: { let _p = true; $(let _p = $pairs;)? _p },
            syntax: { let _s: Option<&'static str> = None; $(let _s = Some($syntax);)? _s },
        }),*];
    };
}

languages! {
    "Plain Text" &["txt", "log", "text", "=license", "=licence", "=authors", "=copying"], None, S4, pairs false;
    "Rust" &["rs"], SLASH, S4;
    "Python" &["py", "pyi", "pyw"], HASH, S4, opens &[':'];
    "JavaScript" &["js", "mjs", "cjs", "jsx"], SLASH, S2, syntax "JavaScript (Babel)";
    "TypeScript" &["ts", "mts", "cts"], SLASH, S2;
    "TypeScript React" &["tsx"], SLASH, S2, syntax "TypeScriptReact";
    "JSON" &["json", "jsonc", "webmanifest", "=.prettierrc", "=.eslintrc", "=.babelrc"], SLASH, S2;
    "HTML" &["html", "htm", "xhtml"], XML, S2;
    "CSS" &["css"], Some(("/*", "*/")), S2;
    "SCSS" &["scss"], SLASH, S2;
    "Sass" &["sass"], SLASH, S2;
    "Less" &["less"], SLASH, S2;
    "Vue" &["vue"], XML, S2, syntax "Vue Component";
    "Svelte" &["svelte"], XML, S2;
    "Markdown" &["md", "markdown", "mdx"], XML, S2, pairs false;
    "YAML" &["yml", "yaml"], HASH, S2, opens &[':'];
    "TOML" &["toml", "=cargo.lock", "=poetry.lock"], HASH, S2;
    "XML" &["xml", "svg", "plist", "xsl", "xsd"], XML, S2;
    "Go" &["go"], SLASH, Indent::Tabs;
    "Java" &["java"], SLASH, S4;
    "Kotlin" &["kt", "kts"], SLASH, S4;
    "Swift" &["swift"], SLASH, S4;
    "C" &["c", "h"], SLASH, S4;
    "C++" &["cpp", "cc", "cxx", "hpp", "hh", "hxx"], SLASH, S4;
    "C#" &["cs"], SLASH, S4;
    "Objective-C" &["m", "mm"], SLASH, S4;
    "Ruby" &["rb", "rake", "gemspec", "=gemfile", "=rakefile", "=podfile"], HASH, S2;
    "PHP" &["php"], SLASH, S4;
    "Dart" &["dart"], SLASH, S2;
    "Lua" &["lua"], DASH, S2;
    "Shell" &["sh", "bash", "zsh", "fish", "=.zshrc", "=.zshenv", "=.zprofile", "=.bashrc", "=.bash_profile", "=.profile"], HASH, S2, syntax "Bourne Again Shell (bash)";
    "SQL" &["sql"], DASH, S2;
    "GraphQL" &["graphql", "gql"], HASH, S2;
    "Elixir" &["ex", "exs"], HASH, S2;
    "Scala" &["scala", "sbt"], SLASH, S2;
    "Haskell" &["hs"], DASH, S2;
    "R" &["r"], HASH, S2;
    "Zig" &["zig"], SLASH, S4;
    "Nix" &["nix"], HASH, S2;
    "Terraform" &["tf", "tfvars", "hcl"], HASH, S2;
    "Protocol Buffer" &["proto"], SLASH, S2;
    "Dockerfile" &["dockerfile", "=dockerfile", "=containerfile"], HASH, S4;
    "Makefile" &["mk", "=makefile", "=gnumakefile"], HASH, Indent::Tabs;
    "CMake" &["cmake", "=cmakelists.txt"], HASH, S2;
    "INI" &["ini", "cfg", "conf", "=.editorconfig", "=.npmrc"], HASH, S4;
    "DotENV" &["env", "=.env"], HASH, S4;
    "Git Ignore" &["=.gitignore", "=.dockerignore", "=.npmignore", "=.ignore"], HASH, S4, pairs false, syntax "Git Ignore";
    "Diff" &["diff", "patch"], None, S4, pairs false;
    "CSV" &["csv", "tsv"], None, S4, pairs false, syntax "Plain Text";
}

pub fn plain() -> &'static Language {
    &LANGUAGES[0]
}

#[cfg(test)]
pub fn by_name(name: &str) -> &'static Language {
    LANGUAGES.iter().find(|l| l.name == name).unwrap()
}

/// Lenguaje de un archivo por su nombre o, si no, por su primera línea.
pub fn detect(path: &Path, first_line: &str) -> &'static Language {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let exact = |l: &&Language| l.files.iter().any(|f| f.strip_prefix('=') == Some(&name));
    if let Some(l) = LANGUAGES.iter().find(exact) {
        return l;
    }
    // `.env.local`, `Dockerfile.dev`
    for (prefix, as_name) in [(".env.", "=.env"), ("dockerfile.", "=dockerfile")] {
        if name.starts_with(prefix)
            && let Some(l) = LANGUAGES.iter().find(|l| l.files.contains(&as_name))
        {
            return l;
        }
    }
    let ext = Path::new(&name)
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_default();
    if let Some(l) = LANGUAGES.iter().find(|l| l.files.contains(&ext.as_str())) {
        return l;
    }
    if let Some(program) = first_line.strip_prefix("#!") {
        let find = |n: &str| LANGUAGES.iter().find(|l| l.name == n);
        let found = match program {
            p if p.contains("python") => find("Python"),
            p if p.contains("node") || p.contains("bun") || p.contains("deno") => {
                find("JavaScript")
            }
            p if p.contains("ruby") => find("Ruby"),
            p if p.contains("php") => find("PHP"),
            p if p.contains("lua") => find("Lua"),
            p if p.contains("sh") => find("Shell"),
            _ => None,
        };
        if let Some(l) = found {
            return l;
        }
    }
    plain()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detection() {
        let d = |p: &str, first: &str| detect(Path::new(p), first).name;
        assert_eq!(d("/a/main.RS", ""), "Rust");
        assert_eq!(d("Dockerfile", ""), "Dockerfile");
        assert_eq!(d("Dockerfile.dev", ""), "Dockerfile");
        assert_eq!(d(".env.local", ""), "DotENV");
        assert_eq!(d(".gitignore", ""), "Git Ignore");
        assert_eq!(d("CMakeLists.txt", ""), "CMake");
        assert_eq!(d("script", "#!/usr/bin/env python3"), "Python");
        assert_eq!(d("script", "#!/bin/sh"), "Shell");
        assert_eq!(d("LICENSE", ""), "Plain Text");
        assert_eq!(d("raro.xyz", ""), "Plain Text");
        assert_eq!(d("App.tsx", ""), "TypeScript React");
    }

    #[test]
    fn every_grammar_exists() {
        let set = crate::editor::highlight::syntaxes();
        for l in LANGUAGES {
            assert!(
                set.find_syntax_by_name(l.syntax()).is_some(),
                "{} → {}",
                l.name,
                l.syntax()
            );
        }
    }
}
