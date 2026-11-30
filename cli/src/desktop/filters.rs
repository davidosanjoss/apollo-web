//! Atualização das listas de bloqueio pela interface: um botão no painel de
//! recursos e um lembrete discreto quando as listas passam de 30 dias.
//!
//! Para não incomodar, o lembrete aparece no máximo uma vez por sessão, no
//! canto inferior, sem bloquear a página. "Ignorar" silencia por 14 dias e
//! fica gravado no perfil. Nada é baixado sem um clique do usuário.

use super::{Fonts, text};
use crate::network::Shield;
use apollo_engine::layout::Color;
use sdl2::{
    event::Event, keyboard::Keycode, mouse::MouseButton, pixels::Color as SdlColor, rect::Rect,
    render::Canvas, video::Window,
};
use std::{
    sync::{Arc, mpsc},
    time::SystemTime,
};

const CARD_WIDTH: u32 = 440;
const CARD_HEIGHT: u32 = 112;
const BUTTON_HEIGHT: u32 = 28;
const UPDATE_WIDTH: u32 = 150;
const IGNORE_WIDTH: u32 = 150;

pub(super) struct FilterUpdates {
    shield: Arc<Shield>,
    reminder: bool,
    job: Option<mpsc::Receiver<Result<String, String>>>,
}

impl FilterUpdates {
    pub(super) fn new(shield: Arc<Shield>) -> Self {
        let reminder = shield.needs_reminder(SystemTime::now());
        Self {
            shield,
            reminder,
            job: None,
        }
    }

    pub(super) fn updating(&self) -> bool {
        self.job.is_some()
    }

    /// Starts a download in the background. Repeated clicks are ignored.
    pub(super) fn start(&mut self) {
        if self.job.is_some() {
            return;
        }
        self.reminder = false;
        let shield = self.shield.clone();
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = sender.send(shield.update());
        });
        self.job = Some(receiver);
    }

    /// Returns a notice or an error message when a download finishes.
    pub(super) fn poll(&mut self) -> Option<Result<String, String>> {
        let result = self.job.as_ref()?.try_recv().ok()?;
        self.job = None;
        Some(match result {
            Ok(_) => {
                Ok("Listas de bloqueio atualizadas. Recarregue a página para aplicá-las.".into())
            }
            Err(error) => Err(format!("Falha ao atualizar as listas de bloqueio: {error}")),
        })
    }

    /// One line for the resources panel.
    pub(super) fn summary(&self) -> String {
        let days = self.shield.age_days(SystemTime::now());
        let age = match days {
            0 => "hoje".into(),
            1 => "há 1 dia".into(),
            _ => format!("há {days} dias"),
        };
        if self.updating() {
            "Listas de bloqueio: atualizando…".into()
        } else {
            format!("Listas de bloqueio: atualizadas {age}")
        }
    }

    /// Handles the reminder's buttons, Enter and Esc. Other events pass through,
    /// so the page keeps scrolling while the card is visible.
    pub(super) fn handle(&mut self, event: &Event, width: u32, height: u32) -> bool {
        if !self.reminder {
            return false;
        }
        let (update, ignore) = buttons(width, height);
        let choice = match *event {
            Event::KeyDown {
                keycode: Some(Keycode::RETURN | Keycode::KP_ENTER),
                ..
            } => Some(true),
            Event::KeyDown {
                keycode: Some(Keycode::ESCAPE),
                ..
            } => Some(false),
            Event::MouseButtonUp {
                mouse_btn: MouseButton::Left,
                x,
                y,
                ..
            } if update.contains_point((x, y)) => Some(true),
            Event::MouseButtonUp {
                mouse_btn: MouseButton::Left,
                x,
                y,
                ..
            } if ignore.contains_point((x, y)) => Some(false),
            Event::MouseButtonDown { x, y, .. } | Event::MouseButtonUp { x, y, .. }
                if card(width, height).contains_point((x, y)) =>
            {
                return true;
            }
            _ => None,
        };
        match choice {
            Some(true) => self.start(),
            Some(false) => {
                self.reminder = false;
                // If the profile is read-only, the card still closes for this session.
                let _ = self.shield.snooze(SystemTime::now());
            }
            None => return false,
        }
        true
    }

    pub(super) fn draw(
        &self,
        canvas: &mut Canvas<Window>,
        fonts: &mut Fonts<'_>,
    ) -> Result<(), String> {
        if !self.reminder {
            return Ok(());
        }
        let (width, height) = canvas.output_size()?;
        let card = card(width, height);
        canvas.set_draw_color(SdlColor::RGB(255, 248, 225));
        canvas.fill_rect(card)?;
        canvas.set_draw_color(SdlColor::RGB(214, 170, 60));
        canvas.draw_rect(card)?;
        let days = self.shield.age_days(SystemTime::now());
        let ink = Color(52, 40, 10);
        // Long translations or narrow windows must not spill outside the card.
        canvas.set_clip_rect(card);
        text(
            canvas,
            fonts.get(15)?,
            "Listas de bloqueio desatualizadas",
            ink,
            card.x() + 14,
            card.y() + 10,
        )?;
        text(
            canvas,
            fonts.get(13)?,
            &format!("Os filtros de anúncios estão há {days} dias sem atualização."),
            ink,
            card.x() + 14,
            card.y() + 34,
        )?;
        let (update, ignore) = buttons(width, height);
        for (rect, label, fill, color) in [
            (
                update,
                "Atualizar agora",
                SdlColor::RGB(30, 77, 144),
                Color(255, 255, 255),
            ),
            (
                ignore,
                "Ignorar por 14 dias",
                SdlColor::RGB(240, 230, 200),
                ink,
            ),
        ] {
            canvas.set_draw_color(fill);
            canvas.fill_rect(rect)?;
            text(
                canvas,
                fonts.get(13)?,
                label,
                color,
                rect.x() + 10,
                rect.y() + 6,
            )?;
        }
        canvas.set_clip_rect(None);
        Ok(())
    }
}

/// The reminder card sits in the bottom-right corner of the window.
fn card(width: u32, height: u32) -> Rect {
    let card_width = CARD_WIDTH.min(width.saturating_sub(16)).max(1);
    Rect::new(
        width.saturating_sub(card_width + 12) as i32,
        height.saturating_sub(CARD_HEIGHT + 12) as i32,
        card_width,
        CARD_HEIGHT,
    )
}

fn buttons(width: u32, height: u32) -> (Rect, Rect) {
    let card = card(width, height);
    let y = card.y() + CARD_HEIGHT as i32 - BUTTON_HEIGHT as i32 - 14;
    (
        Rect::new(card.x() + 14, y, UPDATE_WIDTH, BUTTON_HEIGHT),
        Rect::new(
            card.x() + 24 + UPDATE_WIDTH as i32,
            y,
            IGNORE_WIDTH,
            BUTTON_HEIGHT,
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_stay_inside_the_card() {
        for (width, height) in [(900, 650), (400, 200)] {
            let card = card(width, height);
            let (update, ignore) = buttons(width, height);
            assert!(card.contains_rect(update), "{width}x{height}");
            assert!(card.x() >= 0 && card.y() >= 0);
            assert!(!update.has_intersection(ignore));
        }
    }
}
