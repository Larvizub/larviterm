//! Biblioteca de comandos: los de fábrica y los que añade la persona.
//!
//! Los propios viven en `commands.toml`, junto a `config.toml`, y se pueden
//! editar a mano: guardar desde la app conserva los comentarios.

pub mod builtin;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, value};

/// Categoría de los comandos propios a los que no se les da otra.
pub const OWN: &str = "Mis comandos";

const HEADER: &str = "# Comandos de Larviterm. Se usan con el clic derecho en la terminal.\n\
# {{nombre}} se pregunta al usarlo; {{puerto=3000}} propone un valor.\n\n";

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Saved {
    pub name: String,
    pub command: String,
    pub category: String,
    /// Se ejecuta al elegirlo, en lugar de quedar escrito.
    pub run: bool,
}

impl Saved {
    pub fn category(&self) -> &str {
        match self.category.trim() {
            "" => OWN,
            c => c,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    /// Posición en la lista propia; `None` si es de fábrica.
    pub own: Option<usize>,
    pub name: String,
    pub command: String,
    pub category: String,
    pub run: bool,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct File {
    hidden: BTreeSet<String>,
    command: Vec<Saved>,
}

#[derive(Debug, Default)]
pub struct Library {
    file: PathBuf,
    own: Vec<Saved>,
    /// Comandos de fábrica que no se quieren ver.
    hidden: BTreeSet<String>,
    /// El archivo tiene un error: no se toca hasta que se corrija.
    broken: Option<String>,
}

pub fn path() -> PathBuf {
    crate::config::Config::path().with_file_name("commands.toml")
}

impl Library {
    /// Un archivo con errores no se sobrescribe: se avisa y se usan los de fábrica.
    pub fn load(file: PathBuf) -> (Self, Option<String>) {
        let mut out = Self {
            file,
            ..Default::default()
        };
        let notice = out.reload();
        (out, notice)
    }

    pub fn reload(&mut self) -> Option<String> {
        self.broken = None;
        let text = std::fs::read_to_string(&self.file).unwrap_or_default();
        match toml::from_str::<File>(&text) {
            Ok(f) => {
                self.hidden = f.hidden;
                self.own = f.command;
                None
            }
            Err(e) => {
                let why = format!("commands.toml tiene un error: {}", e.message());
                (self.own, self.hidden) = Default::default();
                self.broken = Some(why.clone());
                Some(why)
            }
        }
    }

    pub fn file(&self) -> &Path {
        &self.file
    }

    pub fn own(&self) -> &[Saved] {
        &self.own
    }

    pub fn hidden(&self) -> usize {
        builtin::all()
            .filter(|(_, b)| self.hidden.contains(b.1))
            .count()
    }

    /// Todos los comandos visibles, por categorías: primero las propias.
    pub fn all(&self) -> Vec<Command> {
        let mut by: HashMap<String, Vec<Command>> = HashMap::new();
        for (i, s) in self.own.iter().enumerate() {
            by.entry(s.category().to_string())
                .or_default()
                .push(Command {
                    own: Some(i),
                    name: s.name.clone(),
                    command: s.command.clone(),
                    category: s.category().to_string(),
                    run: s.run,
                });
        }
        for (category, (name, command)) in builtin::all() {
            if !self.hidden.contains(*command) {
                by.entry(category.name.to_string())
                    .or_default()
                    .push(Command {
                        own: None,
                        name: name.to_string(),
                        command: command.to_string(),
                        category: category.name.to_string(),
                        run: false,
                    });
            }
        }
        self.categories()
            .into_iter()
            .filter_map(|c| by.remove(&c))
            .flatten()
            .collect()
    }

    /// Categorías con algún comando, en el orden en que se muestran.
    pub fn categories(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        if self.own.iter().any(|s| s.category() == OWN) {
            out.push(OWN.into());
        }
        let mut own: Vec<&str> = self
            .own
            .iter()
            .map(Saved::category)
            .filter(|c| *c != OWN && builtin::category(c).is_none())
            .collect();
        own.sort_by_key(|c| c.to_lowercase());
        out.extend(own.into_iter().map(String::from));
        out.dedup();
        out.extend(
            builtin::CATEGORIES
                .iter()
                .filter(|c| {
                    self.own.iter().any(|s| s.category() == c.name)
                        || c.commands
                            .iter()
                            .any(|(_, cmd)| !self.hidden.contains(*cmd))
                })
                .map(|c| c.name.to_string()),
        );
        out
    }

    // --- Cambios ------------------------------------------------------------------------

    fn check(saved: &Saved) -> Result<Saved, String> {
        let clean = Saved {
            name: saved.name.trim().to_string(),
            command: saved.command.trim().to_string(),
            category: saved.category.trim().to_string(),
            run: saved.run,
        };
        if clean.name.is_empty() {
            return Err("Ponle un nombre.".into());
        }
        if clean.command.is_empty() {
            return Err("Escribe el comando.".into());
        }
        // Un carácter de control podría ejecutar algo al escribirlo.
        if clean
            .command
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
        {
            return Err("El comando contiene caracteres no válidos.".into());
        }
        Ok(clean)
    }

    pub fn add(&mut self, saved: &Saved) -> Result<(), String> {
        let saved = Self::check(saved)?;
        self.edit(|doc| commands(doc).map(|list| list.push(to_table(&saved))))
    }

    pub fn update(&mut self, index: usize, saved: &Saved) -> Result<(), String> {
        let saved = Self::check(saved)?;
        self.edit(|doc| {
            let list = commands(doc)?;
            let table = list.get_mut(index).ok_or("Ese comando ya no existe.")?;
            fill_table(table, &saved);
            Ok(())
        })
    }

    pub fn remove(&mut self, index: usize) -> Result<(), String> {
        self.edit(|doc| {
            let list = commands(doc)?;
            if index >= list.len() {
                return Err("Ese comando ya no existe.".into());
            }
            list.remove(index);
            Ok(())
        })
    }

    /// Oculta un comando de fábrica.
    pub fn hide(&mut self, command: &str) -> Result<(), String> {
        let mut hidden = self.hidden.clone();
        hidden.insert(command.to_string());
        self.set_hidden(hidden)
    }

    pub fn show_all(&mut self) -> Result<(), String> {
        self.set_hidden(BTreeSet::new())
    }

    fn set_hidden(&mut self, hidden: BTreeSet<String>) -> Result<(), String> {
        self.edit(|doc| {
            if hidden.is_empty() {
                doc.remove("hidden");
            } else {
                let list: toml_edit::Array = hidden.iter().map(String::as_str).collect();
                doc["hidden"] = value(list);
            }
            Ok(())
        })
    }

    fn edit(
        &mut self,
        change: impl FnOnce(&mut DocumentMut) -> Result<(), String>,
    ) -> Result<(), String> {
        if let Some(why) = &self.broken {
            return Err(format!("{why}. Corrígelo antes de guardar."));
        }
        let text = std::fs::read_to_string(&self.file).unwrap_or_default();
        let mut doc: DocumentMut = text
            .parse()
            .map_err(|_| "commands.toml tiene un error; corrígelo antes de guardar.".to_string())?;
        change(&mut doc)?;
        let mut text = doc.to_string();
        if !self.file.exists() {
            text.insert_str(0, HEADER);
        }
        // Lo que se escribe se tiene que poder leer.
        let parsed: File = toml::from_str(&text).map_err(|e| e.message().to_string())?;
        let write = || -> std::io::Result<()> {
            if let Some(dir) = self.file.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let tmp = self.file.with_extension("toml.tmp");
            std::fs::write(&tmp, &text)?;
            std::fs::rename(tmp, &self.file)
        };
        write().map_err(|e| format!("No se pudo guardar: {e}"))?;
        (self.own, self.hidden) = (parsed.command, parsed.hidden);
        Ok(())
    }
}

fn commands(doc: &mut DocumentMut) -> Result<&mut ArrayOfTables, String> {
    let item = doc
        .entry("command")
        .or_insert_with(|| Item::ArrayOfTables(ArrayOfTables::new()));
    // Una lista vacía escrita a mano (`command = []`) también vale.
    if item.as_array().is_some_and(|a| a.is_empty()) {
        *item = Item::ArrayOfTables(ArrayOfTables::new());
    }
    item.as_array_of_tables_mut()
        .ok_or_else(|| "commands.toml: «command» debería ser una lista de [[command]].".into())
}

fn to_table(saved: &Saved) -> Table {
    let mut t = Table::new();
    fill_table(&mut t, saved);
    t
}

fn fill_table(t: &mut Table, s: &Saved) {
    t["name"] = value(&s.name);
    t["command"] = value(&s.command);
    match s.category.as_str() {
        "" | OWN => drop(t.remove("category")),
        c => t["category"] = value(c),
    }
    if s.run {
        t["run"] = value(true);
    } else {
        t.remove("run");
    }
}

// --- Huecos --------------------------------------------------------------------------

/// Dato que se pide al usar un comando.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub name: String,
    pub default: String,
}

/// Trozos de un comando: texto o hueco (por su nombre).
fn pieces(command: &str) -> Vec<Result<&str, Field>> {
    let mut out = Vec::new();
    let mut rest = command;
    let mut from = 0;
    while let Some(start) = rest[from..].find("{{").map(|i| i + from) {
        let Some(len) = rest[start + 2..].find("}}") else {
            break;
        };
        let inner = &rest[start + 2..start + 2 + len];
        let (name, default) = inner.split_once('=').unwrap_or((inner, ""));
        let name = name.trim();
        // «{{» también aparece en plantillas (Docker, Go…): solo cuenta si lo
        // de dentro parece un nombre.
        let valid = !name.is_empty()
            && name.len() <= 60
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || " _-".contains(c));
        if !valid {
            from = start + 2;
            continue;
        }
        if start > 0 {
            out.push(Ok(&rest[..start]));
        }
        out.push(Err(Field {
            name: name.to_string(),
            default: default.to_string(),
        }));
        rest = &rest[start + 2 + len + 2..];
        from = 0;
    }
    if !rest.is_empty() {
        out.push(Ok(rest));
    }
    out
}

/// Huecos de un comando, sin repetir.
pub fn fields(command: &str) -> Vec<Field> {
    let mut out: Vec<Field> = Vec::new();
    for f in pieces(command).into_iter().filter_map(Result::err) {
        match out.iter_mut().find(|x| x.name == f.name) {
            Some(known) if known.default.is_empty() => known.default = f.default,
            Some(_) => {}
            None => out.push(f),
        }
    }
    out
}

pub fn fill(command: &str, values: &HashMap<String, String>) -> String {
    pieces(command)
        .into_iter()
        .map(|p| match p {
            Ok(text) => text.to_string(),
            Err(f) => values.get(&f.name).cloned().unwrap_or(f.default),
        })
        .collect()
}

/// Nombre propuesto para un comando nuevo.
pub fn suggest_name(command: &str) -> String {
    let line = command.lines().next().unwrap_or_default().trim();
    let mut out: String = line.chars().take(40).collect();
    if line.chars().count() > 40 {
        out.push('…');
    }
    out
}

/// Programas instalados de los que piden las categorías de fábrica.
pub fn installed(user_path: &str) -> HashSet<&'static str> {
    let dirs: Vec<PathBuf> = std::env::split_paths(user_path).collect();
    builtin::CATEGORIES
        .iter()
        .filter_map(|c| c.needs)
        .filter(|p| dirs.iter().any(|d| d.join(p).is_file()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library() -> (tempfile::TempDir, Library) {
        let d = tempfile::tempdir().unwrap();
        let (l, notice) = Library::load(d.path().join("sub/commands.toml"));
        assert_eq!(notice, None);
        (d, l)
    }

    fn saved(name: &str, command: &str, category: &str) -> Saved {
        Saved {
            name: name.into(),
            command: command.into(),
            category: category.into(),
            run: false,
        }
    }

    fn vals(v: &[(&str, &str)]) -> HashMap<String, String> {
        v.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    #[test]
    fn placeholders() {
        let c = "ssh -L {{local=8080}}:localhost:{{remoto}} {{usuario}}@{{servidor}} # {{usuario}}";
        let names: Vec<_> = fields(c).into_iter().map(|f| (f.name, f.default)).collect();
        assert_eq!(
            names,
            [
                ("local", "8080"),
                ("remoto", ""),
                ("usuario", ""),
                ("servidor", "")
            ]
            .map(|(a, b)| (a.to_string(), b.to_string()))
        );
        assert_eq!(
            fill(
                c,
                &vals(&[("remoto", "80"), ("usuario", "ana"), ("servidor", "h")])
            ),
            "ssh -L 8080:localhost:80 ana@h # ana"
        );
        assert_eq!(
            fill("awk '{print ${{columna=1}}}' f", &vals(&[])),
            "awk '{print $1}' f"
        );
        // Plantillas de otros programas y llaves sueltas no son huecos.
        for c in [
            "docker ps --format '{{.Names}}'",
            "echo {{}} {{",
            "a }} b {{ c",
            "find . -exec ls {} +",
            "ñ {a,b}",
        ] {
            assert!(fields(c).is_empty(), "{c}");
            assert_eq!(fill(c, &vals(&[])), c);
        }
        assert_eq!(
            fields("docker ps --format '{{.Names}}' {{nombre}}").len(),
            1
        );
        // El valor no se vuelve a interpretar.
        assert_eq!(fill("x {{a}}", &vals(&[("a", "{{a}}")])), "x {{a}}");
    }

    #[test]
    fn add_update_remove_survive_a_reload() {
        let (_d, mut l) = library();
        l.add(&saved(" Desplegar ", "make deploy\n", "")).unwrap();
        l.add(&Saved {
            run: true,
            ..saved("Pruebas", "cargo test", "Rust")
        })
        .unwrap();
        l.update(
            0,
            &saved(
                "Desplegar ya",
                "make deploy ENV={{entorno=prod}}",
                "Trabajo",
            ),
        )
        .unwrap();
        let written = std::fs::read_to_string(l.file()).unwrap();
        assert!(written.starts_with("# Comandos") && written.matches("# Comandos").count() == 1);
        let (again, notice) = Library::load(l.file().to_path_buf());
        assert_eq!(notice, None);
        assert_eq!(again.own(), l.own());
        assert_eq!(again.own()[0].name, "Desplegar ya");
        assert_eq!(again.own()[0].category(), "Trabajo");
        assert!(again.own()[1].run);
        l.remove(0).unwrap();
        assert_eq!(l.own().len(), 1);
        assert!(l.remove(9).is_err() && l.update(9, &saved("a", "b", "")).is_err());
    }

    #[test]
    fn bad_commands_are_refused() {
        let (_d, mut l) = library();
        assert!(l.add(&saved("", "ls", "")).is_err());
        assert!(l.add(&saved("x", "  ", "")).is_err());
        assert!(l.add(&saved("x", "ls\x1b[201~rm", "")).is_err());
        assert!(l.add(&saved("x", "ls\rrm", "")).is_err());
        assert!(!l.file().exists());
        l.add(&saved("varias", "cd a\nls", "")).unwrap();
        assert_eq!(l.own()[0].command, "cd a\nls");
    }

    #[test]
    fn hand_edits_are_kept() {
        let (_d, mut l) = library();
        std::fs::create_dir_all(l.file().parent().unwrap()).unwrap();
        let text = "# mío\ncommand = []\n";
        std::fs::write(l.file(), text).unwrap();
        l.reload();
        l.add(&saved("a", "echo \"ñ\" 'x' \\n", "")).unwrap();
        l.hide("git status").unwrap();
        let written = std::fs::read_to_string(l.file()).unwrap();
        assert!(written.contains("# mío"), "{written}");
        assert_eq!(l.own()[0].command, "echo \"ñ\" 'x' \\n");
        assert_eq!(l.hidden(), 1);
        assert!(!l.all().iter().any(|c| c.command == "git status"));
        l.show_all().unwrap();
        assert!(l.all().iter().any(|c| c.command == "git status"));
        assert_eq!(l.own().len(), 1);
    }

    #[test]
    fn a_broken_file_is_never_overwritten() {
        let (_d, mut l) = library();
        std::fs::create_dir_all(l.file().parent().unwrap()).unwrap();
        for text in [
            "[[command]\nname=",
            "[[command]]\nnombre = 'x'\n",
            "command = 3",
        ] {
            std::fs::write(l.file(), text).unwrap();
            assert!(l.reload().unwrap().contains("commands.toml"));
            assert!(l.add(&saved("a", "b", "")).is_err());
            assert_eq!(std::fs::read_to_string(l.file()).unwrap(), text);
            assert!(!l.all().is_empty(), "los de fábrica siguen");
        }
        std::fs::write(l.file(), "").unwrap();
        assert_eq!(l.reload(), None);
        l.add(&saved("a", "b", "")).unwrap();
    }

    #[test]
    fn categories_are_ordered() {
        let (_d, mut l) = library();
        l.add(&saved("z", "z", "Zeta")).unwrap();
        l.add(&saved("g", "git x", "Git")).unwrap();
        l.add(&saved("m", "m", "")).unwrap();
        l.add(&saved("a", "a", "alfa")).unwrap();
        l.add(&saved("a2", "a2", "alfa")).unwrap();
        let c = l.categories();
        assert_eq!(&c[..4], [OWN, "alfa", "Zeta", "Git"]);
        let all = l.all();
        let git: Vec<_> = all.iter().filter(|c| c.category == "Git").collect();
        assert_eq!(git[0].command, "git x", "lo propio va primero");
        assert!(git[0].own.is_some() && git[1].own.is_none());
        // Sin repetir y sin perder ninguno.
        assert_eq!(all.len(), 5 + builtin::all().count());
    }

    #[test]
    fn names() {
        assert_eq!(suggest_name("  git push\nls"), "git push");
        assert!(suggest_name(&"a".repeat(90)).ends_with('…'));
    }
}
