//! Configuración del usuario en `~/.config/larviterm/config.toml`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use alacritty_terminal::vte::ansi::CursorShape;
use gpui::{App, Global};
use serde::Deserialize;

use crate::usage::pricing::{Price, PriceTable};

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub theme: String,
    pub font: FontConfig,
    pub window: WindowConfig,
    pub terminal: TerminalConfig,
    pub agents: AgentsConfig,
    pub git: GitConfig,
    pub updates: UpdatesConfig,
    /// Precios por millón de tokens, por modelo.
    pub pricing: BTreeMap<String, Price>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct FontConfig {
    /// Vacío = la primera disponible de una lista razonable.
    pub family: String,
    pub size: f32,
    pub line_height: f32,
    pub ligatures: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct WindowConfig {
    pub opacity: f32,
    pub blur: bool,
    pub restore_session: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct TerminalConfig {
    pub shell: String,
    pub scrollback: usize,
    pub cursor: CursorKind,
    pub cursor_blink: bool,
    pub option_as_meta: bool,
    pub copy_on_select: bool,
    pub shell_integration: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct AgentsConfig {
    /// Leer los registros locales de los agentes para las estadísticas.
    pub track_usage: bool,
    /// Mantener un índice local de las sesiones para buscarlas y reanudarlas.
    pub index_sessions: bool,
    /// Conocer el uso del plan (sesión y semana) a través de Claude Code.
    pub plan_limits: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct GitConfig {
    /// Consultar el remoto cada pocos minutos con el panel de cambios abierto.
    pub auto_fetch: bool,
    /// Ofrecer la redacción del mensaje de commit con Claude Code.
    pub ai_messages: bool,
    /// Pedir confirmación antes de subir a la rama principal.
    pub confirm_main_push: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct UpdatesConfig {
    /// Buscar versiones nuevas al abrir la app y una vez al día.
    pub check: bool,
    /// Incluir las versiones de prueba. Sin valor: sí si la instalada es una.
    pub betas: Option<bool>,
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        Self {
            check: true,
            betas: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CursorKind {
    Block,
    Bar,
    Underline,
}

impl From<CursorKind> for CursorShape {
    fn from(kind: CursorKind) -> Self {
        match kind {
            CursorKind::Block => CursorShape::Block,
            CursorKind::Bar => CursorShape::Beam,
            CursorKind::Underline => CursorShape::Underline,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: "larva".into(),
            font: FontConfig::default(),
            window: WindowConfig::default(),
            terminal: TerminalConfig::default(),
            agents: AgentsConfig::default(),
            git: GitConfig::default(),
            updates: UpdatesConfig::default(),
            pricing: BTreeMap::new(),
        }
    }
}

impl Default for FontConfig {
    fn default() -> Self {
        Self {
            family: String::new(),
            size: 13.0,
            line_height: 1.4,
            ligatures: false,
        }
    }
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            opacity: 0.95,
            blur: true,
            restore_session: true,
        }
    }
}

impl Default for TerminalConfig {
    fn default() -> Self {
        Self {
            shell: String::new(),
            scrollback: 10_000,
            cursor: CursorKind::Bar,
            cursor_blink: true,
            option_as_meta: false,
            copy_on_select: false,
            shell_integration: true,
        }
    }
}

impl Default for GitConfig {
    fn default() -> Self {
        Self {
            auto_fetch: false,
            ai_messages: true,
            confirm_main_push: false,
        }
    }
}

impl Default for AgentsConfig {
    fn default() -> Self {
        Self {
            track_usage: true,
            index_sessions: true,
            plan_limits: true,
        }
    }
}

pub const TEMPLATE: &str = r#"# Configuración de Larviterm. Los cambios se aplican con «Recargar configuración»
# (paleta de comandos, o ⌘⇧, en macOS).

# Temas: "larva", "medianoche", "papel", "claude", "codex", "opencode", "kimi"
theme = "larva"

[font]
family = ""          # vacío = elegir automáticamente una Nerd Font instalada
size = 13.0
line_height = 1.4
ligatures = false

[window]
opacity = 0.95       # 1.0 = opaco
blur = true
restore_session = true

[terminal]
shell = ""           # vacío = tu shell por defecto
scrollback = 10000
cursor = "bar"       # "block", "bar", "underline"
cursor_blink = true
option_as_meta = false   # true rompe @, #, € y similares en teclados en español
copy_on_select = false
shell_integration = true

[agents]
track_usage = true      # leer los registros locales para las estadísticas
plan_limits = true      # uso de tu plan; añade una línea de estado a los claude de Larviterm
index_sessions = true   # índice local del historial de sesiones; false lo borra

[git]
auto_fetch = false        # consultar el remoto cada 5 minutos
ai_messages = true        # botón para redactar el mensaje con tu agente
confirm_main_push = false # preguntar antes de subir a main o master

[updates]
check = true      # buscar versiones nuevas al abrir y una vez al día (solo consulta GitHub)
# betas = true    # incluir versiones de prueba; sin valor, sí si la instalada es una beta

# Precios por millón de tokens (USD) para modelos que la app no conozca:
# [pricing."mi-modelo"]
# input = 1.0
# output = 5.0
# cache_read = 0.1
# cache_write_5m = 1.25
# cache_write_1h = 2.0
"#;

impl Config {
    pub fn path() -> PathBuf {
        std::env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join(".config"))
            .join("larviterm/config.toml")
    }

    /// Lee la configuración. Un archivo con errores no impide arrancar: se usan
    /// los valores por defecto y se devuelve el mensaje para mostrarlo.
    pub fn load() -> (Self, Option<String>) {
        match std::fs::read_to_string(Self::path()) {
            Ok(text) => match Self::parse(&text) {
                Ok(config) => (config, None),
                Err(e) => (Self::default(), Some(e)),
            },
            Err(_) => (Self::default(), None),
        }
    }

    pub fn parse(text: &str) -> Result<Self, String> {
        let mut config: Config =
            toml::from_str(text).map_err(|e| format!("config.toml: {}", e.message()))?;
        config.font.size = config.font.size.clamp(7.0, 48.0);
        config.font.line_height = config.font.line_height.clamp(1.0, 2.5);
        config.window.opacity = config.window.opacity.clamp(0.3, 1.0);
        config.terminal.scrollback = config.terminal.scrollback.min(200_000);
        Ok(config)
    }

    /// Cambia un valor (`sección.clave` o `clave`) conservando el resto del
    /// archivo, comentarios incluidos.
    pub fn store(key: &str, value: impl Into<toml_edit::Value>) -> Result<(), String> {
        let path = Self::ensure_file().map_err(|e| e.to_string())?;
        let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let text = Self::with_value(&text, key, value.into())?;
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
    }

    fn with_value(text: &str, key: &str, value: toml_edit::Value) -> Result<String, String> {
        let mut doc: toml_edit::DocumentMut = text
            .parse()
            .map_err(|_| "config.toml tiene un error; corrígelo antes de guardar.".to_string())?;
        let (section, name) = match key.split_once('.') {
            Some((s, n)) => (Some(s), n),
            None => (None, key),
        };
        let table = match section {
            Some(s) => doc
                .entry(s)
                .or_insert_with(toml_edit::table)
                .as_table_mut()
                .ok_or_else(|| format!("config.toml: «{s}» debería ser una sección."))?,
            None => doc.as_table_mut(),
        };
        match table.get_mut(name).and_then(|i| i.as_value_mut()) {
            Some(old) => {
                // Conserva el comentario que sigue al valor.
                let decor = old.decor().clone();
                *old = value;
                *old.decor_mut() = decor;
            }
            None => {
                table.insert(name, toml_edit::value(value));
            }
        }
        let text = doc.to_string();
        Self::parse(&text)?;
        Ok(text)
    }

    /// Crea el archivo con comentarios si aún no existe.
    pub fn ensure_file() -> std::io::Result<PathBuf> {
        let path = Self::path();
        if !path.exists() {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(&path, TEMPLATE)?;
        }
        Ok(path)
    }

    pub fn prices(&self) -> PriceTable {
        PriceTable::new(self.pricing.clone())
    }
}

/// Configuración activa más los valores resueltos en tiempo de ejecución.
pub struct Settings {
    pub config: Config,
    pub font_family: String,
    pub font_size: f32,
    pub shell_dir: Option<PathBuf>,
    /// Ajustes con la línea de estado para los `claude` de los paneles.
    pub claude_settings: Option<PathBuf>,
}

impl Global for Settings {}

impl Settings {
    pub fn get(cx: &App) -> &Settings {
        cx.global::<Settings>()
    }

    pub fn resolve_font(configured: &str, installed: &[String]) -> String {
        let has = |name: &str| installed.iter().any(|f| f == name);
        if !configured.is_empty() && has(configured) {
            return configured.to_string();
        }
        const PREFERRED: [&str; 12] = [
            "JetBrainsMono Nerd Font Mono",
            "JetBrainsMono Nerd Font",
            "FiraCode Nerd Font Mono",
            "MesloLGS Nerd Font Mono",
            "MesloLGS NF",
            "MesloLGLDZ Nerd Font Mono",
            "Hack Nerd Font Mono",
            "CaskaydiaMono Nerd Font Mono",
            "JetBrains Mono",
            "SF Mono",
            // Las de Windows 11 y Windows Terminal.
            "Cascadia Mono",
            "Cascadia Code",
        ];
        PREFERRED
            .into_iter()
            .find(|f| has(f))
            .map(str::to_string)
            // Cualquier otra Nerd Font monoespaciada que haya instalada.
            .or_else(|| {
                installed
                    .iter()
                    .find(|f| f.ends_with("Nerd Font Mono"))
                    .cloned()
            })
            .unwrap_or_else(|| if cfg!(windows) { "Consolas" } else { "Menlo" }.into())
    }
}

/// Carpeta de datos de la app (base de uso, sesión, integración de shell).
pub fn data_dir() -> PathBuf {
    std::env::var_os("LARVITERM_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| dirs::data_dir().unwrap_or_default().join("Larviterm"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_matches_defaults() {
        assert_eq!(Config::parse(TEMPLATE).unwrap(), Config::default());
        assert_eq!(Config::parse("").unwrap(), Config::default());
    }

    #[test]
    fn values_are_clamped_and_errors_reported() {
        let c = Config::parse("[font]\nsize = 900.0\n[window]\nopacity = 0.0").unwrap();
        assert_eq!((c.font.size, c.window.opacity), (48.0, 0.3));
        assert!(Config::parse("tema = 'x'").unwrap_err().contains("tema"));
        assert!(Config::parse("[terminal]\ncursor = 'raro'").is_err());
    }

    #[test]
    fn pricing_section() {
        let c = Config::parse(
            "[pricing.\"x\"]\ninput=1.0\noutput=2.0\ncache_read=0.1\ncache_write_5m=0.0\ncache_write_1h=0.0",
        )
        .unwrap();
        assert_eq!(c.pricing["x"].output, 2.0);
    }

    #[test]
    fn storing_keeps_comments_and_creates_sections() {
        let text = Config::with_value(TEMPLATE, "font.size", 15.5.into()).unwrap();
        assert_eq!(Config::parse(&text).unwrap().font.size, 15.5);
        assert!(text.contains("# Temas:"));
        let text = Config::with_value(&text, "theme", "papel".into()).unwrap();
        assert!(text.contains("theme = \"papel\""));
        let text = Config::with_value(&text, "window.opacity", 0.5.into()).unwrap();
        assert!(text.contains("opacity = 0.5       # 1.0 = opaco"), "{text}");
        let small = Config::with_value("# hola\n", "git.auto_fetch", true.into()).unwrap();
        assert!(small.contains("# hola") && Config::parse(&small).unwrap().git.auto_fetch);
        assert!(Config::with_value("x = [", "theme", "a".into()).is_err());
        assert!(Config::with_value("", "theme", 3.into()).is_err());
        assert!(Config::with_value("git = 1", "git.auto_fetch", true.into()).is_err());
    }

    #[test]
    fn font_resolution() {
        let installed = vec!["Menlo".to_string(), "MesloLGLDZ Nerd Font Mono".into()];
        assert_eq!(
            Settings::resolve_font("", &installed),
            "MesloLGLDZ Nerd Font Mono"
        );
        assert_eq!(Settings::resolve_font("Menlo", &installed), "Menlo");
        assert_eq!(
            Settings::resolve_font("No existe", &["Arial".into()]),
            if cfg!(windows) { "Consolas" } else { "Menlo" }
        );
    }
}
