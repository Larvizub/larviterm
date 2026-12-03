//! Precios por millón de tokens, en USD.
//!
//! Tabla de Anthropic tomada de la página oficial de precios (consultada el
//! 2026-11-30) y contrastada con el costo que Claude Code registra por sesión.
//! Un modelo sin precio conocido no recibe un costo inventado: queda sin costo,
//! y la interfaz lo señala. Se pueden añadir o corregir en Configuración →
//! Agentes, que los guarda en `config.toml`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write_5m: f64,
    pub cache_write_1h: f64,
}

impl Price {
    /// Entrada, salida y lectura de caché; las escrituras son 1.25× y 2× la entrada.
    const fn anthropic(input: f64, output: f64, cache_read: f64) -> Self {
        Price {
            input,
            output,
            cache_read,
            cache_write_5m: input * 1.25,
            cache_write_1h: input * 2.0,
        }
    }
}

const ANTHROPIC: &[(&str, Price)] = &[
    ("claude-fable-5-2", Price::anthropic(8.0, 40.0, 0.20)),
    ("claude-mythos-5-2", Price::anthropic(8.0, 40.0, 0.20)),
    ("claude-fable-5-1", Price::anthropic(10.0, 50.0, 0.25)),
    ("claude-mythos-5-1", Price::anthropic(10.0, 50.0, 0.25)),
    ("claude-fable-5", Price::anthropic(10.0, 50.0, 1.0)),
    ("claude-mythos-5", Price::anthropic(10.0, 50.0, 1.0)),
    ("claude-opus-5-5", Price::anthropic(4.0, 20.0, 0.20)),
    ("claude-opus-5", Price::anthropic(5.0, 25.0, 0.5)),
    ("claude-opus-4-8", Price::anthropic(5.0, 25.0, 0.5)),
    ("claude-opus-4-7", Price::anthropic(5.0, 25.0, 0.5)),
    ("claude-opus-4-6", Price::anthropic(5.0, 25.0, 0.5)),
    ("claude-opus-4-5", Price::anthropic(5.0, 25.0, 0.5)),
    ("claude-opus-4-1", Price::anthropic(15.0, 75.0, 1.5)),
    ("claude-opus-4", Price::anthropic(15.0, 75.0, 1.5)),
    ("claude-sonnet-5-5", Price::anthropic(2.0, 10.0, 0.10)),
    ("claude-sonnet-5", Price::anthropic(2.0, 10.0, 0.20)),
    ("claude-sonnet-4-6", Price::anthropic(3.0, 15.0, 0.30)),
    ("claude-sonnet-4-5", Price::anthropic(3.0, 15.0, 0.30)),
    ("claude-sonnet-4", Price::anthropic(3.0, 15.0, 0.30)),
    ("claude-haiku-5-5", Price::anthropic(0.10, 0.50, 0.01)),
    ("claude-haiku-4-5", Price::anthropic(1.0, 5.0, 0.10)),
];

/// Haiku 5.5 cobra 5× cuando el prompt supera los 100 000 tokens.
const HAIKU_5_5_LONG_PROMPT: u64 = 100_000;
const WEB_SEARCH_USD: f64 = 0.01;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write_5m: u64,
    pub cache_write_1h: u64,
}

impl Tokens {
    pub fn prompt(&self) -> u64 {
        self.input + self.cache_read + self.cache_write_5m + self.cache_write_1h
    }

    #[cfg(test)]
    pub fn total(&self) -> u64 {
        self.prompt() + self.output
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Modifiers {
    pub fast: bool,
    pub us_only: bool,
    pub web_searches: u64,
}

#[derive(Clone, Debug, Default)]
pub struct PriceTable {
    custom: BTreeMap<String, Price>,
}

impl PriceTable {
    pub fn new(custom: BTreeMap<String, Price>) -> Self {
        Self { custom }
    }

    /// Identifica la versión de la tabla: si cambia, se recalculan los costos.
    pub fn fingerprint(&self) -> String {
        let custom = serde_json::to_string(&self.custom).unwrap_or_default();
        let builtin: Vec<String> = ANTHROPIC
            .iter()
            .map(|(m, p)| format!("{m}:{}/{}/{}", p.input, p.output, p.cache_read))
            .collect();
        format!("v1|{}|{custom}", builtin.join(","))
    }

    fn lookup(&self, model: &str) -> Option<Price> {
        self.custom
            .get(model)
            .or_else(|| self.custom.get(normalize_model(model)))
            .copied()
            .or_else(|| builtin(model))
    }

    pub fn cost(&self, model: &str, t: &Tokens, m: &Modifiers) -> Option<f64> {
        let p = self.lookup(model)?;
        let custom =
            self.custom.contains_key(model) || self.custom.contains_key(normalize_model(model));
        let mut factor = 1.0;
        if !custom {
            if m.fast {
                factor *= 2.0;
            }
            if m.us_only {
                factor *= 1.1;
            }
            if normalize_model(model) == "claude-haiku-5-5" && t.prompt() > HAIKU_5_5_LONG_PROMPT {
                factor *= 5.0;
            }
        }
        let tokens = t.input as f64 * p.input
            + t.output as f64 * p.output
            + t.cache_read as f64 * p.cache_read
            + t.cache_write_5m as f64 * p.cache_write_5m
            + t.cache_write_1h as f64 * p.cache_write_1h;
        Some(tokens * factor / 1e6 + m.web_searches as f64 * WEB_SEARCH_USD)
    }
}

/// Precio que Larviterm ya conoce para un modelo, sin los del usuario.
pub fn builtin(model: &str) -> Option<Price> {
    let model = normalize_model(model);
    ANTHROPIC
        .iter()
        .find(|(id, _)| *id == model)
        .map(|(_, p)| *p)
}

/// Quita la variante de contexto (`[1m]`), el prefijo de proveedor y la fecha.
pub fn normalize_model(model: &str) -> &str {
    let model = model.split('[').next().unwrap_or(model);
    let model = model.rsplit('/').next().unwrap_or(model);
    let model = model.strip_prefix("anthropic.").unwrap_or(model);
    if let Some((head, tail)) = model.rsplit_once('-')
        && tail.len() == 8
        && tail.bytes().all(|b| b.is_ascii_digit())
    {
        return head;
    }
    model
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Option<f64>, b: f64) {
        assert!((a.unwrap() - b).abs() < 1e-9, "{a:?} != {b}");
    }

    #[test]
    fn normalizes_ids() {
        assert_eq!(normalize_model("claude-opus-5-5[1m]"), "claude-opus-5-5");
        assert_eq!(
            normalize_model("claude-haiku-4-5-20251001"),
            "claude-haiku-4-5"
        );
        assert_eq!(normalize_model("anthropic/claude-opus-5"), "claude-opus-5");
        assert_eq!(
            normalize_model("anthropic.claude-opus-5-5"),
            "claude-opus-5-5"
        );
    }

    #[test]
    fn opus_cost_matches_published_example() {
        // Ejemplo de la página de precios: 10k entrada + 40k caché + 15k salida.
        let t = Tokens {
            input: 10_000,
            output: 15_000,
            cache_read: 40_000,
            ..Default::default()
        };
        let table = PriceTable::default();
        close(
            table.cost("claude-opus-5-5", &t, &Modifiers::default()),
            0.04 + 0.008 + 0.30,
        );
    }

    #[test]
    fn modifiers_apply() {
        let t = Tokens {
            input: 1_000_000,
            cache_write_1h: 1_000_000,
            ..Default::default()
        };
        let table = PriceTable::default();
        let fast = Modifiers {
            fast: true,
            ..Default::default()
        };
        close(table.cost("claude-opus-5-5", &t, &fast), 2.0 * (4.0 + 8.0));
        let searches = Modifiers {
            web_searches: 3,
            ..Default::default()
        };
        close(
            table.cost("claude-opus-5-5", &Tokens::default(), &searches),
            0.03,
        );
    }

    #[test]
    fn haiku_tier_depends_on_prompt_length() {
        let table = PriceTable::default();
        let m = Modifiers::default();
        let short = Tokens {
            input: 100_000,
            ..Default::default()
        };
        let long = Tokens {
            input: 60_000,
            cache_read: 40_001,
            ..Default::default()
        };
        close(table.cost("claude-haiku-5-5", &short, &m), 0.01);
        close(
            table.cost("claude-haiku-5-5", &long, &m),
            5.0 * (0.06 * 0.1 + 0.040001 * 0.01),
        );
    }

    #[test]
    fn unknown_models_have_no_cost_until_configured() {
        let t = Tokens {
            output: 1_000_000,
            ..Default::default()
        };
        let m = Modifiers::default();
        assert_eq!(PriceTable::default().cost("modelo-x", &t, &m), None);
        let price = Price {
            input: 1.0,
            output: 7.0,
            cache_read: 0.1,
            cache_write_5m: 0.0,
            cache_write_1h: 0.0,
        };
        let table = PriceTable::new(BTreeMap::from([("modelo-x".into(), price)]));
        close(table.cost("modelo-x", &t, &m), 7.0);
        assert_ne!(table.fingerprint(), PriceTable::default().fingerprint());
    }
}
