use super::{Browser, Fonts, text};
use crate::network::Mode;
use apollo_engine::layout::{
    Color, Focus, Page,
    forms::{ControlKind, MAX_FORM_TEXT},
};
use sdl2::{
    VideoSubsystem,
    event::Event,
    keyboard::{Keycode, Mod},
    mouse::MouseButton,
    pixels::Color as SdlColor,
    rect::Rect,
    render::Canvas,
    video::Window,
};

const MAX_BYTES: usize = 8192;
const BUTTONS: [(i32, u32, &str); 3] = [
    (8, 62, "Voltar"),
    (76, 75, "Avançar"),
    (157, 91, "Recarregar"),
];
const FIELD_X: i32 = 256;

#[derive(Clone, Copy)]
pub(super) enum Navigation {
    Back,
    Forward,
    Reload,
}

impl Navigation {
    pub(super) fn from_event(event: &Event) -> Option<Self> {
        match *event {
            Event::MouseButtonUp {
                mouse_btn: MouseButton::Left,
                x,
                y,
                ..
            } if (6..34).contains(&y) => {
                let index = BUTTONS
                    .iter()
                    .position(|&(left, width, _)| (left..left + width as i32).contains(&x))?;
                Some([Self::Back, Self::Forward, Self::Reload][index])
            }
            Event::KeyDown {
                keycode: Some(Keycode::BACKSPACE),
                ..
            } => Some(Self::Back),
            Event::KeyDown {
                keycode: Some(Keycode::F5),
                ..
            } => Some(Self::Reload),
            Event::KeyDown {
                keycode: Some(key),
                keymod,
                ..
            } if keymod.intersects(Mod::LALTMOD | Mod::RALTMOD) => match key {
                Keycode::LEFT => Some(Self::Back),
                Keycode::RIGHT => Some(Self::Forward),
                _ => None,
            },
            _ => None,
        }
    }
}

#[derive(Default)]
pub(super) struct AddressBar {
    edit: Option<Edit>,
}

struct Edit {
    value: String,
    field: Option<usize>,
    handle: Option<u32>,
    secret: bool,
    dirty: bool,
    replace: bool,
    error: Option<String>,
}

impl AddressBar {
    pub(super) fn field_value(&self, index: usize, handle: Option<u32>) -> Option<&str> {
        let edit = self.edit.as_ref()?;
        edit.field?;
        let matches = match (edit.handle, handle) {
            (Some(a), Some(b)) => a == b,
            _ => edit.field == Some(index),
        };
        matches.then_some(edit.value.as_str())
    }

    pub(super) fn close_field(&mut self, video: &VideoSubsystem) {
        if self.edit.as_ref().is_some_and(|edit| edit.field.is_some()) {
            self.close(video);
        }
    }

    pub(super) fn handle(
        &mut self,
        event: &Event,
        browser: &mut Browser,
        video: &VideoSubsystem,
        width: i32,
    ) -> bool {
        let focus_address = matches!(event, Event::KeyDown {
            keycode: Some(Keycode::L), keymod, ..
        } if control(*keymod))
            || matches!(*event, Event::MouseButtonUp { mouse_btn: MouseButton::Left, x, y, .. }
                if (FIELD_X..width - 8).contains(&x) && (6..34).contains(&y));
        if focus_address && let Some(remote) = &browser.remote {
            let url = remote.url.to_string();
            self.edit = Some(Edit {
                value: url,
                field: None,
                handle: None,
                secret: false,
                dirty: false,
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
            Event::TextInput { text, .. } => {
                edit.insert(text);
                if edit.field.is_some() {
                    edit.dirty = true;
                    sync_field(edit, browser, width, false, false);
                }
            }
            Event::KeyDown {
                keycode: Some(key),
                keymod,
                ..
            } => match *key {
                Keycode::ESCAPE => self.close(video),
                Keycode::TAB if edit.field.is_some() => {
                    if edit.dirty {
                        sync_field(edit, browser, width, true, false);
                    }
                    self.close(video);
                    return false;
                }
                Keycode::RETURN | Keycode::KP_ENTER => {
                    let result = if edit.field.is_some() {
                        sync_field(edit, browser, width, edit.dirty, true);
                        Ok(())
                    } else {
                        let mode = browser
                            .remote
                            .as_ref()
                            .expect("address editor")
                            .session
                            .mode();
                        destination(mode, &edit.value)
                            .and_then(|address| browser.visit(&address, width))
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
                        if edit.field.is_some() {
                            edit.dirty = true;
                            sync_field(edit, browser, width, false, false);
                        }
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
                    if edit.field.is_some() {
                        edit.dirty = true;
                        sync_field(edit, browser, width, false, false);
                    }
                }
                _ => {}
            },
            Event::MouseButtonUp { .. } => {
                if edit.field.is_some() && edit.dirty {
                    sync_field(edit, browser, width, true, false);
                }
                self.close(video);
                return false;
            }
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
                let Some(field) = page.controls.get(index) else {
                    return false;
                };
                if field.kind == ControlKind::ScriptButton {
                    if browser.pending() {
                        return false;
                    }
                    browser.message = browser.click_script(&field.name, width).err();
                } else if field.kind == ControlKind::Submit {
                    if browser.is_scripting()
                        && let Some(handle) = field.handle
                    {
                        browser.click_handle(handle, width);
                    } else {
                        if browser.pending() {
                            return false;
                        }
                        browser.message = browser.submit_form(page, index, width).err();
                    }
                } else {
                    let value = if browser.is_scripting() {
                        field.value.clone()
                    } else {
                        browser
                            .form_values
                            .get(&index)
                            .unwrap_or(&field.value)
                            .clone()
                    };
                    let replace = !value.is_empty();
                    self.edit = Some(Edit {
                        value,
                        field: Some(index),
                        handle: field.handle,
                        secret: field.kind == ControlKind::Password,
                        dirty: false,
                        replace,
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
        browser: &Browser,
        width: u32,
    ) -> Result<(), String> {
        let font = fonts.get(14)?;
        let ink = Color(28, 33, 39);
        let muted = Color(93, 104, 120);
        let accent = Color(30, 77, 144);
        let (back, forward) = browser.remote.as_ref().map_or_else(
            || (!browser.history.is_empty(), !browser.future.is_empty()),
            |remote| (!remote.history.is_empty(), !remote.future.is_empty()),
        );
        for ((x, button_width, name), available) in BUTTONS.into_iter().zip([back, forward, true]) {
            let enabled = available && !browser.pending();
            let rect = Rect::new(x, 6, button_width, 28);
            canvas.set_draw_color(if enabled {
                SdlColor::RGB(221, 232, 246)
            } else {
                SdlColor::RGB(232, 237, 243)
            });
            canvas.fill_rect(rect)?;
            canvas.set_clip_rect(rect);
            text(
                canvas,
                font,
                name,
                if enabled { accent } else { muted },
                x + 8,
                12,
            )?;
            canvas.set_clip_rect(None);
        }
        if width > FIELD_X as u32 + 16 {
            let field = Rect::new(FIELD_X, 6, width - FIELD_X as u32 - 8, 28);
            canvas.set_draw_color(if self.edit.as_ref().is_some_and(|edit| edit.replace) {
                SdlColor::RGB(211, 228, 250)
            } else {
                SdlColor::RGB(255, 255, 255)
            });
            canvas.fill_rect(field)?;
            canvas.set_draw_color(SdlColor::RGB(186, 201, 220));
            canvas.draw_rect(field)?;
            let value = match (&self.edit, &browser.remote) {
                (Some(edit), _) if edit.secret => {
                    std::borrow::Cow::Owned("•".repeat(edit.value.chars().count()))
                }
                (Some(edit), _) => std::borrow::Cow::Borrowed(edit.value.as_str()),
                (None, Some(remote)) => std::borrow::Cow::Borrowed(remote.url.as_str()),
                (None, None) => browser.path.to_string_lossy(),
            };
            let typing = self.edit.as_ref().is_some_and(|edit| !edit.replace);
            let available = field.width() - 16;
            let shown: String = if typing {
                let mut start = value.len();
                for (index, _) in value.char_indices().rev().take(256) {
                    if font
                        .size_of(&value[index..])
                        .map_err(|error| error.to_string())?
                        .0
                        >= available
                    {
                        break;
                    }
                    start = index;
                }
                value[start..].into()
            } else {
                value.chars().take(256).collect()
            };
            canvas.set_clip_rect(Rect::new(FIELD_X + 8, 7, available, 26));
            if !shown.is_empty() {
                text(canvas, font, &shown, ink, FIELD_X + 8, 12)?;
            }
            if typing {
                let offset = if shown.is_empty() {
                    0
                } else {
                    font.size_of(&shown).map_err(|error| error.to_string())?.0
                };
                canvas.set_draw_color(SdlColor::RGB(28, 33, 39));
                canvas.fill_rect(Rect::new(FIELD_X + 8 + offset as i32, 11, 1, 18))?;
            }
            canvas.set_clip_rect(None);
        }
        let hint = if browser
            .remote
            .as_ref()
            .is_some_and(|remote| remote.session.mode() == Mode::Public)
        {
            "Pesquisar com Google ou digitar endereço"
        } else if browser.remote.is_some() {
            "Digite um endereço local"
        } else {
            "Arquivo local"
        };
        let error = self
            .edit
            .as_ref()
            .and_then(|edit| edit.error.as_deref())
            .or(browser.message.as_deref());
        let shield = browser
            .remote
            .as_ref()
            .filter(|remote| remote.session.mode() == Mode::Public)
            .map(|remote| {
                if remote.protect {
                    format!(
                        "{hint} · Escudo: {} anúncios e {} rastreadores bloqueados · F12 pausa",
                        remote.blocked.ads, remote.blocked.trackers
                    )
                } else {
                    format!("{hint} · Escudo pausado nesta aba · F12 reativa")
                }
            });
        let status = if let Some(error) = error {
            error
        } else if browser.loading() {
            "Carregando…"
        } else if let Some(notice) = &browser.notice {
            notice
        } else {
            shield.as_deref().unwrap_or(hint)
        };
        let status: String = status.chars().take(256).collect();
        text(
            canvas,
            font,
            &status,
            if error.is_some() {
                Color(152, 33, 39)
            } else {
                muted
            },
            8,
            39,
        )?;
        Ok(())
    }
}

fn sync_field(edit: &Edit, browser: &mut Browser, width: i32, change: bool, enter: bool) {
    let value: String = edit.value.chars().take(MAX_FORM_TEXT).collect();
    if browser.is_scripting()
        && let Some(handle) = edit.handle
    {
        browser.input_live(handle, value, change, enter, width);
    } else if let Some(field) = edit.field {
        browser.form_values.insert(field, value);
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

fn destination(mode: Mode, input: &str) -> Result<String, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("Digite um endereço ou termo de busca.".into());
    }
    if mode != Mode::Public {
        if !input.contains("://") {
            return Err("Para pesquisar na internet, inicie o Apollo com window-web.".into());
        }
        return Ok(input.into());
    }
    if input.contains("://") {
        return Ok(input.into());
    }
    let authority = input.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.split(':').next().unwrap_or_default();
    if !input.contains(char::is_whitespace) && host.contains('.') {
        return Ok(format!("https://{input}"));
    }
    if authority.split_once(':').is_some_and(|(scheme, _)| {
        scheme.starts_with(|ch: char| ch.is_ascii_alphabetic())
            && scheme
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"+-.".contains(&byte))
    }) {
        return Ok(input.into());
    }
    let mut target =
        reqwest::Url::parse("https://www.google.com/search").expect("static search endpoint");
    target
        .query_pairs_mut()
        .append_pair("q", input)
        .append_pair("ie", "UTF-8")
        .append_pair("oe", "UTF-8");
    Ok(target.into())
}

fn control(modifiers: Mod) -> bool {
    modifiers.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_public_mode_turns_search_terms_into_encoded_requests() {
        let input = "aprender Rust + SDL & ação";
        let target = destination(Mode::Public, input).unwrap();
        let url = Mode::Public.parse(&target).unwrap();
        assert_eq!(url.host_str(), Some("www.google.com"));
        assert_eq!(url.path(), "/search");
        assert_eq!(
            url.query_pairs().collect::<Vec<_>>(),
            [
                ("q".into(), input.into()),
                ("ie".into(), "UTF-8".into()),
                ("oe".into(), "UTF-8".into()),
            ]
        );
        assert!(
            destination(Mode::Loopback, input)
                .unwrap_err()
                .contains("window-web")
        );
        assert_eq!(
            destination(Mode::Loopback, "http://127.0.0.1/").unwrap(),
            "http://127.0.0.1/"
        );
        assert_eq!(
            destination(Mode::Public, "example.com:443/path").unwrap(),
            "https://example.com:443/path"
        );
        for input in [
            "http://example.com/",
            "file:///tmp/test.html",
            "javascript:alert(1)",
        ] {
            let target = destination(Mode::Public, input).unwrap();
            assert_eq!(target, input);
            assert!(Mode::Public.parse(&target).is_err());
        }
        assert!(destination(Mode::Public, "   ").is_err());
    }

    #[test]
    fn typing_replaces_selected_address_and_keeps_utf8_inside_the_limit() {
        let mut edit = Edit {
            value: "http://127.0.0.1/old".into(),
            field: None,
            handle: None,
            secret: false,
            dirty: false,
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
