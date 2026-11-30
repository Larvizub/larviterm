//! Cómo se muestran los límites del plan.

use chrono::{DateTime, Datelike, Local};
use gpui::{Div, Hsla, div, prelude::*, px, relative};

use super::components::{format_span, format_tokens};
use crate::limits::{ContextUse, Limits, Window};
use crate::theme::{Theme, hex};

/// A partir de aquí el dato puede haber cambiado en otro sitio.
const STALE_MS: i64 = 20 * 60_000;

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// El color avisa, pero siempre acompaña al porcentaje escrito.
pub fn level(used: f32, theme: &Theme) -> Hsla {
    hex(match used {
        u if u >= 90.0 => theme.critical,
        u if u >= 75.0 => theme.warning,
        _ => theme.accent,
    })
}

pub fn meter(used: f32, theme: &Theme) -> Div {
    let fraction = (used / 100.0).clamp(0.0, 1.0);
    div()
        .h(px(4.))
        .w_full()
        .rounded_full()
        .overflow_hidden()
        .bg(theme.wash(0.14))
        .child(
            div()
                .h_full()
                // Un uso mínimo también se ve.
                .w(relative(if used > 0.0 { fraction.max(0.02) } else { 0.0 }))
                .rounded_full()
                .bg(level(used, theme)),
        )
}

pub fn percent(used: f32) -> String {
    format!("{used:.0}%")
}

/// «1h 52m», o que ya se reinició.
pub fn left(w: &Window, now: i64) -> String {
    w.left_ms(now)
        .map_or_else(|| "reiniciada".into(), format_span)
}

/// «19:00» hoy; «el jue 3 dic, 19:00» otro día.
pub fn reset_time(w: &Window, now: i64) -> String {
    const DAYS: [&str; 7] = ["lun", "mar", "mié", "jue", "vie", "sáb", "dom"];
    let at = |ms: i64| {
        DateTime::from_timestamp_millis(ms)
            .map(|t| t.with_timezone(&Local))
            .unwrap_or_default()
    };
    // Los reinicios caen en punto, pero llegan con unos milisegundos de menos.
    let (t, today) = (at(w.resets_ms + 30_000), at(now));
    let clock = t.format("%H:%M");
    if t.date_naive() == today.date_naive() {
        format!("a las {clock}")
    } else {
        format!(
            "el {} {}, {clock}",
            DAYS[t.weekday().num_days_from_monday() as usize],
            crate::usage::report::short_date(t.date_naive())
        )
    }
}

/// Segunda línea de un medidor.
pub fn session_note(w: &Window, now: i64) -> String {
    match w.left_ms(now) {
        Some(ms) => format!(
            "Quedan {} · reinicia {}",
            format_span(ms),
            reset_time(w, now)
        ),
        None => "Se reinició · lista para usar".into(),
    }
}

pub fn week_note(w: &Window, now: i64) -> String {
    match w.left_ms(now) {
        Some(_) => format!("Reinicia {}", reset_time(w, now)),
        None => "Se reinició".into(),
    }
}

/// Antigüedad del dato, solo si importa.
pub fn stale_note(l: &Limits, now: i64) -> Option<String> {
    let age = now - l.seen_ms;
    (age > STALE_MS).then(|| format!("Dato de hace {}", format_span(age)))
}

pub fn context_text(c: &ContextUse) -> String {
    format!(
        "Contexto {} de {} ({} tokens)",
        percent(c.used),
        format_tokens(c.size),
        format_tokens(c.tokens)
    )
}

/// Líneas para la ayuda emergente.
pub fn tooltip_lines(l: &Limits, now: i64) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(w) = &l.session {
        out.push(format!(
            "Sesión: {} usado · {}",
            percent(w.used_now(now)),
            lower_first(&session_note(w, now))
        ));
    }
    if let Some(w) = &l.week {
        out.push(format!(
            "Semana: {} usado · {}",
            percent(w.used_now(now)),
            lower_first(&week_note(w, now))
        ));
    }
    out.extend(stale_note(l, now));
    out
}

fn lower_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(c) => c.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn texts() {
        let now = Local.with_ymd_and_hms(2026, 11, 30, 17, 8, 0).unwrap();
        let at = |d, h, m| Window {
            used: 24.4,
            resets_ms: Local
                .with_ymd_and_hms(2026, if d < 10 { 12 } else { 11 }, d, h, m, 0)
                .unwrap()
                .timestamp_millis(),
        };
        let now_ms = now.timestamp_millis();
        let today = at(30, 19, 0);
        assert_eq!(left(&today, now_ms), "1h 52m");
        assert_eq!(
            session_note(&today, now_ms),
            "Quedan 1h 52m · reinicia a las 19:00"
        );
        assert_eq!(
            week_note(&at(3, 19, 0), now_ms),
            "Reinicia el jue 3 dic, 19:00"
        );
        assert_eq!(left(&at(30, 17, 0), now_ms), "reiniciada");
        let l = Limits {
            session: Some(today),
            week: None,
            seen_ms: now_ms,
        };
        assert_eq!(
            tooltip_lines(&l, now_ms),
            vec!["Sesión: 24% usado · quedan 1h 52m · reinicia a las 19:00"]
        );
        assert!(
            stale_note(&l, now_ms + 3_600_000)
                .unwrap()
                .contains("1h 00m")
        );
        let early = Window {
            used: 0.0,
            resets_ms: today.resets_ms - 212,
        };
        assert_eq!(reset_time(&early, now_ms), "a las 19:00");
    }
}
