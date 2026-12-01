use super::{BAR_HEIGHT, Browser, Fonts, text};
use apollo_engine::layout::Color;
use reqwest::Url;
use sdl2::{
    event::Event,
    keyboard::{Keycode, Mod},
    pixels::Color as SdlColor,
    rect::Rect,
    render::Canvas,
    video::Window,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

const URL_BYTES: usize = 8192;
const FAVORITE_LIMIT: usize = 128;
const HISTORY_LIMIT: usize = 256;
const FILE_BYTES: u64 = 8 * 1024 * 1024;

#[derive(Clone, Copy)]
enum List {
    Favorites,
    History,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Data {
    favorites: Vec<String>,
    history: Vec<String>,
    history_enabled: bool,
    /// Hosts where the user turned JavaScript on with Ctrl+J (opt-in modes).
    javascript: Vec<String>,
    /// Hosts where the user turned JavaScript off with Ctrl+J (public Web).
    javascript_disabled: Vec<String>,
}

const JAVASCRIPT_LIMIT: usize = 512;

pub(super) struct Library {
    file: Option<PathBuf>,
    data: Data,
    panel: Option<List>,
    selected: usize,
    error: Option<String>,
}

impl Library {
    pub(super) fn new(group: &str, workspace: &str) -> Self {
        let root = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| {
                let home = PathBuf::from(std::env::var_os("HOME")?);
                home.is_absolute().then(|| home.join(".local/share"))
            });
        Self::at(root.map(|root| {
            root.join("apollo-web")
                .join(group)
                .join(format!("{workspace}.json"))
        }))
    }

    pub(super) fn at(file: Option<PathBuf>) -> Self {
        let (data, error) = match file.as_deref().map(read).transpose() {
            Ok(data) => (data.unwrap_or_default(), None),
            Err(error) => (Data::default(), Some(format!("Biblioteca: {error}"))),
        };
        Self {
            file,
            data,
            panel: None,
            selected: 0,
            error,
        }
    }

    fn change(&mut self, edit: impl FnOnce(&mut Data) -> bool) -> Result<(), String> {
        let result = match &self.file {
            Some(path) => update(path, edit).map(|data| self.data = data),
            None => {
                edit(&mut self.data);
                Ok(())
            }
        };
        result.map_err(|error| format!("Biblioteca: {error}"))
    }

    pub(super) fn visit(&mut self, mut url: Url) -> Result<(), String> {
        if !self.data.history_enabled {
            return Ok(());
        }
        url.set_query(None);
        url.set_fragment(None);
        let url: String = url.into();
        if url.len() > URL_BYTES {
            return Ok(());
        }
        self.change(|data| {
            if !data.history_enabled || data.history.first() == Some(&url) {
                return false;
            }
            data.history.retain(|entry| entry != &url);
            data.history.insert(0, url);
            data.history.truncate(HISTORY_LIMIT);
            true
        })
    }

    pub(super) fn javascript_hosts(&self) -> Vec<String> {
        self.data.javascript.clone()
    }

    pub(super) fn javascript_disabled_hosts(&self) -> Vec<String> {
        self.data.javascript_disabled.clone()
    }

    /// Turns JavaScript on or off for a host (opt-in mode) and returns the new state.
    pub(super) fn toggle_javascript(&mut self, host: &str) -> Result<bool, String> {
        if host.is_empty() || host.len() > 253 {
            return Err("Endereço sem nome de site.".into());
        }
        let enabled = !self.data.javascript.iter().any(|item| item == host);
        self.change(|data| {
            data.javascript.retain(|item| item != host);
            if enabled {
                if data.javascript.len() >= JAVASCRIPT_LIMIT {
                    data.javascript.remove(0);
                }
                data.javascript.push(host.to_owned());
            }
            true
        })?;
        Ok(enabled)
    }

    /// Turns JavaScript off or back on for a host (default-on mode) and returns
    /// whether JavaScript is now enabled on that host.
    pub(super) fn toggle_javascript_disabled(&mut self, host: &str) -> Result<bool, String> {
        if host.is_empty() || host.len() > 253 {
            return Err("Endereço sem nome de site.".into());
        }
        let disabled = !self
            .data
            .javascript_disabled
            .iter()
            .any(|item| item == host);
        self.change(|data| {
            data.javascript_disabled.retain(|item| item != host);
            if disabled {
                if data.javascript_disabled.len() >= JAVASCRIPT_LIMIT {
                    data.javascript_disabled.remove(0);
                }
                data.javascript_disabled.push(host.to_owned());
            }
            true
        })?;
        Ok(!disabled)
    }

    fn entries(&self, list: List) -> &[String] {
        match list {
            List::Favorites => &self.data.favorites,
            List::History => &self.data.history,
        }
    }

    pub(super) fn close(&mut self) {
        self.panel = None;
    }

    pub(super) fn handle(&mut self, event: &Event, browser: &mut Browser, width: i32) -> bool {
        let Event::KeyDown {
            keycode: Some(key),
            keymod,
            repeat,
            ..
        } = *event
        else {
            return self.panel.is_some()
                && matches!(
                    event,
                    Event::MouseButtonUp { .. } | Event::MouseWheel { .. }
                );
        };
        let ctrl = keymod.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD);
        let shift = keymod.intersects(Mod::LSHIFTMOD | Mod::RSHIFTMOD);
        let alt = keymod.intersects(Mod::LALTMOD | Mod::RALTMOD);
        let show = match (key, ctrl, shift, alt) {
            (Keycode::B, true, true, false) => Some(List::Favorites),
            (Keycode::H, true, false, false) => Some(List::History),
            _ => None,
        };
        if let Some(list) = show {
            if !repeat {
                if let Some(path) = &self.file {
                    match read(path) {
                        Ok(data) => {
                            self.data = data;
                            self.error = None;
                        }
                        Err(error) => self.error = Some(format!("Biblioteca: {error}")),
                    }
                }
                self.panel = Some(list);
                self.selected = 0;
            }
            return true;
        }
        if (key, ctrl, shift, alt) == (Keycode::D, true, false, false) {
            if !repeat {
                browser.message = Some(self.toggle_favorite(browser));
            }
            return true;
        }
        let Some(list) = self.panel else { return false };
        let len = self.entries(list).len();
        let selected = self.selected.min(len.saturating_sub(1));
        let result = match (key, ctrl, shift, alt) {
            (Keycode::ESCAPE, false, false, false) => {
                self.close();
                return true;
            }
            (Keycode::UP, false, false, false) => {
                self.selected = selected.saturating_sub(1);
                return true;
            }
            (Keycode::DOWN, false, false, false) => {
                self.selected = (selected + 1).min(len.saturating_sub(1));
                return true;
            }
            (Keycode::RETURN | Keycode::KP_ENTER, false, false, false) if !repeat => {
                if let Some(url) = self.entries(list).get(selected) {
                    match browser.visit(url, width) {
                        Ok(()) => self.close(),
                        Err(error) => self.error = Some(error),
                    }
                }
                return true;
            }
            (Keycode::F8, false, false, false) if !repeat && matches!(list, List::History) => {
                let enabled = !self.data.history_enabled;
                self.change(|data| {
                    data.history_enabled = enabled;
                    true
                })
            }
            (Keycode::DELETE, true, false, false) if !repeat && matches!(list, List::History) => {
                self.change(|data| {
                    data.history.clear();
                    true
                })
            }
            (Keycode::DELETE, false, false, false) if !repeat => {
                let Some(url) = self.entries(list).get(selected).cloned() else {
                    return true;
                };
                self.change(|data| {
                    let entries = match list {
                        List::Favorites => &mut data.favorites,
                        List::History => &mut data.history,
                    };
                    entries.retain(|entry| entry != &url);
                    true
                })
            }
            (Keycode::F2, false, false, false)
            | (
                Keycode::NUM_1 | Keycode::NUM_2 | Keycode::T | Keycode::W | Keycode::TAB,
                true,
                _,
                _,
            ) => {
                return false;
            }
            _ => return true,
        };
        self.error = result.err();
        self.selected = selected.min(self.entries(list).len().saturating_sub(1));
        true
    }

    fn toggle_favorite(&mut self, browser: &Browser) -> String {
        let Some(remote) = browser
            .remote
            .as_ref()
            .filter(|remote| remote.html.is_some())
        else {
            return "Abra uma página antes de favoritar.".into();
        };
        let url = remote.url.to_string();
        if url.len() > URL_BYTES {
            return "Endereço acima do limite de favoritos.".into();
        }
        let mut message = "Favorito salvo.";
        self.change(|data| {
            if let Some(index) = data.favorites.iter().position(|entry| entry == &url) {
                data.favorites.remove(index);
                message = "Favorito removido.";
            } else if data.favorites.len() < FAVORITE_LIMIT {
                data.favorites.insert(0, url);
            } else {
                message = "Limite de favoritos atingido.";
                return false;
            }
            true
        })
        .map_or_else(|error| error, |()| message.into())
    }

    pub(super) fn draw(
        &self,
        canvas: &mut Canvas<Window>,
        fonts: &mut Fonts<'_>,
        width: u32,
        viewport: u32,
    ) -> Result<(), String> {
        let Some(list) = self.panel else {
            return Ok(());
        };
        let entries = self.entries(list);
        let title = match list {
            List::Favorites => "Favoritos · ↑↓ selecionam · Enter abre · Delete remove · Esc fecha",
            List::History if self.data.history_enabled => {
                "Histórico ativo · F8 desativa · Ctrl+Delete limpa · Enter abre · Esc fecha"
            }
            List::History => {
                "Histórico desativado · F8 ativa · Ctrl+Delete limpa · Enter abre · Esc fecha"
            }
        };
        let bounds = Rect::new(0, BAR_HEIGHT, width, viewport.max(1));
        canvas.set_draw_color(SdlColor::RGB(243, 246, 250));
        canvas.fill_rect(bounds)?;
        canvas.set_clip_rect(bounds);
        let font = fonts.get(14)?;
        let ink = Color(28, 33, 39);
        text(canvas, font, title, ink, 12, BAR_HEIGHT + 8)?;
        if let Some(status) = self.error.as_deref().or(self
            .file
            .is_none()
            .then_some("Dados disponíveis apenas nesta execução."))
        {
            let status: String = status.chars().take(160).collect();
            text(
                canvas,
                font,
                &status,
                Color(144, 42, 30),
                12,
                BAR_HEIGHT + 30,
            )?;
        }
        let rows = ((viewport.saturating_sub(56) / 24) as usize).max(1);
        let selected = self.selected.min(entries.len().saturating_sub(1));
        let start = (selected / rows) * rows;
        for (index, entry) in entries.iter().enumerate().skip(start).take(rows) {
            let y = BAR_HEIGHT + 54 + ((index - start) as i32) * 24;
            if index == selected {
                canvas.set_draw_color(SdlColor::RGB(215, 230, 249));
                canvas.fill_rect(Rect::new(0, y - 3, width, 24))?;
            }
            let label: String = entry.chars().take(192).collect();
            text(canvas, font, &label, ink, 12, y)?;
        }
        if entries.is_empty() {
            text(
                canvas,
                font,
                "Nenhum endereço salvo.",
                ink,
                12,
                BAR_HEIGHT + 54,
            )?;
        }
        canvas.set_clip_rect(None);
        Ok(())
    }
}

fn read(path: &Path) -> io::Result<Data> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Data::default()),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(FILE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > FILE_BYTES {
        return Err(io::Error::other("Arquivo acima do limite de tamanho."));
    }
    let data: Data = serde_json::from_slice(&bytes)?;
    if data.favorites.len() > FAVORITE_LIMIT
        || data.history.len() > HISTORY_LIMIT
        || data.javascript.len() > JAVASCRIPT_LIMIT
        || data.javascript_disabled.len() > JAVASCRIPT_LIMIT
        || data
            .javascript
            .iter()
            .chain(&data.javascript_disabled)
            .any(|host| {
                host.is_empty()
                    || host.len() > 253
                    || !host.chars().all(|ch| {
                        ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '[' | ']' | ':')
                    })
            })
        || data.favorites.iter().chain(&data.history).any(|url| {
            url.len() > URL_BYTES || !Url::parse(url).is_ok_and(|parsed| parsed.as_str() == url)
        })
    {
        return Err(io::Error::other("Dados de navegação inválidos."));
    }
    Ok(data)
}

fn update(path: &Path, edit: impl FnOnce(&mut Data) -> bool) -> io::Result<Data> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("Diretório ausente."))?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path.with_extension("lock"))?;
    lock.try_lock().map_err(io::Error::from)?;
    let result: io::Result<Data> = (|| {
        let mut data = read(path)?;
        if edit(&mut data) {
            let mut file = tempfile::NamedTempFile::new_in(dir)?;
            serde_json::to_writer(&mut file, &data)?;
            file.flush()?;
            file.as_file().sync_all()?;
            file.persist(path)?;
        }
        Ok(data)
    })();
    // Release before dropping the descriptor, which a renderer fork may briefly inherit.
    let unlocked = lock.unlock();
    let data = result?;
    unlocked?;
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_is_opt_in_bounded_and_drops_query_and_fragment() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pessoal.json");
        let mut library = Library::at(Some(file.clone()));
        let url = Url::parse("https://example.com/form?secret=value#fragment").unwrap();
        library.visit(url.clone()).unwrap();
        assert!(!file.exists());

        library
            .change(|data| {
                data.history_enabled = true;
                true
            })
            .unwrap();
        library.visit(url.clone()).unwrap();
        for index in 0..HISTORY_LIMIT {
            library
                .visit(Url::parse(&format!("https://example.com/{index}")).unwrap())
                .unwrap();
        }
        library.visit(url.clone()).unwrap();
        library.visit(url).unwrap();

        let stored = read(&file).unwrap();
        assert!(stored.history_enabled);
        assert_eq!(stored.history.len(), HISTORY_LIMIT);
        assert_eq!(stored.history[0], "https://example.com/form");
        assert!(stored.history.iter().all(|url| !url.contains(['?', '#'])));
        assert!(
            read(&dir.path().join("trabalho.json"))
                .unwrap()
                .history
                .is_empty()
        );
    }

    #[test]
    fn independent_writers_preserve_favorites_and_respect_history_disabled_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pessoal.json");
        let mut first = Library::at(Some(file.clone()));
        first
            .change(|data| {
                data.history_enabled = true;
                true
            })
            .unwrap();
        let mut second = Library::at(Some(file.clone()));
        first
            .change(|data| {
                data.favorites.push("https://example.com/first".into());
                true
            })
            .unwrap();
        second
            .change(|data| {
                data.favorites.push("https://example.com/second".into());
                data.history_enabled = false;
                true
            })
            .unwrap();
        first
            .visit(Url::parse("https://example.com/private").unwrap())
            .unwrap();
        let stored = read(&file).unwrap();
        assert_eq!(
            stored.favorites,
            ["https://example.com/first", "https://example.com/second"]
        );
        assert!(stored.history.is_empty());
    }

    #[test]
    fn public_javascript_starts_enabled_and_persists_per_host_opt_out() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("pessoal.json");
        let mut library = Library::at(Some(file.clone()));
        let sites = super::super::Sites::except(library.javascript_disabled_hosts());
        let example = Url::parse("https://example.com/").unwrap();
        let other = Url::parse("https://rust-lang.org/").unwrap();
        assert!(sites.enabled(&example));
        assert!(sites.enabled(&other));

        let enabled = library.toggle_javascript_disabled("example.com").unwrap();
        assert!(!enabled);
        sites.set("example.com", enabled);
        assert!(!sites.enabled(&example));
        assert!(sites.enabled(&other));

        // Persisted across reloads.
        let reloaded = Library::at(Some(file));
        let reloaded_sites = super::super::Sites::except(reloaded.javascript_disabled_hosts());
        assert!(!reloaded_sites.enabled(&example));
        assert!(reloaded_sites.enabled(&other));

        // Second toggle turns JavaScript back on.
        let enabled = library.toggle_javascript_disabled("example.com").unwrap();
        assert!(enabled);
        sites.set("example.com", enabled);
        assert!(sites.enabled(&example));
    }
}
