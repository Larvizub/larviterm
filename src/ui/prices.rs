//! Precios por modelo, en la configuración de los agentes. Se guardan en la
//! sección `[pricing]` de config.toml.

use gpui::{
    Context, Div, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent,
    SharedString, Subscription, Window, div, prelude::*, px,
};

use super::commands::step_focus;
use super::components::{Ellipsis, format_tokens, icon_button};
use super::controls::{Kind, button, field};
use super::input::{InputEvent, TextInput};
use super::label::label;
use crate::assets::Icon;
use crate::config::{self, Config, Settings};
use crate::theme::{ActiveTheme, Theme, hex};
use crate::usage::pricing::{self, Price};
use crate::usage::report;
use crate::usage::store::Store;

/// Sugerencias de modelos sin precio que se muestran como mucho.
const SUGGESTIONS: usize = 6;

pub enum PricesEvent {
    /// Se guardó config.toml.
    Changed,
    Notice(SharedString),
}

pub struct PricesPage {
    /// Modelos de los registros sin costo conocido, con sus tokens.
    unpriced: Vec<(String, u64)>,
    /// Modelo que se edita (`None` = uno nuevo) y su formulario.
    editing: Option<(Option<String>, Entity<PriceForm>, Subscription)>,
}

impl EventEmitter<PricesEvent> for PricesPage {}

impl PricesPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Settings>(|_, cx| cx.notify()).detach();
        if Settings::get(cx).config.agents.track_usage {
            let db = config::data_dir().join("usage.db");
            cx.spawn(async move |this, cx| {
                let found = cx
                    .background_executor()
                    .spawn(async move {
                        if !db.exists() {
                            return Vec::new();
                        }
                        Store::open(&db)
                            .and_then(|s| report::unpriced_models(&s))
                            .unwrap_or_default()
                    })
                    .await;
                let _ = this.update(cx, |p, cx| {
                    p.unpriced = found;
                    cx.notify();
                });
            })
            .detach();
        }
        Self {
            unpriced: Vec::new(),
            editing: None,
        }
    }

    /// `existing`: un precio propio que se cambia. Si no, uno nuevo, con el
    /// nombre de `model` ya escrito si viene de una sugerencia.
    fn edit(
        &mut self,
        existing: Option<String>,
        model: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let price = existing
            .as_ref()
            .and_then(|m| Settings::get(cx).config.pricing.get(m).copied());
        let fixed = existing.is_some();
        let form = cx.new(|cx| PriceForm::new(model, fixed, price, window, cx));
        let subscription = cx.subscribe_in(&form, window, |p, form, event, _, cx| match event {
            FormEvent::Cancel => {
                p.editing = None;
                cx.notify();
            }
            FormEvent::Save(model, price) => match Config::store_price(model, Some(*price)) {
                Ok(()) => {
                    p.editing = None;
                    cx.emit(PricesEvent::Changed);
                    cx.emit(PricesEvent::Notice(
                        format!("Precio de «{model}» guardado").into(),
                    ));
                    cx.notify();
                }
                Err(e) => form.update(cx, |f, cx| f.fail(e, cx)),
            },
        });
        self.editing = Some((existing, form, subscription));
        cx.notify();
    }

    fn remove(&mut self, model: String, cx: &mut Context<Self>) {
        let text: SharedString = match Config::store_price(&model, None) {
            Ok(()) => {
                cx.emit(PricesEvent::Changed);
                format!("Precio de «{model}» quitado").into()
            }
            Err(e) => e.into(),
        };
        cx.emit(PricesEvent::Notice(text));
        cx.notify();
    }
}

impl Render for PricesPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        if let Some((_, form, _)) = &self.editing {
            return div()
                .mt(px(6.))
                .p(px(16.))
                .rounded(px(12.))
                .bg(hex(theme.raised))
                .child(form.clone());
        }
        let custom = Settings::get(cx).config.pricing.clone();
        let mono = Settings::get(cx).font_family.clone();
        let own = custom.iter().enumerate().map(|(i, (model, price))| {
            let (edit, remove) = (model.clone(), model.clone());
            price_row(model.clone(), summary(price), mono.clone(), &theme)
                .child(
                    icon_button(("price-edit", i), Icon::Settings, "Cambiar", &theme).on_click(
                        cx.listener(move |p, _, w, cx| {
                            p.edit(Some(edit.clone()), edit.clone(), w, cx)
                        }),
                    ),
                )
                .child(
                    icon_button(("price-remove", i), Icon::Trash, "Quitar", &theme)
                        .on_click(cx.listener(move |p, _, _, cx| p.remove(remove.clone(), cx))),
                )
        });
        let missing: Vec<(String, u64)> = self
            .unpriced
            .iter()
            .filter(|(m, _)| !custom.contains_key(m))
            .take(SUGGESTIONS)
            .cloned()
            .collect();
        let suggestions = missing.into_iter().enumerate().map(|(i, (model, tokens))| {
            let picked = model.clone();
            price_row(
                model,
                format!(
                    "{} tokens sin costo en tus registros",
                    format_tokens(tokens)
                ),
                mono.clone(),
                &theme,
            )
            .child(
                button(
                    ("price-add", i),
                    "Poner precio",
                    Kind::Secondary,
                    true,
                    &theme,
                )
                .on_click(cx.listener(move |p, _, w, cx| p.edit(None, picked.clone(), w, cx))),
            )
        });
        let suggestions: Vec<_> = suggestions.collect();
        div()
            .flex()
            .flex_col()
            .child(heading("Precios por modelo", &theme))
            .child(
                div()
                    .pb(px(6.))
                    .text_size(px(12.))
                    .text_color(hex(theme.muted))
                    .child(
                        "Para estimar el costo de los modelos que Larviterm no conoce, o corregir el de uno. En dólares por millón de tokens.",
                    ),
            )
            .children(own)
            .when(custom.is_empty(), |d| {
                d.child(
                    div()
                        .py(px(8.))
                        .text_size(px(12.))
                        .text_color(hex(theme.faint))
                        .child("Los modelos de Anthropic ya tienen precio. Aquí puedes añadir los demás."),
                )
            })
            .when(!suggestions.is_empty(), |d| {
                d.child(heading("Sin precio", &theme)).children(suggestions)
            })
            .child(
                div().flex().pt(px(10.)).child(
                    button("price-new", "Añadir modelo", Kind::Secondary, true, &theme).on_click(
                        cx.listener(|p, _, w, cx| p.edit(None, String::new(), w, cx)),
                    ),
                ),
            )
    }
}

/// «Entrada $1 · salida $5 · caché leída $0.1 · escrita $1.25 / $2 (1 h)».
fn summary(p: &Price) -> String {
    format!(
        "Entrada ${} · salida ${} · caché leída ${} · escrita ${} / ${} (1 h)",
        p.input, p.output, p.cache_read, p.cache_write_5m, p.cache_write_1h
    )
}

fn price_row(model: String, detail: String, mono: String, theme: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .py(px(8.))
        .border_b_1()
        .border_color(hex(theme.border))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(
                    div()
                        .ellipsis()
                        .font_family(mono)
                        .text_size(px(12.))
                        .child(label(model)),
                )
                .child(
                    div()
                        .ellipsis()
                        .text_size(px(11.))
                        .text_color(hex(theme.muted))
                        .child(label(detail)),
                ),
        )
}

fn heading(text: &'static str, theme: &Theme) -> Div {
    div()
        .pt(px(16.))
        .pb(px(6.))
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(hex(theme.faint))
        .child(text)
}

// --- Formulario -----------------------------------------------------------------------

enum FormEvent {
    Save(String, Price),
    Cancel,
}

/// Campos de precio, en el orden de la pantalla.
const FIELDS: [(&str, &str); 5] = [
    ("Entrada", "Obligatorio"),
    ("Salida", "Obligatorio"),
    ("Caché leída", "Como la entrada"),
    ("Caché escrita (5 min)", "Como la entrada"),
    ("Caché escrita (1 h)", "Como la entrada"),
];

struct PriceForm {
    model: Entity<TextInput>,
    /// Se cambia el precio de un modelo ya guardado: el nombre no se edita.
    fixed: bool,
    prices: [Entity<TextInput>; 5],
    error: Option<SharedString>,
}

impl EventEmitter<FormEvent> for PriceForm {}

impl PriceForm {
    fn new(
        model: String,
        fixed: bool,
        price: Option<Price>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let text = |hint: &'static str, value: String, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut i = TextInput::new(hint, cx);
                if !value.is_empty() {
                    i.set_text(value, cx);
                }
                i
            })
        };
        let model = text(
            "Nombre del modelo, como aparece en los registros",
            model,
            cx,
        );
        let values = price.map(|p| {
            [
                p.input,
                p.output,
                p.cache_read,
                p.cache_write_5m,
                p.cache_write_1h,
            ]
        });
        let prices = std::array::from_fn(|i| {
            let value = values.map(|v| v[i].to_string()).unwrap_or_default();
            text(FIELDS[i].1, value, cx)
        });
        for input in std::iter::once(&model).chain(&prices) {
            cx.subscribe_in(input, window, |f, _, event, _, cx| match event {
                InputEvent::Submit { .. } => f.save(cx),
                InputEvent::Cancel => cx.emit(FormEvent::Cancel),
                _ => cx.notify(),
            })
            .detach();
        }
        let first = if fixed || !model.read(cx).text().is_empty() {
            prices[0].focus_handle(cx)
        } else {
            model.focus_handle(cx)
        };
        window.focus(&first);
        Self {
            model,
            fixed,
            prices,
            error: None,
        }
    }

    fn fail(&mut self, error: String, cx: &mut Context<Self>) {
        self.error = Some(error.into());
        cx.notify();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let model = self.model.read(cx).text().trim().to_string();
        let texts: Vec<String> = self
            .prices
            .iter()
            .map(|p| p.read(cx).text().to_string())
            .collect();
        match parse(&model, &texts) {
            Ok(price) => {
                self.error = None;
                cx.emit(FormEvent::Save(model, price));
            }
            Err(e) => self.error = Some(e.into()),
        }
        cx.notify();
    }

    /// Tabulador: modelo → entrada → … → caché de 1 h.
    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key != "tab" {
            return;
        }
        let order: Vec<FocusHandle> = (!self.fixed)
            .then(|| self.model.focus_handle(cx))
            .into_iter()
            .chain(self.prices.iter().map(|p| p.focus_handle(cx)))
            .collect();
        step_focus(&order, event.keystroke.modifiers.shift, window);
        cx.stop_propagation();
    }
}

/// Valida el formulario. Los precios de caché vacíos valen lo que la entrada.
fn parse(model: &str, texts: &[String]) -> Result<Price, String> {
    if model.is_empty() {
        return Err("Escribe el nombre del modelo.".into());
    }
    let mut values = [0.0; 5];
    for (i, text) in texts.iter().enumerate() {
        let text = text.trim().trim_start_matches('$').trim();
        values[i] = if text.is_empty() {
            if i < 2 {
                return Err(format!(
                    "Falta el precio de {}.",
                    FIELDS[i].0.to_lowercase()
                ));
            }
            values[0]
        } else {
            match text.replace(',', ".").parse::<f64>() {
                Ok(v) if v.is_finite() && (0.0..1e6).contains(&v) => v,
                _ => {
                    return Err(format!(
                        "«{text}» no es un precio válido para {}.",
                        FIELDS[i].0.to_lowercase()
                    ));
                }
            }
        };
    }
    Ok(Price {
        input: values[0],
        output: values[1],
        cache_read: values[2],
        cache_write_5m: values[3],
        cache_write_1h: values[4],
    })
}

impl Render for PriceForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let model = self.model.read(cx).text().trim().to_string();
        let caption = |text: &'static str| {
            div()
                .text_size(px(11.))
                .text_color(hex(theme.faint))
                .child(text)
        };
        let known = pricing::builtin(&model).filter(|_| !model.is_empty());
        let title: SharedString = if self.fixed {
            format!("Precio de «{model}»").into()
        } else {
            "Añadir un precio".into()
        };
        let cells = self.prices.iter().enumerate().map(|(i, input)| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .w(px(150.))
                .child(caption(FIELDS[i].0))
                .child(
                    field(&theme)
                        .child(div().text_color(hex(theme.faint)).pr(px(3.)).child("$"))
                        .child(div().flex_1().min_w_0().child(input.clone())),
                )
        });
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .on_key_down(cx.listener(Self::on_key))
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .when(!self.fixed, |d| {
                d.child(caption("Modelo"))
                    .child(field(&theme).child(self.model.clone()))
            })
            .children(known.map(|p| {
                div()
                    .text_size(px(11.))
                    .text_color(hex(theme.accent))
                    .child(format!(
                        "Larviterm ya conoce este modelo ({}). Lo que guardes lo sustituye.",
                        summary(&p).to_lowercase()
                    ))
            }))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(hex(theme.muted))
                    .child("Dólares por millón de tokens. La caché vacía cuesta como la entrada."),
            )
            .child(div().flex().flex_wrap().gap(px(10.)).children(cells))
            .children(self.error.clone().map(|e| {
                div()
                    .text_size(px(12.))
                    .text_color(hex(theme.critical))
                    .child(e)
            }))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.))
                    .pt(px(4.))
                    .child(
                        button("price-cancel", "Cancelar", Kind::Secondary, true, &theme)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(FormEvent::Cancel))),
                    )
                    .child(
                        button("price-save", "Guardar", Kind::Primary, true, &theme)
                            .on_click(cx.listener(|f, _, _, cx| f.save(cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(v: [&str; 5]) -> Vec<String> {
        v.map(String::from).to_vec()
    }

    #[test]
    fn parses_prices() {
        let p = parse("m", &texts(["1", "$5,5", " 0.1 ", "", ""])).unwrap();
        assert_eq!(
            p,
            Price {
                input: 1.0,
                output: 5.5,
                cache_read: 0.1,
                cache_write_5m: 1.0,
                cache_write_1h: 1.0,
            }
        );
        assert!(parse("", &texts(["1", "2", "", "", ""])).is_err());
        assert!(
            parse("m", &texts(["1", "", "", "", ""]))
                .unwrap_err()
                .contains("salida")
        );
        assert!(parse("m", &texts(["-1", "2", "", "", ""])).is_err());
        assert!(
            parse("m", &texts(["1", "dos", "", "", ""]))
                .unwrap_err()
                .contains("«dos»")
        );
        assert!(parse("m", &texts(["1", "2", "inf", "", ""])).is_err());
    }
}
