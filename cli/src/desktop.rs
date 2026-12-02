mod address;
mod filters;
mod library;
mod workspaces;

use crate::{
    network,
    subresources::{self, RenderInput},
    worker::{Frame, LiveRenderer, Renderer, Update},
};
use address::{AddressBar, Navigation};
use apollo_engine::{
    Node,
    layout::{
        Color, Face, Family, Focus, Page, Paint, assets::Assets, forms::ControlKind,
        layout_with_assets,
    },
    parse,
};
use sdl2::{
    event::Event,
    keyboard::{Keycode, Mod},
    mouse::MouseButton,
    pixels::Color as SdlColor,
    rect::Rect,
    render::Canvas,
    ttf::{Font, Sdl2TtfContext},
    video::Window,
};
use std::{
    collections::{HashMap, hash_map::Entry},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use workspaces::{Tab, Workspaces};

const BAR_HEIGHT: i32 = 58;
const WINDOW_TITLE: &str = "Apollo Rust";

pub fn run(path: &Path) -> Result<(), String> {
    run_browser(Browser::open(path)?, None)
}

pub fn run_url(address: &str, mode: network::Mode, scripting: bool) -> Result<(), String> {
    let url = mode.parse(address)?;
    let renderer = Renderer::new(&FontPaths::system()?)?;
    // The public Web runs scripts on the sites the user allows, so its
    // sandbox check covers the script renderer too.
    if scripting || mode == network::Mode::Public {
        renderer.audit_javascript()?;
    }
    let workspaces = Workspaces::new(
        url.clone(),
        renderer,
        mode,
        scripting && mode == network::Mode::Loopback,
    )?;
    let initial = workspaces.browser(url, 0);
    run_browser(initial, Some(workspaces))
}

fn run_browser(browser: Browser, mut workspaces: Option<Workspaces>) -> Result<(), String> {
    let sdl = sdl2::init()?;
    let video = sdl.video()?;
    let ttf = sdl2::ttf::init().map_err(|error| error.to_string())?;
    let mut fonts = Fonts::new(&ttf, FontPaths::system()?);
    let mut window = video
        .window(WINDOW_TITLE, 900, 650)
        .position_centered()
        .resizable()
        .build()
        .map_err(|error| error.to_string())?;
    window
        .set_minimum_size(400, 200)
        .map_err(|error| error.to_string())?;
    let mut canvas = window
        .into_canvas()
        .software()
        .build()
        .map_err(|error| error.to_string())?;
    let mut events = sdl.event_pump()?;
    let mut address = AddressBar::default();
    video.text_input().stop();
    let (width, _) = canvas.output_size()?;
    let mut tabs = vec![Tab::new(browser, 0)];
    tabs[0].page = tabs[0].browser.page(&mut fonts, width as i32)?;
    tabs[0].activate(width as i32);
    let mut active = 0;
    let mut redraw = true;
    let mut last_sample = Instant::now();
    loop {
        let (width, height) = canvas.output_size()?;
        let viewport = (height as i32 - BAR_HEIGHT).max(1);
        let mut changed = false;
        for (index, tab) in tabs.iter_mut().enumerate() {
            let (updated, visit) = tab.poll();
            changed |= updated;
            // A field the page focused opens for typing, as a click would.
            if let Some(handle) = tab.browser.focus_field.take()
                && index == active
                && visit.is_none()
                && let Some(control) =
                    tab.page.controls.iter().position(|control| {
                        control.handle == Some(handle) && control.kind.is_text()
                    })
                && address.field_value(control, Some(handle)).is_none()
            {
                tab.browser.focus = Some(Focus::Control(control));
                address.activate(
                    &mut tab.browser,
                    &tab.page,
                    Focus::Control(control),
                    &video,
                    width as i32,
                );
                changed = true;
            }
            if let Some(url) = visit {
                if index == active {
                    address.close_field(&video);
                }
                if let Some(workspaces) = &mut workspaces {
                    workspaces.record_visit(tab, url);
                }
            }
        }
        if let Some(filters) = workspaces.as_mut().and_then(|w| w.filters.as_mut())
            && let Some(result) = filters.poll()
        {
            let browser = &mut tabs[active].browser;
            match result {
                Ok(notice) => browser.notice = Some(notice),
                Err(error) => browser.message = Some(error),
            }
            changed = true;
        }
        if let Some(workspaces) = &mut workspaces
            && (changed || last_sample.elapsed().as_secs() >= 1)
        {
            changed |= workspaces.enforce(&mut tabs, active);
            last_sample = Instant::now();
        }
        redraw |= changed;
        if redraw {
            let tab = &mut tabs[active];
            let max_scroll = (tab.page.height - viewport).max(0);
            tab.browser.scroll = tab.browser.scroll.clamp(0, max_scroll);
            draw(
                &mut canvas,
                &mut fonts,
                &tab.page,
                &tab.browser,
                &address,
                width,
                viewport as u32,
            )?;
            if let Some(workspaces) = &workspaces {
                let workspace = workspaces.title(&tabs, active);
                if canvas.window().title() != workspace {
                    canvas
                        .window_mut()
                        .set_title(&workspace)
                        .map_err(|error| error.to_string())?;
                }
                workspaces.draw_panel(&mut canvas, &mut fonts, &tabs, active)?;
                workspaces.draw_library(
                    &mut canvas,
                    &mut fonts,
                    &tabs[active],
                    width,
                    viewport as u32,
                )?;
                if let Some(filters) = &workspaces.filters {
                    filters.draw(&mut canvas, &mut fonts)?;
                }
            }
            address.draw(&mut canvas, &mut fonts, &tabs[active].browser, width)?;
            canvas.present();
            redraw = false;
        }

        {
            let browser = &mut tabs[active].browser;
            browser.set_viewport(viewport);
            browser.sync_scroll(width as i32);
        }
        let event = if workspaces.is_some() {
            let mut interval = if tabs.iter().any(|tab| tab.browser.pending()) {
                33
            } else {
                250
            };
            if let Some(remaining) = tabs[active].browser.timer_wait() {
                interval = interval.min(remaining);
            }
            let Some(event) = events.wait_event_timeout(interval) else {
                // The frame the timer produces, if any, redraws when it arrives.
                tabs[active].browser.run_timer(width as i32);
                continue;
            };
            event
        } else {
            events.wait_event()
        };
        // The reminder takes Enter and Esc first, so Esc closes it instead of the window.
        if let Some(filters) = workspaces.as_mut().and_then(|w| w.filters.as_mut())
            && filters.handle(&event, width, height)
        {
            redraw = true;
            continue;
        }
        if address.handle(&event, &mut tabs[active].browser, &video, width as i32) {
            if let Some(workspaces) = &mut workspaces {
                workspaces.close_library(&tabs[active]);
            }
            redraw = true;
            continue;
        }
        if let Some(navigation) = Navigation::from_event(&event) {
            let tab = &mut tabs[active];
            if let Some(workspaces) = &mut workspaces {
                workspaces.close_library(tab);
            }
            let changed = match navigation {
                Navigation::Back => tab.browser.back_at(width as i32),
                Navigation::Forward => tab.browser.forward_at(width as i32),
                Navigation::Reload => tab.browser.reload_at(width as i32),
            };
            if changed {
                tab.page = tab.browser.page(&mut fonts, width as i32)?;
            }
            redraw = true;
            continue;
        }
        if let Some(workspaces) = &mut workspaces
            && workspaces.handle(&event, &mut tabs, &mut active, width as i32)
        {
            redraw = true;
            continue;
        }

        let Tab { browser, page, .. } = &mut tabs[active];
        let max_scroll = (page.height - viewport).max(0);
        match event {
            Event::Quit { .. }
            | Event::KeyDown {
                keycode: Some(Keycode::ESCAPE),
                ..
            } => break,
            Event::Window {
                win_event: sdl2::event::WindowEvent::SizeChanged(..),
                ..
            } => {
                let (width, _) = canvas.output_size()?;
                if !browser.resize_remote(width as i32) {
                    *page = browser.page(&mut fonts, width as i32)?;
                }
            }
            Event::Window {
                win_event: sdl2::event::WindowEvent::Exposed,
                ..
            } => {}
            Event::KeyDown {
                keycode: Some(Keycode::F12),
                ..
            } => browser.toggle_shield(width as i32),
            Event::MouseWheel { y, direction, .. } => {
                let delta = y.saturating_mul(48);
                if direction == sdl2::mouse::MouseWheelDirection::Flipped {
                    browser.scroll = browser.scroll.saturating_add(delta);
                } else {
                    browser.scroll = browser.scroll.saturating_sub(delta);
                }
            }
            Event::KeyDown {
                keycode: Some(Keycode::DOWN),
                ..
            } => browser.scroll += 42,
            Event::KeyDown {
                keycode: Some(Keycode::UP),
                ..
            } => browser.scroll -= 42,
            Event::KeyDown {
                keycode: Some(Keycode::PAGEDOWN),
                ..
            } => browser.scroll += viewport,
            Event::KeyDown {
                keycode: Some(Keycode::PAGEUP),
                ..
            } => browser.scroll -= viewport,
            Event::KeyDown {
                keycode: Some(Keycode::HOME),
                ..
            } => browser.scroll = 0,
            Event::KeyDown {
                keycode: Some(Keycode::END),
                ..
            } => browser.scroll = max_scroll,
            Event::KeyDown {
                keycode: Some(Keycode::TAB),
                keymod,
                ..
            } => {
                browser.focus_next(
                    page,
                    viewport,
                    keymod.intersects(Mod::LSHIFTMOD | Mod::RSHIFTMOD),
                );
            }
            Event::KeyDown {
                keycode: Some(Keycode::RETURN | Keycode::KP_ENTER),
                ..
            } => {
                if let Some(focus) = browser.focus
                    && address.activate(browser, page, focus, &video, width as i32)
                {
                    *page = browser.page(&mut fonts, width as i32)?;
                }
            }
            Event::MouseButtonUp {
                mouse_btn: MouseButton::Left,
                x,
                y,
                ..
            } if y >= BAR_HEIGHT => {
                let page_y = y - BAR_HEIGHT + browser.scroll;
                let focus = page.focus_at(x, page_y);
                let is_text = matches!(focus, Some(Focus::Control(index))
                    if page.controls.get(index).is_some_and(|control| control.kind.is_text()));
                // On scripted pages, buttons and links go to scripts; text/password
                // fields open the browser editor and also notify scripts of focus/click.
                let own_control = is_text
                    || (!browser.is_scripting()
                        && matches!(focus, Some(Focus::Control(index))
                            if page.controls.get(index).is_some_and(|control| control.kind != ControlKind::ScriptButton)));
                if !own_control && browser.click_live(x, page_y, width as i32) {
                    browser.focus = focus;
                } else if let Some(focus) = focus {
                    browser.focus = Some(focus);
                    if is_text {
                        browser.click_live(x, page_y, width as i32);
                    }
                    if address.activate(browser, page, focus, &video, width as i32) {
                        *page = browser.page(&mut fonts, width as i32)?;
                    }
                }
            }
            _ => continue,
        }
        redraw = true;
    }
    Ok(())
}

struct Browser {
    root: PathBuf,
    path: PathBuf,
    nodes: Vec<Node>,
    history: Vec<(PathBuf, i32)>,
    future: Vec<(PathBuf, i32)>,
    focus: Option<Focus>,
    form_values: HashMap<usize, String>,
    /// A text field the page focused, by element handle, to open for typing.
    focus_field: Option<u32>,
    scroll: i32,
    message: Option<String>,
    /// Informational status, such as a finished filter update. Errors win.
    notice: Option<String>,
    remote: Option<Remote>,
}

impl Browser {
    fn open(path: &Path) -> Result<Self, String> {
        let path = path.canonicalize().map_err(|error| error.to_string())?;
        let root = path.parent().ok_or("Arquivo sem diretório")?.to_owned();
        let nodes = document(&path)?;
        Ok(Self {
            root,
            path,
            nodes,
            history: Vec::new(),
            future: Vec::new(),
            focus: None,
            form_values: HashMap::new(),
            focus_field: None,
            scroll: 0,
            message: None,
            notice: None,
            remote: None,
        })
    }

    fn page(&self, fonts: &mut Fonts<'_>, width: i32) -> Result<Page, String> {
        layout_with_fonts(&self.nodes, Assets::default(), fonts, width)
    }

    fn remote(
        url: reqwest::Url,
        renderer: std::sync::Arc<Renderer>,
        session: std::sync::Arc<network::Session>,
        javascript: std::sync::Arc<Sites>,
    ) -> Self {
        Self {
            root: PathBuf::new(),
            path: PathBuf::new(),
            nodes: Vec::new(),
            history: Vec::new(),
            future: Vec::new(),
            focus: None,
            form_values: HashMap::new(),
            focus_field: None,
            scroll: 0,
            message: None,
            notice: None,
            remote: Some(Remote {
                url,
                renderer,
                session,
                javascript,
                scripting: false,
                live: None,
                timer_due: None,
                html: None,
                visited: false,
                history: Vec::new(),
                future: Vec::new(),
                job: None,
                width: 0,
                height: 600,
                sent_scroll: 0,
                scroll_sent_at: Instant::now(),
                pending_input: None,
                pending_click: None,
                protect: true,
                blocked: network::Blocked::default(),
                sockets: network::sockets::Hub::default(),
                fetches: Fetches::default(),
            }),
        }
    }

    fn is_scripting(&self) -> bool {
        self.remote
            .as_ref()
            .is_some_and(|remote| remote.scripting && remote.live.is_some())
    }

    fn pending(&self) -> bool {
        self.remote
            .as_ref()
            .is_some_and(|remote| remote.job.is_some())
    }

    /// A navigation is under way; script tasks and resizes do not count.
    fn loading(&self) -> bool {
        self.remote.as_ref().is_some_and(|remote| {
            remote
                .job
                .as_ref()
                .is_some_and(|job| !matches!(job.action, Action::Script | Action::Resize))
        })
    }

    fn resume(&mut self, width: i32) {
        if let Some(remote) = &mut self.remote
            && remote.job.is_none()
            && remote.html.is_none()
        {
            remote.width = width;
            remote.start(Action::Resume, remote.url.clone(), None);
        }
    }

    fn resize_remote(&mut self, width: i32) -> bool {
        if let Some(remote) = &mut self.remote {
            remote.width = width;
            if remote.job.is_none()
                && let Some(html) = &remote.html
                && (!remote.scripting || remote.live.is_some())
            {
                remote.start_job(
                    Action::Resize,
                    remote.url.clone(),
                    Some(html.clone()),
                    remote.live.clone(),
                    Update::Layout,
                );
            }
            true
        } else {
            false
        }
    }

    /// The viewport height scripts see as `innerHeight`.
    fn set_viewport(&mut self, height: i32) {
        if let Some(remote) = &mut self.remote {
            remote.height = height.max(1);
        }
    }

    fn poll_remote(&mut self, page: &mut Page, visit: &mut Option<reqwest::Url>) -> bool {
        use std::sync::mpsc::TryRecvError;
        let Some(remote) = &mut self.remote else {
            return false;
        };
        let Some(job) = &remote.job else { return false };
        let result = match job.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => {
                Err("A tarefa de navegação foi interrompida.".into())
            }
        };
        let job = remote.job.take().expect("active job");
        match result {
            Ok(result) => {
                if std::env::var_os("APOLLO_JS_LOG").is_some() {
                    for error in &result.effects.errors {
                        eprintln!("[js] {error}");
                    }
                }
                remote.blocked.merge(result.script_blocked);
                if matches!(job.action, Action::Script) && result.failed && !result.scripting {
                    remote.timer_due = None;
                    remote.live = None;
                    remote.sockets.close_all();
                    self.message =
                        Some("JavaScript interrompido nesta página. Use F5 para reiniciar.".into());
                    return true;
                }
                if job.width != remote.width && result.page.is_some() {
                    remote.start_job(
                        job.action,
                        result.url,
                        Some(result.html),
                        result.live,
                        Update::Layout,
                    );
                    remote.scripting = result.scripting;
                    return true;
                }
                match job.action {
                    Action::Follow => {
                        remote.history.push((remote.url.clone(), self.scroll));
                        remote.future.clear();
                        self.scroll = 0;
                    }
                    Action::Back => {
                        if let Some((_, scroll)) = remote.history.pop() {
                            remote.future.push((remote.url.clone(), self.scroll));
                            self.scroll = scroll;
                        }
                    }
                    Action::Forward => {
                        if let Some((_, scroll)) = remote.future.pop() {
                            remote.history.push((remote.url.clone(), self.scroll));
                            self.scroll = scroll;
                        }
                    }
                    Action::Script | Action::Resize | Action::Reload | Action::Resume => {}
                }
                if matches!(job.action, Action::Follow | Action::Back | Action::Forward)
                    || (!remote.visited && matches!(job.action, Action::Resume | Action::Reload))
                {
                    *visit = Some(result.url.clone());
                    remote.visited = true;
                }
                if let Some(blocked) = result.blocked {
                    remote.blocked = blocked;
                    remote.blocked.merge(result.script_blocked);
                }
                let navigation = !matches!(job.action, Action::Resize | Action::Script);
                if navigation {
                    self.notice = None;
                    remote.sent_scroll = self.scroll;
                    remote.pending_input = None;
                    remote.pending_click = None;
                    remote.sockets.close_all();
                    remote.fetches = Fetches::default();
                }
                remote.url = result.url;
                remote.html = Some(result.html);
                remote.live = result.live;
                remote.scripting = result.scripting;
                // Pages that animate or poll get at most ten timer tasks a second.
                remote.timer_due = result
                    .timer_ms
                    .map(|ms| Instant::now() + Duration::from_millis(u64::from(ms.max(100))));
                let page_changed = result.page.is_some();
                if let Some(next) = result.page {
                    *page = next;
                }
                self.message = (result.scripting && result.failed)
                    .then(|| "JavaScript interrompido nesta página. Use F5 para reiniciar.".into());
                if navigation {
                    self.reset_focus();
                }
                let mut effects = result.effects;
                let quiet = !navigation
                    && !page_changed
                    && self.message.is_none()
                    && effects.scroll.is_none()
                    && effects.url.is_none();
                if let Some(y) = effects.scroll {
                    self.scroll = y;
                }
                if let Some(handle) = effects.focus.take() {
                    self.focus_field = Some(handle);
                }
                let remote = self.remote.as_mut().expect("network tab");
                let commands = std::mem::take(&mut effects.sockets);
                if !commands.is_empty() && remote.scripting {
                    let blocked = remote.sockets.apply(
                        commands,
                        &remote.session,
                        &remote.url,
                        remote.protect,
                    );
                    remote.blocked.merge(blocked);
                }
                if let Some(address) = effects.url
                    && let Ok(url) = remote.session.mode().parse(&address)
                    && url.origin() == remote.url.origin()
                {
                    remote.url = url;
                }
                let target = result.follow.or(effects.navigate);
                if effects.submit.is_none()
                    && target.is_none()
                    && remote.scripting
                    && !effects.requests.is_empty()
                {
                    let requests = std::mem::take(&mut effects.requests);
                    remote
                        .fetches
                        .start(&remote.session, &remote.url, requests, remote.protect);
                }
                if let Some(submission) = effects.submit {
                    match remote.session.mode().redirect(&remote.url, &submission.url) {
                        Ok(url) => {
                            let post = network::Post {
                                body: submission.body,
                                content_type: submission.content_type,
                                origin: Some(remote.url.origin().ascii_serialization()),
                            };
                            remote.start_post(Action::Follow, url, post);
                        }
                        Err(error) => self.message = Some(error),
                    }
                } else if let Some(href) = target {
                    match remote.session.mode().resolve_link(&remote.url, &href) {
                        Ok(url) => remote.start(Action::Follow, url, None),
                        Err(error) => self.message = Some(error),
                    }
                } else if let Some(delta) = effects.history {
                    let width = remote.width;
                    if delta < 0 {
                        self.back_at(width);
                    } else if delta > 0 {
                        self.forward_at(width);
                    }
                } else if let Some(pending) = remote.pending_input.take()
                    && remote.scripting
                    && let (Some(html), Some(live)) = (remote.html.clone(), remote.live.clone())
                {
                    remote.start_job(
                        Action::Script,
                        remote.url.clone(),
                        Some(html),
                        Some(live),
                        Update::Input {
                            handle: pending.handle,
                            value: pending.value,
                            change: pending.change,
                            enter: pending.enter,
                        },
                    );
                    return true;
                } else if let Some((x, y)) = remote.pending_click.take()
                    && remote.scripting
                    && let (Some(html), Some(live)) = (remote.html.clone(), remote.live.clone())
                {
                    remote.start_job(
                        Action::Script,
                        remote.url.clone(),
                        Some(html),
                        Some(live),
                        Update::Click { x, y },
                    );
                    return true;
                }
                // A script task that changed nothing on screen needs no redraw.
                if quiet {
                    return false;
                }
            }
            Err(error) => {
                if remote.scripting && matches!(job.action, Action::Script | Action::Resize) {
                    remote.live = None;
                    remote.sockets.close_all();
                    remote.timer_due = None;
                    self.message = Some(format!("{error} Use F5 para reiniciar."));
                } else {
                    self.message = Some(error);
                }
            }
        }
        true
    }

    fn focus_next(&mut self, page: &Page, viewport: i32, reverse: bool) {
        let targets = page.focus_order();
        if targets.is_empty() {
            self.focus = None;
            return;
        }
        let index = self
            .focus
            .and_then(|current| targets.iter().position(|(target, _)| *target == current));
        let index = index.map_or(if reverse { targets.len() - 1 } else { 0 }, |index| {
            if reverse {
                (index + targets.len() - 1) % targets.len()
            } else {
                (index + 1) % targets.len()
            }
        });
        let (focus, bounds) = targets[index];
        self.focus = Some(focus);
        if bounds.y < self.scroll || bounds.y + bounds.height > self.scroll + viewport {
            self.scroll = bounds.y;
        }
    }

    fn reset_focus(&mut self) {
        self.focus = None;
        self.form_values.clear();
    }

    fn click_script(&mut self, id: &str, width: i32) -> Result<(), String> {
        use apollo_engine::layout::forms::valid_script_id;
        let remote = self
            .remote
            .as_mut()
            .filter(|remote| remote.scripting)
            .ok_or("JavaScript está desligado nesta página.")?;
        if remote.job.is_some() || !valid_script_id(id) {
            return Err("Clique JavaScript indisponível.".into());
        }
        let input = remote.html.clone().ok_or("Página indisponível.")?;
        let live = remote
            .live
            .clone()
            .ok_or("A sessão JavaScript encerrou. Use F5 para reiniciar.")?;
        remote.width = width;
        remote.start_job(
            Action::Script,
            remote.url.clone(),
            Some(input),
            Some(live),
            Update::ClickId(id.to_owned()),
        );
        Ok(())
    }

    /// Sends a click at page coordinates to the page's scripts, which decide
    /// whether a link under it is followed. Returns false when the page has
    /// no running scripts, so the caller handles the click itself.
    fn click_live(&mut self, x: i32, y: i32, width: i32) -> bool {
        let Some(remote) = &mut self.remote else {
            return false;
        };
        if !remote.scripting {
            return false;
        }
        let (Some(input), Some(live)) = (remote.html.clone(), remote.live.clone()) else {
            return false;
        };
        remote.width = width;
        match &remote.job {
            None => remote.start_job(
                Action::Script,
                remote.url.clone(),
                Some(input),
                Some(live),
                Update::Click { x, y },
            ),
            // The page is busy with a script task: the click waits for it.
            Some(job) if matches!(job.action, Action::Script | Action::Resize) => {
                remote.pending_click = Some((x, y));
            }
            // A navigation is under way; the click was on the old page.
            Some(_) => {}
        }
        true
    }

    /// Clicks a DOM element by handle (e.g. keyboard Enter on a submit button).
    fn click_handle(&mut self, handle: u32, width: i32) {
        let Some(remote) = &mut self.remote else {
            return;
        };
        if !remote.scripting || remote.job.is_some() {
            return;
        }
        let (Some(input), Some(live)) = (remote.html.clone(), remote.live.clone()) else {
            return;
        };
        remote.width = width;
        remote.start_job(
            Action::Script,
            remote.url.clone(),
            Some(input),
            Some(live),
            Update::ClickHandle(handle),
        );
    }

    /// Sends text/password edits and `change`/`Enter` events to a scripted page.
    fn input_live(&mut self, handle: u32, value: String, change: bool, enter: bool, width: i32) {
        let Some(remote) = &mut self.remote else {
            return;
        };
        if !remote.scripting {
            return;
        }
        let (Some(input), Some(live)) = (remote.html.clone(), remote.live.clone()) else {
            return;
        };
        remote.width = width;
        match &remote.job {
            None => remote.start_job(
                Action::Script,
                remote.url.clone(),
                Some(input),
                Some(live),
                Update::Input {
                    handle,
                    value,
                    change,
                    enter,
                },
            ),
            Some(job) if matches!(job.action, Action::Script | Action::Resize) => {
                let (change, enter) = match &remote.pending_input {
                    Some(previous) if previous.handle == handle => {
                        (change || previous.change, enter || previous.enter)
                    }
                    _ => (change, enter),
                };
                remote.pending_input = Some(PendingInput {
                    handle,
                    value,
                    change,
                    enter,
                });
            }
            Some(_) => {}
        }
    }

    /// Tells the page's scripts where the user scrolled, at most a few
    /// times per second, so lazy loading and sticky headers react.
    fn sync_scroll(&mut self, width: i32) -> bool {
        let scroll = self.scroll;
        let Some(remote) = &mut self.remote else {
            return false;
        };
        if !remote.scripting
            || remote.job.is_some()
            || remote.sent_scroll == scroll
            || remote.scroll_sent_at.elapsed() < Duration::from_millis(150)
        {
            return false;
        }
        let (Some(input), Some(live)) = (remote.html.clone(), remote.live.clone()) else {
            return false;
        };
        remote.sent_scroll = scroll;
        remote.scroll_sent_at = Instant::now();
        remote.width = width;
        remote.start_job(
            Action::Script,
            remote.url.clone(),
            Some(input),
            Some(live),
            Update::Scroll(scroll),
        );
        true
    }

    fn timer_wait(&self) -> Option<u32> {
        let remote = self.remote.as_ref()?;
        if remote.job.is_some() {
            return None;
        }
        if remote.sockets.pending() || remote.fetches.pending() {
            return Some(0);
        }
        let due = remote.timer_due?;
        Some(
            due.saturating_duration_since(Instant::now())
                .as_nanos()
                .div_ceil(1_000_000) as u32,
        )
    }

    fn run_timer(&mut self, width: i32) -> bool {
        let Some(remote) = &mut self.remote else {
            return false;
        };
        if remote.job.is_some() {
            return false;
        }
        // Responses go first, then WebSocket events; timers wait.
        if remote.fetches.pending()
            && let (Some(input), Some(live)) = (remote.html.clone(), remote.live.clone())
        {
            let (responses, blocked) = remote.fetches.take();
            remote.blocked.merge(blocked);
            remote.width = width;
            remote.start_job(
                Action::Script,
                remote.url.clone(),
                Some(input),
                Some(live),
                Update::Network(responses),
            );
            return true;
        }
        if remote.sockets.pending()
            && let (Some(input), Some(live)) = (remote.html.clone(), remote.live.clone())
        {
            let events = remote.sockets.take_events();
            remote.width = width;
            remote.start_job(
                Action::Script,
                remote.url.clone(),
                Some(input),
                Some(live),
                Update::Sockets(events),
            );
            return true;
        }
        if remote.timer_due.is_none_or(|due| due > Instant::now()) {
            return false;
        }
        remote.timer_due = None;
        let (Some(input), Some(live)) = (remote.html.clone(), remote.live.clone()) else {
            return false;
        };
        remote.width = width;
        remote.start_job(
            Action::Script,
            remote.url.clone(),
            Some(input),
            Some(live),
            Update::Timer,
        );
        true
    }

    fn submit_form(&mut self, page: &Page, index: usize, width: i32) -> Result<(), String> {
        let Some(remote) = &self.remote else {
            return Err("Formulários usam o modo window-url.".into());
        };
        let control = page.controls.get(index).ok_or("Controle indisponível.")?;
        let form_index = control.form.ok_or("Formulário indisponível.")?;
        let form = page
            .forms
            .get(form_index)
            .ok_or("Formulário indisponível.")?;
        let mut url = remote.session.mode().resolve(&remote.url, &form.action)?;
        url.set_query(None);
        {
            let mut query = url.query_pairs_mut();
            for (id, field) in page.controls.iter().enumerate() {
                if field.form == Some(form_index)
                    && !field.name.is_empty()
                    && (field.kind.is_text() || id == index)
                {
                    let value = self.form_values.get(&id).unwrap_or(&field.value);
                    query.append_pair(&field.name, value);
                }
            }
        }
        self.visit(url.as_str(), width)
    }

    fn visit(&mut self, address: &str, width: i32) -> Result<(), String> {
        let remote = self.remote.as_mut().expect("network tab");
        let url = remote.session.mode().parse(address)?;
        if remote.job.is_some() {
            return Err("Aguarde a navegação em andamento.".into());
        }
        remote.width = width;
        let action = if remote.url == url {
            Action::Reload
        } else {
            Action::Follow
        };
        remote.start(action, url, None);
        Ok(())
    }

    fn follow_at(&mut self, href: &str, width: i32) -> bool {
        let Some(remote) = &mut self.remote else {
            return self.follow(href);
        };
        if remote.job.is_none() {
            match remote.session.mode().resolve_link(&remote.url, href) {
                Ok(url) => {
                    remote.width = width;
                    remote.start(Action::Follow, url, None);
                }
                Err(error) => self.message = Some(error),
            }
        }
        false
    }

    /// Pauses or resumes the shield for this tab and reloads the page.
    fn toggle_shield(&mut self, width: i32) {
        if let Some(remote) = &mut self.remote
            && remote.session.mode() == network::Mode::Public
            && remote.job.is_none()
        {
            remote.protect = !remote.protect;
            remote.width = width;
            remote.start(Action::Reload, remote.url.clone(), None);
        }
    }

    fn reload_at(&mut self, width: i32) -> bool {
        let Some(remote) = &mut self.remote else {
            return self.reload();
        };
        if remote.job.is_none() {
            remote.width = width;
            remote.start(Action::Reload, remote.url.clone(), None);
        }
        false
    }

    fn back_at(&mut self, width: i32) -> bool {
        let Some(remote) = &mut self.remote else {
            return self.back();
        };
        if remote.job.is_none()
            && let Some((url, _)) = remote.history.last()
        {
            remote.width = width;
            remote.start(Action::Back, url.clone(), None);
        }
        false
    }

    fn forward_at(&mut self, width: i32) -> bool {
        let Some(remote) = &mut self.remote else {
            return self.go_local(true);
        };
        if remote.job.is_none()
            && let Some((url, _)) = remote.future.last()
        {
            remote.width = width;
            remote.start(Action::Forward, url.clone(), None);
        }
        false
    }

    fn follow(&mut self, href: &str) -> bool {
        let path = (|| {
            if href.is_empty() || href.starts_with('/') || href.contains([':', '#', '?', '\\']) {
                return Err("Use um link relativo para um arquivo HTML local.".to_owned());
            }
            let path = self
                .path
                .parent()
                .expect("document directory")
                .join(href)
                .canonicalize()
                .map_err(|error| error.to_string())?;
            if !path.starts_with(&self.root)
                || !path
                    .extension()
                    .and_then(|value| value.to_str())
                    .is_some_and(|ext| {
                        ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm")
                    })
            {
                return Err("O link deve apontar para HTML na pasta inicial.".to_owned());
            }
            Ok(path)
        })();
        let result = path.and_then(|path| self.in_root(&path).map(|nodes| (path, nodes)));
        match result {
            Ok((path, nodes)) => {
                let previous = std::mem::replace(&mut self.path, path);
                self.history.push((previous, self.scroll));
                self.future.clear();
                self.reset_focus();
                self.nodes = nodes;
                self.scroll = 0;
                self.message = None;
                true
            }
            Err(error) => {
                self.message = Some(error);
                false
            }
        }
    }

    fn reload(&mut self) -> bool {
        match self.in_root(&self.path) {
            Ok(nodes) => {
                self.nodes = nodes;
                self.reset_focus();
                self.message = None;
                true
            }
            Err(error) => {
                self.message = Some(error);
                false
            }
        }
    }

    fn back(&mut self) -> bool {
        self.go_local(false)
    }

    fn in_root(&self, path: &Path) -> Result<Vec<Node>, String> {
        document_in_root(&self.root, path)
    }

    fn go_local(&mut self, forward: bool) -> bool {
        let root = &self.root;
        let (from, to) = if forward {
            (&mut self.future, &mut self.history)
        } else {
            (&mut self.history, &mut self.future)
        };
        let Some((path, scroll)) = from.last() else {
            return false;
        };
        let scroll = *scroll;
        match document_in_root(root, path) {
            Ok(nodes) => {
                let (path, _) = from.pop().expect("history entry");
                let previous = std::mem::replace(&mut self.path, path);
                to.push((previous, self.scroll));
                self.nodes = nodes;
                self.scroll = scroll;
                self.reset_focus();
                self.message = None;
                true
            }
            Err(error) => {
                self.message = Some(error);
                false
            }
        }
    }
}

/// Sites where JavaScript runs, per workspace. Local `window-js` sessions
/// run it everywhere; on the public Web it starts on by default and Ctrl+J
/// disables or reenables it per host; `window-url` starts off.
#[derive(Default)]
pub(super) struct Sites {
    default_on: bool,
    locked: bool,
    /// Exceptions to `default_on`: disabled hosts when `default_on` is true,
    /// enabled hosts when `default_on` is false.
    exceptions: std::sync::RwLock<std::collections::BTreeSet<String>>,
}

impl Sites {
    pub(super) fn everywhere() -> Self {
        Self {
            default_on: true,
            locked: true,
            exceptions: Default::default(),
        }
    }

    pub(super) fn except(disabled: impl IntoIterator<Item = String>) -> Self {
        Self {
            default_on: true,
            locked: false,
            exceptions: std::sync::RwLock::new(disabled.into_iter().collect()),
        }
    }

    pub(super) fn listed(hosts: impl IntoIterator<Item = String>) -> Self {
        Self {
            default_on: false,
            locked: false,
            exceptions: std::sync::RwLock::new(hosts.into_iter().collect()),
        }
    }

    pub(super) fn enabled(&self, url: &reqwest::Url) -> bool {
        if self.locked {
            return true;
        }
        let listed = url.host_str().is_some_and(|host| {
            self.exceptions
                .read()
                .is_ok_and(|hosts| hosts.contains(host))
        });
        if self.default_on { !listed } else { listed }
    }

    pub(super) fn set(&self, host: &str, enabled: bool) {
        if self.locked {
            return;
        }
        if let Ok(mut hosts) = self.exceptions.write() {
            if enabled != self.default_on {
                hosts.insert(host.to_owned());
            } else {
                hosts.remove(host);
            }
        }
    }

    pub(super) fn is_everywhere(&self) -> bool {
        self.locked
    }

    pub(super) fn is_default_on(&self) -> bool {
        self.default_on
    }
}

struct PendingInput {
    handle: u32,
    value: String,
    change: bool,
    enter: bool,
}

/// Requests a page's scripts made, each on its own thread. A response waits
/// in the queue until the page's next task, so one slow request never holds
/// back the others.
#[derive(Default)]
struct Fetches {
    queue: std::sync::Arc<std::sync::Mutex<Vec<crate::javascript::NetResponse>>>,
    blocked: std::sync::Arc<std::sync::Mutex<network::Blocked>>,
}

impl Fetches {
    fn start(
        &self,
        session: &std::sync::Arc<network::Session>,
        origin: &reqwest::Url,
        requests: Vec<crate::javascript::NetRequest>,
        protect: bool,
    ) {
        for request in requests {
            let (queue, blocked) = (self.queue.clone(), self.blocked.clone());
            let (session, origin) = (session.clone(), origin.clone());
            std::thread::spawn(move || {
                let mut count = network::Blocked::default();
                let response = session.script_request(&origin, &request, protect, &mut count);
                if let Ok(mut queue) = queue.lock() {
                    queue.push(response);
                }
                if let Ok(mut blocked) = blocked.lock() {
                    blocked.merge(count);
                }
            });
        }
    }

    fn pending(&self) -> bool {
        self.queue.lock().is_ok_and(|queue| !queue.is_empty())
    }

    fn take(&self) -> (Vec<crate::javascript::NetResponse>, network::Blocked) {
        let responses = self
            .queue
            .lock()
            .map(|mut queue| std::mem::take(&mut *queue))
            .unwrap_or_default();
        let blocked = self
            .blocked
            .lock()
            .map(|mut blocked| std::mem::take(&mut *blocked))
            .unwrap_or_default();
        (responses, blocked)
    }
}

struct Remote {
    url: reqwest::Url,
    renderer: std::sync::Arc<Renderer>,
    session: std::sync::Arc<network::Session>,
    javascript: std::sync::Arc<Sites>,
    /// Whether the page shown runs scripts.
    scripting: bool,
    live: Option<LiveSession>,
    timer_due: Option<Instant>,
    html: Option<std::sync::Arc<RenderInput>>,
    visited: bool,
    history: Vec<(reqwest::Url, i32)>,
    future: Vec<(reqwest::Url, i32)>,
    job: Option<Job>,
    width: i32,
    height: i32,
    /// The scroll position scripts last heard about.
    sent_scroll: i32,
    scroll_sent_at: Instant,
    /// An input update that arrived while a script task ran; flushed before
    /// any pending click so submit buttons see the latest field value.
    pending_input: Option<PendingInput>,
    /// A click that arrived while a script task ran; it goes to the page
    /// as soon as that task ends.
    pending_click: Option<(i32, i32)>,
    /// Ad and tracker blocking for this tab. F12 pauses it until reenabled.
    protect: bool,
    blocked: network::Blocked,
    /// The page's WebSockets, closed when it goes away.
    sockets: network::sockets::Hub,
    /// Script requests in flight and their responses; replaced on navigation.
    fetches: Fetches,
}

#[derive(Clone, Copy)]
enum Action {
    Follow,
    Back,
    Forward,
    Reload,
    Resume,
    Resize,
    Script,
}

struct Job {
    receiver: std::sync::mpsc::Receiver<Result<Rendered, String>>,
    action: Action,
    width: i32,
}

type LiveSession = std::sync::Arc<LiveRenderer>;

struct Rendered {
    blocked: Option<network::Blocked>,
    /// Requests from scripts the shield refused.
    script_blocked: network::Blocked,
    url: reqwest::Url,
    html: std::sync::Arc<RenderInput>,
    /// `None` when scripts ran without changing the page.
    page: Option<Page>,
    live: Option<LiveSession>,
    scripting: bool,
    failed: bool,
    timer_ms: Option<u32>,
    effects: crate::javascript::Effects,
    follow: Option<String>,
}

#[cfg(test)]
impl Rendered {
    fn plain(url: reqwest::Url, html: std::sync::Arc<RenderInput>, page: Page) -> Self {
        Self {
            blocked: None,
            script_blocked: network::Blocked::default(),
            url,
            html,
            page: Some(page),
            live: None,
            scripting: false,
            failed: false,
            timer_ms: None,
            effects: crate::javascript::Effects::default(),
            follow: None,
        }
    }
}

impl Remote {
    fn start(
        &mut self,
        action: Action,
        url: reqwest::Url,
        html: Option<std::sync::Arc<RenderInput>>,
    ) {
        self.spawn_job(action, url, None, html, None, Update::Layout);
    }

    fn start_post(&mut self, action: Action, url: reqwest::Url, post: network::Post) {
        self.spawn_job(action, url, Some(post), None, None, Update::Layout);
    }

    fn start_job(
        &mut self,
        action: Action,
        url: reqwest::Url,
        html: Option<std::sync::Arc<RenderInput>>,
        live: Option<LiveSession>,
        update: Update,
    ) {
        self.spawn_job(action, url, None, html, live, update);
    }

    fn spawn_job(
        &mut self,
        action: Action,
        url: reqwest::Url,
        post: Option<network::Post>,
        html: Option<std::sync::Arc<RenderInput>>,
        live: Option<LiveSession>,
        update: Update,
    ) {
        let renderer = self.renderer.clone();
        let session = self.session.clone();
        let javascript = self.javascript.clone();
        let existing_scripting = self.scripting;
        let protect = self.protect;
        let width = self.width;
        let height = self.height;
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = (|| {
                let mut blocked = None;
                let (url, html, scripting) = match html {
                    Some(html) => (url, html, existing_scripting),
                    None => {
                        renderer.probe()?;
                        let (url, html) =
                            session.fetch_with_post(url, post, matches!(action, Action::Reload))?;
                        let scripting = javascript.enabled(&url);
                        let discovery = renderer.discover(&html, scripting)?;
                        let hidden = if protect {
                            session.hidden_selectors(&url, &discovery.classes, &discovery.ids)
                        } else {
                            Vec::new()
                        };
                        let (fetched, count) =
                            subresources::fetch(&session, &url, discovery.resources, protect);
                        blocked = Some(count);
                        let mut input = RenderInput {
                            html,
                            fetched,
                            script_base: scripting.then(|| url.to_string()),
                            hidden,
                        };
                        if scripting {
                            subresources::fetch_module_graph(&session, &renderer, &url, &mut input);
                        }
                        (url, std::sync::Arc::new(input), scripting)
                    }
                };
                let script_blocked = network::Blocked::default();
                let (live, mut frame) = if let Some(live) = live {
                    let frame = live.draw(width, height, update)?;
                    (Some(live), frame)
                } else if scripting {
                    let (cookies, storage) = session.script_data(&url);
                    let config = crate::javascript::Config {
                        width,
                        height,
                        cookies,
                        storage,
                        probe: std::env::var("APOLLO_JS_PROBE").ok(),
                    };
                    let (worker, frame) =
                        renderer.open_javascript(html.clone(), config, width, height)?;
                    (Some(std::sync::Arc::new(worker)), frame)
                } else {
                    let frame = Frame {
                        page: Some(renderer.render(&html, width)?),
                        ..Frame::default()
                    };
                    (None, frame)
                };
                let mut effects = std::mem::take(&mut frame.effects);
                // Requests the scripts made go out after this frame, on
                // their own; the page shows without waiting for them.
                // Cookies and storage scripts wrote are saved first.
                if live.is_some() {
                    session.store_script_data(&url, &effects.cookies, &effects.storage);
                    effects.cookies.clear();
                    effects.storage.clear();
                }
                Ok(Rendered {
                    blocked,
                    script_blocked,
                    url,
                    html,
                    page: frame.page,
                    scripting: live.is_some() && !frame.failed,
                    live,
                    failed: frame.failed,
                    timer_ms: frame.timer_ms,
                    effects,
                    follow: frame.follow,
                })
            })();
            let _ = sender.send(result);
        });
        self.job = Some(Job {
            receiver,
            action,
            width,
        });
    }
}

/// Text measurement for a long-lived renderer: one font context for the
/// whole process, shared by every layout of its document.
pub(crate) struct WorkerFonts {
    fonts: Fonts<'static>,
    /// Word widths measured in earlier layouts of the document: scripts
    /// change a few nodes at a time, and most words are measured again.
    widths: HashMap<(String, u16, Face), i32>,
}

/// Measured words kept per document before the cache starts over.
const MAX_CACHED_WIDTHS: usize = 200_000;

impl WorkerFonts {
    pub(crate) fn new() -> Result<Self, String> {
        let ttf: &'static Sdl2TtfContext = Box::leak(Box::new(
            sdl2::ttf::init().map_err(|error| error.to_string())?,
        ));
        Ok(Self {
            fonts: Fonts::new(ttf, FontPaths::sandbox()),
            widths: HashMap::new(),
        })
    }

    pub(crate) fn layout(
        &mut self,
        nodes: &[Node],
        assets: Assets,
        width: i32,
    ) -> Result<Page, String> {
        if self.widths.len() > MAX_CACHED_WIDTHS {
            self.widths.clear();
        }
        let (fonts, widths) = (&mut self.fonts, &mut self.widths);
        let mut error = None;
        let page = layout_with_assets(nodes, assets, width, |word, size, face| {
            if let Some(width) = widths.get(&(word.to_owned(), size, face)) {
                return *width;
            }
            match fonts.styled(size, face).and_then(|font| {
                font.size_of(word)
                    .map(|(width, _)| width as i32)
                    .map_err(|error| error.to_string())
            }) {
                Ok(width) => {
                    widths.insert((word.to_owned(), size, face), width);
                    width
                }
                Err(cause) => {
                    error = Some(cause);
                    0
                }
            }
        });
        error.map_or(Ok(page), Err)
    }
}

pub(super) fn render_worker(nodes: &[Node], assets: Assets, width: i32) -> Result<Page, String> {
    let ttf = sdl2::ttf::init().map_err(|error| error.to_string())?;
    let mut fonts = Fonts::new(&ttf, FontPaths::sandbox());
    layout_with_fonts(nodes, assets, &mut fonts, width)
}

fn layout_with_fonts(
    nodes: &[Node],
    assets: Assets,
    fonts: &mut Fonts<'_>,
    width: i32,
) -> Result<Page, String> {
    let mut error = None;
    let page = layout_with_assets(nodes, assets, width, |word, size, face| {
        match fonts.styled(size, face).and_then(|font| {
            font.size_of(word)
                .map(|(width, _)| width as i32)
                .map_err(|error| error.to_string())
        }) {
            Ok(width) => width,
            Err(cause) => {
                error = Some(cause);
                0
            }
        }
    });
    error.map_or(Ok(page), Err)
}

fn document_in_root(root: &Path, path: &Path) -> Result<Vec<Node>, String> {
    let canonical = path.canonicalize().map_err(|error| error.to_string())?;
    if !canonical.starts_with(root) {
        return Err("A página deve permanecer na pasta local inicial.".into());
    }
    document(&canonical)
}

fn document(path: &Path) -> Result<Vec<Node>, String> {
    let input = super::read_html(path).map_err(|error| error.to_string())?;
    parse(&input).map_err(|error| error.to_string())
}

struct Fonts<'a> {
    context: &'a Sdl2TtfContext,
    paths: FontPaths,
    loaded: HashMap<(u16, Face), Font<'a, 'static>>,
}

impl<'a> Fonts<'a> {
    fn new(context: &'a Sdl2TtfContext, paths: FontPaths) -> Self {
        Self {
            context,
            paths,
            loaded: HashMap::new(),
        }
    }

    fn get(&mut self, size: u16) -> Result<&Font<'a, 'static>, String> {
        self.styled(size, Face::default())
    }

    /// Bold and italic use SDL_ttf's synthetic styles on the regular file of
    /// each family, so the sandbox needs only three fonts mounted.
    fn styled(&mut self, size: u16, face: Face) -> Result<&Font<'a, 'static>, String> {
        Ok(match self.loaded.entry((size, face)) {
            Entry::Occupied(slot) => slot.into_mut(),
            Entry::Vacant(slot) => {
                let mut font = self.context.load_font(self.paths.get(face.family), size)?;
                let mut style = sdl2::ttf::FontStyle::NORMAL;
                if face.bold {
                    style |= sdl2::ttf::FontStyle::BOLD;
                }
                if face.italic {
                    style |= sdl2::ttf::FontStyle::ITALIC;
                }
                font.set_style(style);
                slot.insert(font)
            }
        })
    }
}

/// Font files for the generic families. Only sans is required; pages asking
/// for serif or monospace fall back to it when those are not installed.
#[derive(Clone, Debug)]
pub struct FontPaths {
    pub sans: PathBuf,
    pub serif: Option<PathBuf>,
    pub mono: Option<PathBuf>,
}

impl FontPaths {
    pub fn system() -> Result<Self, String> {
        let find = |names: &[&str]| {
            names
                .iter()
                .flat_map(|name| {
                    [
                        "/usr/share/fonts/TTF",
                        "/usr/share/fonts/truetype/dejavu",
                        "/usr/share/fonts/liberation",
                        "/usr/share/fonts/truetype/liberation",
                    ]
                    .map(|directory| Path::new(directory).join(name))
                })
                .find(|path| path.is_file())
        };
        Ok(Self {
            sans: font_path()?,
            serif: find(&["DejaVuSerif.ttf", "LiberationSerif-Regular.ttf"]),
            mono: find(&["DejaVuSansMono.ttf", "LiberationMono-Regular.ttf"]),
        })
    }

    /// One file for every family, as tests use.
    #[cfg(test)]
    pub fn sans_only(sans: PathBuf) -> Self {
        Self {
            sans,
            serif: None,
            mono: None,
        }
    }

    /// The paths the renderer sandbox mounts the files at.
    fn sandbox() -> Self {
        let mounted = |path: &str| Some(PathBuf::from(path)).filter(|path| path.is_file());
        Self {
            sans: PathBuf::from("/font.ttf"),
            serif: mounted("/serif.ttf"),
            mono: mounted("/mono.ttf"),
        }
    }

    fn get(&self, family: Family) -> &Path {
        match family {
            Family::Serif => self.serif.as_deref(),
            Family::Mono => self.mono.as_deref(),
            Family::Sans => None,
        }
        .unwrap_or(&self.sans)
    }
}

pub(super) fn font_path() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("APOLLO_FONT") {
        return Ok(path.into());
    }
    [
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|path| path.is_file())
    .ok_or_else(|| "Instale DejaVu Sans ou configure APOLLO_FONT.".to_owned())
}

fn draw(
    canvas: &mut Canvas<Window>,
    fonts: &mut Fonts<'_>,
    page: &Page,
    browser: &Browser,
    address: &AddressBar,
    width: u32,
    viewport: u32,
) -> Result<(), String> {
    canvas.set_draw_color(SdlColor::RGB(255, 255, 255));
    canvas.clear();
    canvas.set_clip_rect(Rect::new(0, BAR_HEIGHT, width, viewport));
    paint(canvas, fonts, page, browser, address, viewport as i32)?;
    canvas.set_clip_rect(None);

    canvas.set_draw_color(SdlColor::RGB(235, 240, 246));
    canvas.fill_rect(Rect::new(0, 0, width, BAR_HEIGHT as u32))?;
    Ok(())
}

fn paint(
    canvas: &mut Canvas<Window>,
    fonts: &mut Fonts<'_>,
    page: &Page,
    browser: &Browser,
    address: &AddressBar,
    viewport: i32,
) -> Result<(), String> {
    // Fixed elements stay put while the page scrolls and paint over it.
    let mut pinned = vec![
        false;
        if page.fixed.is_empty() {
            0
        } else {
            page.commands.len()
        }
    ];
    for &(start, end) in &page.fixed {
        for flag in pinned.iter_mut().take(end).skip(start) {
            *flag = true;
        }
    }
    // Layout already put commands in stacking order; fixed ones only
    // ignore the scroll.
    let order = (0..page.commands.len()).map(|index| {
        let fixed = pinned.get(index).copied().unwrap_or(false);
        (index, if fixed { 0 } else { browser.scroll })
    });
    for (index, scroll) in order {
        let command = &page.commands[index];
        let bounds = match command {
            Paint::Fill(bounds, _)
            | Paint::Text { bounds, .. }
            | Paint::Image { bounds, .. }
            | Paint::Control { bounds, .. } => bounds,
        };
        let y = bounds.y - scroll;
        if y >= viewport || y + bounds.height <= 0 || bounds.width == 0 {
            continue;
        }
        let y = y + BAR_HEIGHT;
        // `opacity` and translucent backgrounds.
        let alpha = page.alpha.get(index).copied().unwrap_or(255);
        if alpha == 0 {
            continue;
        }
        match command {
            Paint::Fill(_, color) => {
                let Color(red, green, blue) = *color;
                canvas.set_blend_mode(sdl2::render::BlendMode::Blend);
                canvas.set_draw_color(SdlColor::RGBA(red, green, blue, alpha));
                canvas.fill_rect(Rect::new(
                    bounds.x,
                    y,
                    bounds.width as u32,
                    bounds.height as u32,
                ))?;
                canvas.set_blend_mode(sdl2::render::BlendMode::None);
            }
            Paint::Control { control, .. } => {
                let field = &page.controls[*control];
                let rect = Rect::new(bounds.x, y, bounds.width as u32, bounds.height as u32);
                canvas.set_draw_color(if field.kind.is_text() {
                    SdlColor::RGB(255, 255, 255)
                } else {
                    SdlColor::RGB(237, 242, 249)
                });
                canvas.fill_rect(rect)?;
                canvas.set_draw_color(SdlColor::RGB(55, 75, 118));
                canvas.draw_rect(rect)?;
                let editing = address.field_value(*control, field.handle);
                if editing.is_some() {
                    // Focus ring for the field being typed into.
                    canvas.set_draw_color(SdlColor::RGB(30, 90, 200));
                    canvas.draw_rect(Rect::new(
                        bounds.x - 1,
                        y - 1,
                        bounds.width as u32 + 2,
                        bounds.height as u32 + 2,
                    ))?;
                }
                let raw = editing
                    .or_else(|| browser.form_values.get(control).map(String::as_str))
                    .unwrap_or(&field.value);
                let masked;
                let (shown, placeholder) = if field.kind.is_text() {
                    if raw.is_empty() {
                        (field.label.as_str(), true)
                    } else if field.kind == ControlKind::Password {
                        masked = "•".repeat(raw.chars().count());
                        (masked.as_str(), false)
                    } else {
                        (raw, false)
                    }
                } else {
                    (field.label.as_str(), false)
                };
                // While typing, the end of the text stays in view.
                let room = (bounds.width / 9 - 1).max(0) as usize;
                let count = shown.chars().count();
                let label: String = if editing.is_some() && !placeholder && count > room {
                    shown.chars().skip(count - room).collect()
                } else {
                    shown.chars().take(room).collect()
                };
                if editing.is_some() {
                    let offset = if placeholder || label.is_empty() {
                        0
                    } else {
                        fonts
                            .get(14)?
                            .size_of(&label)
                            .map_err(|error| error.to_string())?
                            .0 as i32
                    };
                    canvas.set_draw_color(SdlColor::RGB(28, 33, 39));
                    canvas.fill_rect(Rect::new(
                        bounds.x + 5 + offset,
                        y + ((bounds.height - 18) / 2).max(2),
                        1,
                        18,
                    ))?;
                }
                if !label.is_empty() {
                    text(
                        canvas,
                        fonts.get(14)?,
                        &label,
                        if placeholder {
                            Color(110, 120, 134)
                        } else {
                            Color(28, 33, 39)
                        },
                        bounds.x + 5,
                        y + ((bounds.height - 16) / 2).max(2),
                    )?;
                }
            }
            Paint::Image { bitmap, tint, .. } => {
                let bitmap = &page.images[*bitmap];
                // A CSS mask: the color shows where the image is opaque.
                let tinted;
                let rgba = match tint {
                    Some(Color(red, green, blue)) => {
                        tinted = bitmap
                            .rgba
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .flat_map(|pixel| [*red, *green, *blue, pixel[3]])
                            .collect::<Vec<u8>>();
                        &tinted
                    }
                    None => &bitmap.rgba,
                };
                let creator = canvas.texture_creator();
                let mut texture = creator
                    .create_texture_streaming(
                        sdl2::pixels::PixelFormatEnum::RGBA32,
                        bitmap.width,
                        bitmap.height,
                    )
                    .map_err(|error| error.to_string())?;
                texture.set_blend_mode(sdl2::render::BlendMode::Blend);
                texture.set_alpha_mod(alpha);
                texture
                    .update(None, rgba, bitmap.width as usize * 4)
                    .map_err(|error| error.to_string())?;
                canvas.copy(
                    &texture,
                    None,
                    Rect::new(bounds.x, y, bounds.width as u32, bounds.height as u32),
                )?;
            }
            Paint::Text {
                value,
                size,
                color,
                underline,
                bold,
                italic,
                family,
                ..
            } => {
                let face = Face {
                    bold: *bold,
                    italic: *italic,
                    family: *family,
                };
                let height = faded_text(
                    canvas,
                    fonts.styled(*size, face)?,
                    value,
                    *color,
                    alpha,
                    bounds.x,
                    y,
                )?;
                if *underline {
                    canvas.set_draw_color(sdl_color(*color));
                    canvas.draw_line(
                        (bounds.x, y + height),
                        (bounds.x + bounds.width - 1, y + height),
                    )?;
                }
            }
        }
    }
    if let Some(focus) = browser.focus
        && let Some((_, bounds)) = page
            .focus_order()
            .into_iter()
            .find(|(target, _)| *target == focus)
    {
        canvas.set_draw_color(SdlColor::RGB(26, 81, 167));
        canvas.draw_rect(Rect::new(
            bounds.x,
            bounds.y - browser.scroll + BAR_HEIGHT,
            bounds.width as u32,
            bounds.height as u32,
        ))?;
    }
    Ok(())
}

fn text(
    canvas: &mut Canvas<Window>,
    font: &Font<'_, '_>,
    value: &str,
    color: Color,
    x: i32,
    y: i32,
) -> Result<i32, String> {
    faded_text(canvas, font, value, color, 255, x, y)
}

fn faded_text(
    canvas: &mut Canvas<Window>,
    font: &Font<'_, '_>,
    value: &str,
    color: Color,
    alpha: u8,
    x: i32,
    y: i32,
) -> Result<i32, String> {
    let surface = font
        .render(value)
        .blended(sdl_color(color))
        .map_err(|error| error.to_string())?;
    let textures = canvas.texture_creator();
    let mut texture = textures
        .create_texture_from_surface(&surface)
        .map_err(|error| error.to_string())?;
    if alpha < 255 {
        texture.set_alpha_mod(alpha);
    }
    canvas.copy(
        &texture,
        None,
        Rect::new(x, y, surface.width(), surface.height()),
    )?;
    Ok(surface.height() as i32)
}

fn sdl_color(Color(red, green, blue): Color) -> SdlColor {
    SdlColor::RGB(red, green, blue)
}

#[cfg(test)]
mod tests {
    use super::*;
    use apollo_engine::layout::layout;
    use sdl2::pixels::PixelFormatEnum;

    #[test]
    fn remote_failure_keeps_current_page_and_allows_the_next_result() -> Result<(), String> {
        let url = network::Mode::Loopback.parse("http://127.0.0.1:8080/")?;
        let next = network::Mode::Loopback.resolve(&url, "/next")?;
        let mut browser = Browser::remote(
            url.clone(),
            std::sync::Arc::new(Renderer::new(&FontPaths::sans_only(
                std::env::current_exe().unwrap(),
            ))?),
            std::sync::Arc::new(network::Session::new(None, 0, 0)?),
            std::sync::Arc::new(Sites::default()),
        );
        let remote = browser.remote.as_mut().unwrap();
        remote.width = 320;
        let mut page = layout(&parse("<p>primeira</p>").unwrap(), 320, |_, _| 12);
        let (sender, receiver) = std::sync::mpsc::channel();
        remote.job = Some(Job {
            receiver,
            action: Action::Follow,
            width: 320,
        });
        sender.send(Err("Falha do renderizador".into())).unwrap();
        let mut visit = None;
        assert!(browser.poll_remote(&mut page, &mut visit));
        assert_eq!(visit, None);
        assert!(!browser.pending());
        assert_eq!(browser.message.as_deref(), Some("Falha do renderizador"));
        assert_eq!(browser.remote.as_ref().unwrap().url, url);
        assert!(matches!(&page.commands[0], Paint::Text { value, .. } if value == "primeira"));

        let (sender, receiver) = std::sync::mpsc::channel();
        browser.remote.as_mut().unwrap().job = Some(Job {
            receiver,
            action: Action::Follow,
            width: 320,
        });
        let html = "<p>segunda</p>".to_owned();
        let next_page = layout(&parse(&html).unwrap(), 320, |_, _| 12);
        sender
            .send(Ok(Rendered::plain(
                next.clone(),
                std::sync::Arc::new(RenderInput::new(html)),
                next_page,
            )))
            .unwrap();
        assert!(browser.poll_remote(&mut page, &mut visit));
        assert_eq!(visit.as_ref(), Some(&next));
        assert!(browser.message.is_none());
        assert_eq!(browser.remote.as_ref().unwrap().url, next);
        assert!(matches!(&page.commands[0], Paint::Text { value, .. } if value == "segunda"));
        Ok(())
    }

    #[test]
    fn rasterizes_css_and_follows_local_link_with_back_navigation() -> Result<(), String> {
        sdl2::hint::set("SDL_VIDEODRIVER", "dummy");
        let sdl = sdl2::init()?;
        let video = sdl.video()?;
        let ttf = sdl2::ttf::init().map_err(|error| error.to_string())?;
        let mut fonts = Fonts::new(&ttf, FontPaths::system()?);
        let window = video
            .window("Apollo raster test", 320, 160)
            .hidden()
            .build()
            .map_err(|error| error.to_string())?;
        let mut canvas = window
            .into_canvas()
            .software()
            .build()
            .map_err(|error| error.to_string())?;
        let remote = Browser::remote(
            network::Mode::Loopback.parse("http://127.0.0.1:8080/")?,
            std::sync::Arc::new(Renderer::new(&fonts.paths)?),
            std::sync::Arc::new(network::Session::new(None, 0, 0)?),
            std::sync::Arc::new(Sites::default()),
        );
        let blank = remote.page(&mut fonts, 320)?;
        let address = AddressBar::default();
        draw(&mut canvas, &mut fonts, &blank, &remote, &address, 320, 126)?;

        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures/pagina-estilizada.html");
        let mut browser = Browser::open(&fixture)?;
        let page = browser.page(&mut fonts, 320)?;
        let viewport = 160 - BAR_HEIGHT as u32;
        assert!(page.height > viewport as i32);

        draw(
            &mut canvas,
            &mut fonts,
            &page,
            &browser,
            &address,
            320,
            viewport,
        )?;
        let pixel = |canvas: &Canvas<Window>, x, y| {
            canvas.read_pixels(Rect::new(x, y, 1, 1), PixelFormatEnum::RGB24)
        };
        assert_eq!(pixel(&canvas, 0, 0)?, [235, 240, 246]);
        assert_eq!(pixel(&canvas, 0, BAR_HEIGHT)?, [238, 243, 248]);
        assert_eq!(pixel(&canvas, 25, BAR_HEIGHT + 24)?, [255, 255, 255]);

        let link = page
            .commands
            .iter()
            .find_map(|command| match command {
                Paint::Text {
                    bounds,
                    link: Some(_),
                    ..
                } => page.link_at(bounds.x, bounds.y),
                _ => None,
            })
            .expect("fixture link");
        browser.scroll = 40;
        assert!(browser.follow(link));
        assert_eq!(browser.scroll, 0);
        let second_page = browser.page(&mut fonts, 320)?;
        draw(
            &mut canvas,
            &mut fonts,
            &second_page,
            &browser,
            &address,
            320,
            viewport,
        )?;
        assert_eq!(pixel(&canvas, 0, BAR_HEIGHT)?, [212, 232, 220]);
        assert!(!browser.follow("https://example.com/"));
        assert!(browser.path.ends_with("segunda-pagina.html"));
        assert!(browser.back());
        assert!(browser.path.ends_with("pagina-estilizada.html"));
        assert_eq!(browser.scroll, 40);
        Ok(())
    }
}
