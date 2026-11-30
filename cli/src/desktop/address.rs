use super::{BAR_HEIGHT, Browser, Fonts, text};
use apollo_engine::layout::{
    Color, Focus, Page,
    forms::{ControlKind, MAX_FORM_TEXT},
};
use sdl2::{
    VideoSubsystem,
    event::Event,
    keyboard::{Keycode, Mod},
    pixels::Color as SdlColor,
    rect::Rect,
    render::Canvas,
    video::Window,
};

const MAX_BYTES: usize = 8192;

#[derive(Default)]
pub(super) struct AddressBar {
    edit: Option<Edit>,
}

struct Edit {
    value: String,
    field: Option<usize>,
    replace: bool,
    error: Option<String>,
}

impl AddressBar {
    pub(super) fn handle(
        &mut self,
        event: &Event,
        browser: &mut Browser,
        video: &VideoSubsystem,
        width: i32,
    ) -> bool {
        if matches!(event, Event::KeyDown { keycode: Some(Keycode::L), keymod, .. }
            if control(*keymod))
            && let Some(remote) = &browser.remote
        {
            let url = remote.url.to_string();
            self.edit = Some(Edit {
                value: url,
                field: None,
                replace: true,
                error: None,
            });
            video.text_input().start();
            return true;
        }
        let Some(edit) = &mut self.edit else {
            return false;
        };
        match event {
            Event::TextInput { text, .. } => edit.insert(text),
            Event::KeyDown {
                keycode: Some(key),
                keymod,
                ..
            } => match *key {
                Keycode::ESCAPE => self.close(video),
                Keycode::RETURN | Keycode::KP_ENTER => {
                    let result = if let Some(field) = edit.field {
                        let value: String = edit.value.chars().take(MAX_FORM_TEXT).collect();
                        browser.form_values.insert(field, value);
                        Ok(())
                    } else {
                        browser.visit(edit.value.trim(), width)
                    };
                    match result {
                        Ok(()) => self.close(video),
                        Err(error) => edit.error = Some(error),
                    }
                }
                Keycode::A if control(*keymod) => edit.replace = true,
                Keycode::V if control(*keymod) => {
                    if let Ok(value) = video.clipboard().clipboard_text() {
                        edit.insert(&value);
                    }
                }
                Keycode::BACKSPACE => {
                    if edit.replace {
                        edit.value.clear();
                        edit.replace = false;
                    } else {
                        edit.value.pop();
                    }
                    edit.error = None;
                }
                _ => {}
            },
            Event::MouseButtonUp { .. } => self.close(video),
            _ => return false,
        }
        true
    }

    pub(super) fn activate(
        &mut self,
        browser: &mut Browser,
        page: &Page,
        focus: Focus,
        video: &VideoSubsystem,
        width: i32,
    ) -> bool {
        match focus {
            Focus::Link(index) => page
                .link(index)
                .is_some_and(|href| browser.follow_at(href, width)),
            Focus::Control(index) => {
                if browser.pending() {
                    return false;
                }
                let Some(field) = page.controls.get(index) else {
                    return false;
                };
                if field.kind == ControlKind::ScriptButton {
                    browser.message = browser.click_script(&field.name, width).err();
                } else if field.kind == ControlKind::Submit {
                    browser.message = browser.submit_form(page, index, width).err();
                } else {
                    self.edit = Some(Edit {
                        value: browser
                            .form_values
                            .get(&index)
                            .unwrap_or(&field.value)
                            .clone(),
                        field: Some(index),
                        replace: true,
                        error: None,
                    });
                    video.text_input().start();
                }
                false
            }
        }
    }

    fn close(&mut self, video: &VideoSubsystem) {
        self.edit = None;
        video.text_input().stop();
    }

    pub(super) fn draw(
        &self,
        canvas: &mut Canvas<Window>,
        fonts: &mut Fonts<'_>,
        width: u32,
    ) -> Result<(), String> {
        let Some(edit) = &self.edit else {
            return Ok(());
        };
        canvas.set_draw_color(if edit.replace {
            SdlColor::RGB(206, 224, 250)
        } else {
            SdlColor::RGB(255, 255, 255)
        });
        canvas.fill_rect(Rect::new(
            77,
            3,
            width.saturating_sub(80),
            (BAR_HEIGHT - 6) as u32,
        ))?;
        let (label, color) = if let Some(error) = &edit.error {
            (error.as_str(), Color(152, 33, 39))
        } else {
            (edit.value.as_str(), Color(28, 33, 39))
        };
        let start = label
            .char_indices()
            .rev()
            .nth(100)
            .map_or(0, |(index, ch)| index + ch.len_utf8());
        if !label.is_empty() {
            text(canvas, fonts.get(14)?, &label[start..], color, 84, 8)?;
        }
        Ok(())
    }
}

impl Edit {
    fn insert(&mut self, value: &str) {
        if self.replace {
            self.value.clear();
            self.replace = false;
        }
        for ch in value.chars().filter(|ch| !ch.is_control()) {
            if self.value.len() + ch.len_utf8() > MAX_BYTES {
                break;
            }
            self.value.push(ch);
        }
        self.error = None;
    }
}

fn control(modifiers: Mod) -> bool {
    modifiers.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_replaces_selected_address_and_keeps_utf8_inside_the_limit() {
        let mut edit = Edit {
            value: "http://127.0.0.1/old".into(),
            field: None,
            replace: true,
            error: Some("erro".into()),
        };
        edit.insert("é\0\n");
        assert_eq!(edit.value, "é");
        assert!(edit.error.is_none());
        edit.insert(&"a".repeat(MAX_BYTES - 3));
        edit.insert("éb");
        assert_eq!(edit.value.len(), MAX_BYTES - 1);
    }
}
