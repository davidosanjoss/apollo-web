use super::{
    BAR_HEIGHT, Browser, Fonts, WINDOW_TITLE, filters::FilterUpdates, library::Library, text,
};
use crate::{
    cache::{self, Cache},
    network::{Blocklist, Mode, Session, Shield},
    resources::{self, Limits, MIB},
    worker::Renderer,
};
use apollo_engine::layout::{Color, Page};
use reqwest::Url;
use sdl2::{
    event::Event,
    keyboard::{Keycode, Mod},
    pixels::Color as SdlColor,
    rect::Rect,
    render::Canvas,
    video::Window,
};
use std::sync::Arc;

const NAMES: [&str; 2] = ["Pessoal", "Trabalho"];
const DIRECTORY_NAMES: [&str; 2] = ["pessoal", "trabalho"];
const TAB_LIMIT: usize = 12;
const PANEL_HEIGHT: i32 = 222;
/// "Atualizar listas" button on the last line of the resources panel.
fn filter_button() -> Rect {
    Rect::new(12, BAR_HEIGHT + PANEL_HEIGHT - 30, 180, 24)
}

pub(super) struct Tab {
    pub(super) browser: Browser,
    pub(super) page: Page,
    workspace: usize,
    used: u64,
    sleeping: bool,
    restore_scroll: Option<i32>,
    estimate: u64,
}

impl Tab {
    pub(super) fn new(browser: Browser, workspace: usize) -> Self {
        Self {
            browser,
            page: Page::default(),
            workspace,
            used: 0,
            sleeping: false,
            restore_scroll: None,
            estimate: 0,
        }
    }

    pub(super) fn activate(&mut self, width: i32) {
        if self.sleeping {
            self.sleeping = false;
        }
        if let Some(remote) = &self.browser.remote {
            if remote.html.is_none() {
                self.browser.resume(width);
            } else if remote.width != width {
                self.browser.resize_remote(width);
            }
        }
    }

    pub(super) fn poll(&mut self) -> (bool, Option<Url>) {
        let mut visit = None;
        let changed = self.browser.poll_remote(&mut self.page, &mut visit);
        if changed
            && self
                .browser
                .remote
                .as_ref()
                .is_some_and(|remote| remote.html.is_some())
            && let Some(scroll) = self.restore_scroll.take()
        {
            self.browser.scroll = scroll;
        }
        if changed {
            self.estimate = self.measure();
        }
        (changed, visit)
    }

    fn measure(&self) -> u64 {
        self.page.estimated_bytes()
            + self
                .browser
                .remote
                .as_ref()
                .and_then(|remote| remote.html.as_ref())
                .map_or(0, |html| html.estimated_bytes())
    }

    fn hibernate(&mut self) {
        self.restore_scroll = self.restore_scroll.or(Some(self.browser.scroll));
        self.page = Page::default();
        if let Some(remote) = &mut self.browser.remote {
            remote.html = None;
            remote.live = None;
            remote.timer_due = None;
        }
        self.sleeping = true;
        self.estimate = 0;
    }
}

pub(super) struct Workspaces {
    home: Url,
    scripting: bool,
    /// Where JavaScript runs, per workspace.
    javascript: [Arc<super::Sites>; 2],
    renderer: Arc<Renderer>,
    sessions: [Arc<Session>; 2],
    libraries: [Library; 2],
    limits: Limits,
    sequence: u64,
    panel: bool,
    pss: Option<u64>,
    system_limit: Option<u64>,
    disk: [Result<u64, String>; 2],
    /// Filter list updates, available when the shield is active.
    pub(super) filters: Option<FilterUpdates>,
}

impl Workspaces {
    pub(super) fn new(
        home: Url,
        renderer: Renderer,
        mode: Mode,
        scripting: bool,
    ) -> Result<Self, String> {
        let limits = Limits::from_env()?;
        let root = cache::data_root();
        let blocklist = Arc::new(Blocklist::from_env()?);
        let shield = (mode == Mode::Public).then(|| Arc::new(Shield::load()));
        let session = |name| {
            let disk = root.as_ref().map(|root| {
                let root = if mode == Mode::Public {
                    root.join("public")
                } else {
                    root.clone()
                };
                Cache::new(root.join(name))
            });
            Session::with_mode(
                disk,
                limits.cache,
                limits.memory_cache,
                mode,
                blocklist.clone(),
            )
            .map(|session| match &shield {
                Some(shield) => session.with_shield(shield.clone()),
                None => session,
            })
            .map(Arc::new)
        };
        let sessions = [session(DIRECTORY_NAMES[0])?, session(DIRECTORY_NAMES[1])?];
        let group = match (mode, scripting) {
            (Mode::Public, _) => "web",
            (Mode::Loopback, true) => "loopback-js",
            (Mode::Loopback, false) => "loopback",
        };
        let libraries = DIRECTORY_NAMES.map(|workspace| Library::new(group, workspace));
        let javascript = std::array::from_fn(|index| {
            Arc::new(if scripting {
                super::Sites::everywhere()
            } else if mode == Mode::Public {
                super::Sites::except(libraries[index].javascript_disabled_hosts())
            } else {
                super::Sites::listed(libraries[index].javascript_hosts())
            })
        });
        Ok(Self {
            home,
            scripting,
            javascript,
            renderer: Arc::new(renderer),
            sessions,
            libraries,
            limits,
            sequence: 0,
            panel: false,
            pss: resources::pss(),
            system_limit: resources::cgroup_limit(),
            disk: [Ok(0), Ok(0)],
            filters: shield.map(FilterUpdates::new),
        })
    }

    pub(super) fn browser(&self, url: Url, workspace: usize) -> Browser {
        Browser::remote(
            url,
            self.renderer.clone(),
            self.sessions[workspace].clone(),
            self.javascript[workspace].clone(),
        )
    }

    pub(super) fn record_visit(&mut self, tab: &mut Tab, url: Url) {
        if let Err(error) = self.libraries[tab.workspace].visit(url) {
            tab.browser.message = Some(error);
        }
    }

    pub(super) fn close_library(&mut self, tab: &Tab) {
        self.libraries[tab.workspace].close();
    }

    pub(super) fn draw_library(
        &self,
        canvas: &mut Canvas<Window>,
        fonts: &mut Fonts<'_>,
        tab: &Tab,
        width: u32,
        viewport: u32,
    ) -> Result<(), String> {
        self.libraries[tab.workspace].draw(canvas, fonts, width, viewport)
    }

    pub(super) fn handle(
        &mut self,
        event: &Event,
        tabs: &mut Vec<Tab>,
        active: &mut usize,
        width: i32,
    ) -> bool {
        let tab = &mut tabs[*active];
        if self.libraries[tab.workspace].handle(event, &mut tab.browser, width) {
            self.panel = false;
            return true;
        }
        if self.panel
            && let Some(filters) = &mut self.filters
        {
            let clicked = matches!(*event, Event::MouseButtonUp { x, y, .. }
                if filter_button().contains_point((x, y)));
            let shortcut = matches!(*event, Event::KeyDown {
                keycode: Some(Keycode::U),
                keymod,
                repeat: false,
                ..
            } if keymod.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD));
            if clicked || shortcut {
                filters.start();
                return true;
            }
        }
        if self.panel
            && matches!(event, Event::MouseButtonUp { y, .. }
            if (BAR_HEIGHT..BAR_HEIGHT + PANEL_HEIGHT).contains(y))
        {
            return true;
        }
        let Event::KeyDown {
            keycode: Some(key),
            keymod,
            repeat: false,
            ..
        } = event
        else {
            return false;
        };
        let ctrl = keymod.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD);
        let previous_workspace = tabs[*active].workspace;
        let target = match (*key, ctrl) {
            (Keycode::T, true) if tabs.len() < TAB_LIMIT => {
                let tab = &tabs[*active];
                let url = tab
                    .browser
                    .remote
                    .as_ref()
                    .expect("workspace tab")
                    .url
                    .clone();
                tabs.push(Tab::new(self.browser(url, tab.workspace), tab.workspace));
                Some(tabs.len() - 1)
            }
            (Keycode::W, true) if tabs.len() > 1 => {
                let workspace = tabs[*active].workspace;
                tabs.remove(*active);
                Some(
                    tabs.iter()
                        .enumerate()
                        .filter(|(_, tab)| tab.workspace == workspace)
                        .max_by_key(|(_, tab)| tab.used)
                        .map_or(0, |(index, _)| index),
                )
            }
            (Keycode::TAB, true) => {
                let workspace = tabs[*active].workspace;
                (1..=tabs.len())
                    .map(|offset| (*active + offset) % tabs.len())
                    .find(|&index| tabs[index].workspace == workspace)
            }
            (Keycode::NUM_1 | Keycode::NUM_2, true) => {
                let workspace = usize::from(*key == Keycode::NUM_2);
                let existing = tabs
                    .iter()
                    .enumerate()
                    .filter(|(_, tab)| tab.workspace == workspace)
                    .max_by_key(|(_, tab)| tab.used)
                    .map(|(index, _)| index);
                if existing.is_none() && tabs.len() < TAB_LIMIT {
                    tabs.push(Tab::new(
                        self.browser(self.home.clone(), workspace),
                        workspace,
                    ));
                    Some(tabs.len() - 1)
                } else {
                    existing
                }
            }
            (Keycode::J, true) if !self.javascript[tabs[*active].workspace].is_everywhere() => {
                let tab = &mut tabs[*active];
                let remote = tab.browser.remote.as_ref().expect("workspace tab");
                let host = remote.url.host_str().unwrap_or_default().to_owned();
                let toggled = if self.javascript[tab.workspace].is_default_on() {
                    self.libraries[tab.workspace].toggle_javascript_disabled(&host)
                } else {
                    self.libraries[tab.workspace].toggle_javascript(&host)
                };
                match toggled {
                    Ok(enabled) => {
                        self.javascript[tab.workspace].set(&host, enabled);
                        tab.browser.message = Some(if enabled {
                            format!("JavaScript ligado em {host}. Ctrl+J desliga.")
                        } else {
                            format!("JavaScript desligado em {host}. Ctrl+J liga.")
                        });
                        tab.browser.reload_at(width);
                    }
                    Err(error) => tab.browser.message = Some(error),
                }
                None
            }
            (Keycode::F2, false) => {
                self.libraries[previous_workspace].close();
                self.panel = !self.panel;
                None
            }
            (Keycode::F3 | Keycode::F4, false) if self.panel => {
                self.limits.cache = adjust(self.limits.cache, *key == Keycode::F4, 8, 256);
                for (result, session) in self.disk.iter_mut().zip(&self.sessions) {
                    *result = session.set_quota(self.limits.cache);
                }
                None
            }
            (Keycode::F6 | Keycode::F7, false) if self.panel => {
                self.limits.memory = adjust(self.limits.memory, *key == Keycode::F7, 16, 4096);
                None
            }
            (Keycode::F9 | Keycode::F10, false) if self.panel => {
                self.limits.memory_cache =
                    adjust(self.limits.memory_cache, *key == Keycode::F10, 4, 64);
                for session in &self.sessions {
                    session.set_memory_quota(self.limits.memory_cache);
                }
                None
            }
            (Keycode::F11, false) if self.panel => {
                let tab = &mut tabs[*active];
                let result = self.sessions[tab.workspace].clear_cookies();
                tab.browser.message = Some(result.err().unwrap_or_else(|| {
                    "Cookies do workspace limpos. Use F5 para recarregar.".into()
                }));
                None
            }
            (Keycode::F8, false) if self.panel => {
                for session in &self.sessions {
                    session.clear_memory();
                }
                None
            }
            _ => return false,
        };
        if let Some(index) = target {
            self.libraries[previous_workspace].close();
            *active = index;
            self.sequence += 1;
            tabs[index].used = self.sequence;
            tabs[index].activate(width);
        }
        self.enforce(tabs, *active);
        true
    }

    pub(super) fn enforce(&mut self, tabs: &mut [Tab], active: usize) -> bool {
        if self.panel {
            for (bytes, session) in self.disk.iter_mut().zip(&self.sessions) {
                *bytes = session.disk_bytes();
            }
        }
        self.pss = resources::pss();
        if self.panel {
            self.system_limit = resources::cgroup_limit();
        }
        self.reclaim(tabs, active) || self.panel
    }

    fn reclaim(&self, tabs: &mut [Tab], active: usize) -> bool {
        if self.limits.memory == 0 {
            return false;
        }
        let estimate: u64 = tabs.iter().map(|tab| tab.estimate).sum::<u64>()
            + self
                .sessions
                .iter()
                .map(|session| session.memory_bytes())
                .sum::<u64>();
        let script_heap = tabs
            .iter()
            .map(|tab| tab.page.javascript_bytes)
            .sum::<u64>();
        let total = self.pss.map_or(0, |pss| pss + script_heap).max(estimate);
        if total <= self.limits.memory {
            return false;
        }
        let freed = self
            .sessions
            .iter()
            .map(|session| session.clear_memory())
            .sum::<u64>();
        let mut candidates: Vec<_> = tabs
            .iter()
            .enumerate()
            .filter(|(index, tab)| {
                *index != active
                    && !tab.sleeping
                    && !tab.browser.pending()
                    && tab.browser.form_values.is_empty()
            })
            .filter_map(|(index, tab)| {
                let bytes = tab.estimate;
                (bytes > 0).then_some((tab.used, index, bytes))
            })
            .collect();
        candidates.sort_unstable();
        let evictions = resources::evictions(
            total.saturating_sub(freed),
            self.limits.memory,
            candidates
                .into_iter()
                .map(|(_, index, bytes)| (index, bytes)),
        );
        let changed = !evictions.is_empty();
        for index in evictions {
            tabs[index].hibernate();
        }
        changed
    }

    pub(super) fn title(&self, tabs: &[Tab], active: usize) -> String {
        let workspace = tabs[active].workspace;
        let number = tabs[..=active]
            .iter()
            .filter(|tab| tab.workspace == workspace)
            .count();
        let total = tabs.iter().filter(|tab| tab.workspace == workspace).count();
        let javascript = if self.scripting {
            " · JS local"
        } else if tabs[active]
            .browser
            .remote
            .as_ref()
            .is_some_and(|remote| self.javascript[workspace].enabled(&remote.url))
        {
            " · JS ligado (Ctrl+J)"
        } else {
            " · JS desligado (Ctrl+J)"
        };
        format!(
            "{WINDOW_TITLE} · {} · Aba {number}/{total} · Ctrl+L Endereço · F2 Recursos{javascript}",
            NAMES[workspace],
        )
    }

    pub(super) fn draw_panel(
        &self,
        canvas: &mut Canvas<Window>,
        fonts: &mut Fonts<'_>,
        tabs: &[Tab],
        active: usize,
    ) -> Result<(), String> {
        if !self.panel {
            return Ok(());
        }
        let workspace = tabs[active].workspace;
        let (width, _) = canvas.output_size()?;
        canvas.set_draw_color(SdlColor::RGB(232, 240, 249));
        canvas.fill_rect(Rect::new(0, BAR_HEIGHT, width, PANEL_HEIGHT as u32))?;
        let disk = self.disk[workspace]
            .as_ref()
            .map_or_else(|_| "indisponível".into(), |bytes| display_bytes(*bytes));
        let pss = self
            .pss
            .map_or_else(|| "indisponível".into(), display_bytes);
        let sleeping = tabs.iter().filter(|tab| tab.sleeping).count();
        let budget = if self.limits.memory == 0 {
            "desativado".into()
        } else {
            display_bytes(self.limits.memory)
        };
        let pressure =
            if self.limits.memory > 0 && self.pss.is_some_and(|pss| pss > self.limits.memory) {
                " · acima da meta"
            } else {
                ""
            };
        let system_limit = self
            .system_limit
            .map_or_else(|| "sem teto detectado".into(), display_bytes);
        let lines = [
            format!("{} · {} aba(s) em repouso", NAMES[workspace], sleeping),
            format!("RAM PSS {pss} / meta {budget}{pressure} · F6− F7+"),
            format!("Teto cgroup {system_limit}"),
            format!(
                "Aba ativa estimada em {}",
                display_bytes(tabs[active].estimate)
            ),
            format!(
                "Cache em disco {disk} / {} por workspace · F3− F4+",
                display_bytes(self.limits.cache)
            ),
            format!(
                "Cache RAM {} / {} · F9− F10+ · F8 limpar",
                display_bytes(self.sessions[workspace].memory_bytes()),
                display_bytes(self.limits.memory_cache)
            ),
            "Ctrl+1/2 workspaces · Ctrl+T nova aba · Ctrl+Tab alternar · Ctrl+W fechar".into(),
            "F11 limpar cookies deste workspace · F2 fechar painel".into(),
        ];
        for (index, line) in lines.iter().enumerate() {
            text(
                canvas,
                fonts.get(14)?,
                line,
                Color(28, 33, 39),
                12,
                BAR_HEIGHT + 6 + index as i32 * 21,
            )?;
        }
        if let Some(filters) = &self.filters {
            canvas.set_draw_color(if filters.updating() {
                SdlColor::RGB(200, 208, 220)
            } else {
                SdlColor::RGB(30, 77, 144)
            });
            let button = filter_button();
            canvas.fill_rect(button)?;
            text(
                canvas,
                fonts.get(14)?,
                "Atualizar listas",
                Color(255, 255, 255),
                button.x() + 10,
                button.y() + 3,
            )?;
            text(
                canvas,
                fonts.get(14)?,
                &format!("{} · Ctrl+U", filters.summary()),
                Color(28, 33, 39),
                button.right() + 12,
                button.y() + 3,
            )?;
        }
        Ok(())
    }
}

fn adjust(bytes: u64, increase: bool, step: u64, max: u64) -> u64 {
    if increase {
        bytes.saturating_add(step * MIB).min(max * MIB)
    } else {
        bytes.saturating_sub(step * MIB)
    }
}

fn display_bytes(bytes: u64) -> String {
    if bytes == 0 || bytes >= MIB {
        format!("{:.1} MiB", bytes as f64 / MIB as f64)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::{Action, Job, Rendered};
    use apollo_engine::{layout::layout, parse};

    #[test]
    fn pressure_releases_oldest_background_tab_and_resumption_restores_scroll() {
        let url = Mode::Loopback.parse("http://127.0.0.1:8080/").unwrap();
        let renderer = Arc::new(
            Renderer::new(&super::super::FontPaths::sans_only(
                std::env::current_exe().unwrap(),
            ))
            .unwrap(),
        );
        let make_session = || Arc::new(Session::new(None, 0, 0).unwrap());
        let workspaces = Workspaces {
            home: url.clone(),
            scripting: false,
            javascript: std::array::from_fn(|_| Arc::default()),
            renderer,
            sessions: [make_session(), make_session()],
            libraries: std::array::from_fn(|_| Library::at(None)),
            limits: Limits {
                cache: 0,
                memory: 200,
                memory_cache: 0,
            },
            sequence: 2,
            panel: false,
            pss: Some(300),
            system_limit: None,
            disk: [Ok(0), Ok(0)],
            filters: None,
        };
        let mut tabs = [
            Tab::new(workspaces.browser(url.clone(), 0), 0),
            Tab::new(workspaces.browser(url.clone(), 1), 1),
            Tab::new(workspaces.browser(url.clone(), 0), 0),
        ];
        let html = "<p>página</p>".to_owned();
        let page = || layout(&parse(&html).unwrap(), 300, |_, _| 50);
        for (index, tab) in tabs.iter_mut().enumerate() {
            tab.used = index as u64;
            tab.browser.scroll = 24;
            tab.browser.remote.as_mut().unwrap().html =
                Some(Arc::new(super::super::RenderInput::new(html.clone())));
            tab.page = page();
            tab.estimate = 100;
        }

        assert!(workspaces.reclaim(&mut tabs, 0));
        assert!(!tabs[0].sleeping);
        assert!(tabs[1].sleeping);
        assert!(!tabs[2].sleeping);
        assert_eq!(tabs[1].page.estimated_bytes(), 0);
        assert!(tabs[1].browser.remote.as_ref().unwrap().html.is_none());
        assert_eq!(tabs[1].restore_scroll, Some(24));

        let (sender, receiver) = std::sync::mpsc::channel();
        let remote = tabs[1].browser.remote.as_mut().unwrap();
        remote.width = 300;
        remote.job = Some(Job {
            receiver,
            action: Action::Resume,
            width: 300,
        });
        tabs[1].activate(300);
        tabs[1].browser.scroll = 0; // The blank viewport was clamped while loading.
        sender
            .send(Ok(Rendered::plain(
                url.clone(),
                Arc::new(super::super::RenderInput::new(html.clone())),
                page(),
            )))
            .unwrap();
        assert!(tabs[1].poll().0);
        assert!(!tabs[1].sleeping);
        assert_eq!(tabs[1].browser.scroll, 24);
        assert_eq!(tabs[1].browser.remote.as_ref().unwrap().url, url);
        assert!(tabs[1].estimate > 0);
    }
}
