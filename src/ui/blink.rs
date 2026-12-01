//! Parpadeo del cursor de escritura, según el ajuste de la terminal.

use std::time::{Duration, Instant};

use gpui::{Context, Window};

use crate::config::Settings;

/// El mismo ritmo que el cursor de la terminal.
const PHASE: Duration = Duration::from_millis(530);

pub struct Blink {
    /// Última actividad: justo después el cursor se ve fijo.
    since: Instant,
    scheduled: bool,
}

impl Default for Blink {
    fn default() -> Self {
        Self {
            since: Instant::now(),
            scheduled: false,
        }
    }
}

impl Blink {
    /// Se escribió o se movió el cursor.
    pub fn reset(&mut self) {
        self.since = Instant::now();
    }

    /// `true` si toca dibujar el cursor. Programa el siguiente cambio; `get`
    /// dice dónde vive este estado.
    pub fn visible<T: 'static>(
        &mut self,
        focused: bool,
        get: fn(&mut T) -> &mut Blink,
        window: &Window,
        cx: &mut Context<T>,
    ) -> bool {
        let on = Settings::get(cx).config.terminal.cursor_blink;
        if !on || !focused || !window.is_window_active() {
            return true;
        }
        let elapsed = self.since.elapsed();
        let (visible, left) = phase(elapsed);
        if !self.scheduled {
            self.scheduled = true;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(left).await;
                let _ = this.update(cx, |t, cx| {
                    get(t).scheduled = false;
                    cx.notify();
                });
            })
            .detach();
        }
        visible
    }
}

/// Si se ve, y cuánto falta para que cambie.
fn phase(elapsed: Duration) -> (bool, Duration) {
    let (all, one) = (elapsed.as_millis() as u64, PHASE.as_millis() as u64);
    let left = one - all % one;
    (
        (all / one).is_multiple_of(2),
        // Un margen para no despertar justo antes del cambio.
        Duration::from_millis(left + 2),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phases_alternate() {
        let at = |ms| phase(Duration::from_millis(ms));
        assert!(at(0).0 && at(529).0);
        assert!(!at(530).0 && !at(1_059).0);
        assert!(at(1_060).0);
        assert_eq!(at(500).1, Duration::from_millis(32));
    }
}
