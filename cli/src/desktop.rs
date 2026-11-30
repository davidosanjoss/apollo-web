mod address;
mod workspaces;

use crate::{network, worker::Renderer};
use address::AddressBar;
use apollo_engine::{
    Node,
    layout::{Color, Page, Paint, layout},
    parse,
};
use sdl2::{
    event::Event,
    keyboard::Keycode,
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
};
use workspaces::{Tab, Workspaces};

const BAR_HEIGHT: i32 = 34;
const WINDOW_TITLE: &str = "Apollo Rust";

pub fn run(path: &Path) -> Result<(), String> {
    run_browser(Browser::open(path)?, None)
}

pub fn run_url(address: &str) -> Result<(), String> {
    let url = network::parse(address)?;
    let workspaces = Workspaces::new(url.clone(), Renderer::new(&font_path()?)?)?;
    let initial = workspaces.browser(url, 0);
    run_browser(initial, Some(workspaces))
}

fn run_browser(browser: Browser, mut workspaces: Option<Workspaces>) -> Result<(), String> {
    let sdl = sdl2::init()?;
    let video = sdl.video()?;
    let ttf = sdl2::ttf::init().map_err(|error| error.to_string())?;
    let mut fonts = Fonts {
        context: &ttf,
        path: font_path()?,
        loaded: HashMap::new(),
    };
    let window = video
        .window(WINDOW_TITLE, 900, 650)
        .position_centered()
        .resizable()
        .build()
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
    let mut last_sample = std::time::Instant::now();
    loop {
        let (width, height) = canvas.output_size()?;
        let viewport = (height as i32 - BAR_HEIGHT).max(1);
        let mut changed = false;
        for tab in &mut tabs {
            changed |= tab.poll();
        }
        if let Some(workspaces) = &mut workspaces
            && (changed || last_sample.elapsed().as_secs() >= 1)
        {
            changed |= workspaces.enforce(&mut tabs, active);
            last_sample = std::time::Instant::now();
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
                address.draw(&mut canvas, &mut fonts, width)?;
            }
            canvas.present();
            redraw = false;
        }

        let event = if workspaces.is_some() {
            let interval = if tabs.iter().any(|tab| tab.browser.pending()) {
                33
            } else {
                250
            };
            let Some(event) = events.wait_event_timeout(interval) else {
                continue;
            };
            event
        } else {
            events.wait_event()
        };
        if workspaces.is_some()
            && address.handle(&event, &mut tabs[active].browser, &video, width as i32)
        {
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
                keycode: Some(Keycode::F5),
                ..
            } => {
                if browser.reload_at(width as i32) {
                    *page = browser.page(&mut fonts, width as i32)?;
                }
            }
            Event::KeyDown {
                keycode: Some(Keycode::BACKSPACE),
                ..
            }
            | Event::MouseButtonUp {
                mouse_btn: MouseButton::Left,
                x: 0..=73,
                y: 0..=33,
                ..
            } => {
                if browser.back_at(width as i32) {
                    *page = browser.page(&mut fonts, width as i32)?;
                }
            }
            Event::MouseButtonUp {
                mouse_btn: MouseButton::Left,
                x,
                y,
                ..
            } if y >= BAR_HEIGHT => {
                if let Some(href) = page.link_at(x, y - BAR_HEIGHT + browser.scroll)
                    && browser.follow_at(href, width as i32)
                {
                    *page = browser.page(&mut fonts, width as i32)?;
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
    scroll: i32,
    message: Option<String>,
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
            scroll: 0,
            message: None,
            remote: None,
        })
    }

    fn page(&self, fonts: &mut Fonts<'_>, width: i32) -> Result<Page, String> {
        layout_with_fonts(&self.nodes, fonts, width)
    }

    fn remote(
        url: reqwest::Url,
        renderer: std::sync::Arc<Renderer>,
        session: std::sync::Arc<network::Session>,
    ) -> Self {
        Self {
            root: PathBuf::new(),
            path: PathBuf::new(),
            nodes: Vec::new(),
            history: Vec::new(),
            scroll: 0,
            message: None,
            remote: Some(Remote {
                url,
                renderer,
                session,
                html: None,
                history: Vec::new(),
                job: None,
                width: 0,
            }),
        }
    }

    fn pending(&self) -> bool {
        self.remote
            .as_ref()
            .is_some_and(|remote| remote.job.is_some())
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
            {
                remote.start(Action::Resize, remote.url.clone(), Some(html.clone()));
            }
            true
        } else {
            false
        }
    }

    fn poll_remote(&mut self, page: &mut Page) -> bool {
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
                if job.width != remote.width {
                    remote.start(job.action, result.url, Some(result.html));
                    return true;
                }
                match job.action {
                    Action::Follow => {
                        remote.history.push((remote.url.clone(), self.scroll));
                        self.scroll = 0;
                    }
                    Action::Back => {
                        if let Some((_, scroll)) = remote.history.pop() {
                            self.scroll = scroll;
                        }
                    }
                    Action::Resize | Action::Reload | Action::Resume => {}
                }
                remote.url = result.url;
                remote.html = Some(result.html);
                *page = result.page;
                self.message = None;
            }
            Err(error) => self.message = Some(error),
        }
        true
    }

    fn visit(&mut self, address: &str, width: i32) -> Result<(), String> {
        let url = network::parse(address)?;
        let remote = self.remote.as_mut().expect("network tab");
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
            match network::resolve(&remote.url, href) {
                Ok(url) => {
                    remote.width = width;
                    remote.start(Action::Follow, url, None);
                }
                Err(error) => self.message = Some(error),
            }
        }
        false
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
        let result = path.and_then(|path| document(&path).map(|nodes| (path, nodes)));
        match result {
            Ok((path, nodes)) => {
                let previous = std::mem::replace(&mut self.path, path);
                self.history.push((previous, self.scroll));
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
        match document(&self.path) {
            Ok(nodes) => {
                self.nodes = nodes;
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
        let Some((path, scroll)) = self.history.last() else {
            return false;
        };
        let scroll = *scroll;
        match document(path) {
            Ok(nodes) => {
                let (path, _) = self.history.pop().expect("history entry");
                self.path = path;
                self.nodes = nodes;
                self.scroll = scroll;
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

struct Remote {
    url: reqwest::Url,
    renderer: std::sync::Arc<Renderer>,
    session: std::sync::Arc<network::Session>,
    html: Option<String>,
    history: Vec<(reqwest::Url, i32)>,
    job: Option<Job>,
    width: i32,
}

#[derive(Clone, Copy)]
enum Action {
    Follow,
    Back,
    Reload,
    Resume,
    Resize,
}

struct Job {
    receiver: std::sync::mpsc::Receiver<Result<Rendered, String>>,
    action: Action,
    width: i32,
}

struct Rendered {
    url: reqwest::Url,
    html: String,
    page: Page,
}

impl Remote {
    fn start(&mut self, action: Action, url: reqwest::Url, html: Option<String>) {
        let renderer = self.renderer.clone();
        let session = self.session.clone();
        let width = self.width;
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let result = (|| {
                let (url, html) = match html {
                    Some(html) => (url, html),
                    None => {
                        renderer.probe()?;
                        session.fetch(url, matches!(action, Action::Reload))?
                    }
                };
                let page = renderer.render(&html, width)?;
                Ok(Rendered { url, html, page })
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

pub(super) fn render_worker(nodes: &[Node], width: i32) -> Result<Page, String> {
    let ttf = sdl2::ttf::init().map_err(|error| error.to_string())?;
    let mut fonts = Fonts {
        context: &ttf,
        path: PathBuf::from("/font.ttf"),
        loaded: HashMap::new(),
    };
    layout_with_fonts(nodes, &mut fonts, width)
}

fn layout_with_fonts(nodes: &[Node], fonts: &mut Fonts<'_>, width: i32) -> Result<Page, String> {
    let mut error = None;
    let page = layout(nodes, width, |word, size| {
        match fonts.get(size).and_then(|font| {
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

fn document(path: &Path) -> Result<Vec<Node>, String> {
    let input = super::read_html(path).map_err(|error| error.to_string())?;
    parse(&input).map_err(|error| error.to_string())
}

struct Fonts<'a> {
    context: &'a Sdl2TtfContext,
    path: PathBuf,
    loaded: HashMap<u16, Font<'a, 'static>>,
}

impl<'a> Fonts<'a> {
    fn get(&mut self, size: u16) -> Result<&Font<'a, 'static>, String> {
        Ok(match self.loaded.entry(size) {
            Entry::Occupied(slot) => slot.into_mut(),
            Entry::Vacant(slot) => slot.insert(self.context.load_font(&self.path, size)?),
        })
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
    width: u32,
    viewport: u32,
) -> Result<(), String> {
    canvas.set_draw_color(SdlColor::RGB(255, 255, 255));
    canvas.clear();
    canvas.set_clip_rect(Rect::new(0, BAR_HEIGHT, width, viewport));
    paint(canvas, fonts, page, browser.scroll, viewport as i32)?;
    canvas.set_clip_rect(None);

    canvas.set_draw_color(SdlColor::RGB(235, 240, 246));
    canvas.fill_rect(Rect::new(0, 0, width, BAR_HEIGHT as u32))?;
    let has_history = browser.remote.as_ref().map_or_else(
        || !browser.history.is_empty(),
        |remote| !remote.history.is_empty(),
    );
    let back = if !has_history {
        Color(99, 105, 114)
    } else {
        Color(26, 81, 167)
    };
    text(canvas, fonts.get(14)?, "Voltar", back, 12, 8)?;
    let label = match &browser.remote {
        Some(remote) if remote.job.is_some() => format!("Carregando · {}", remote.url),
        _ if let Some(message) = &browser.message => message.clone(),
        Some(remote) => remote.url.to_string(),
        None => browser.path.display().to_string(),
    };
    let label: String = label.chars().take(256).collect();
    text(canvas, fonts.get(14)?, &label, Color(28, 33, 39), 84, 8)?;
    Ok(())
}

fn paint(
    canvas: &mut Canvas<Window>,
    fonts: &mut Fonts<'_>,
    page: &Page,
    scroll: i32,
    viewport: i32,
) -> Result<(), String> {
    for command in &page.commands {
        let bounds = match command {
            Paint::Fill(bounds, _) | Paint::Text { bounds, .. } => bounds,
        };
        let y = bounds.y - scroll;
        if y >= viewport || y + bounds.height <= 0 || bounds.width == 0 {
            continue;
        }
        let y = y + BAR_HEIGHT;
        match command {
            Paint::Fill(_, color) => {
                canvas.set_draw_color(sdl_color(*color));
                canvas.fill_rect(Rect::new(
                    bounds.x,
                    y,
                    bounds.width as u32,
                    bounds.height as u32,
                ))?;
            }
            Paint::Text {
                value,
                size,
                color,
                link,
                ..
            } => {
                let height = text(canvas, fonts.get(*size)?, value, *color, bounds.x, y)?;
                if link.is_some() {
                    canvas.set_draw_color(sdl_color(*color));
                    canvas.draw_line(
                        (bounds.x, y + height),
                        (bounds.x + bounds.width - 1, y + height),
                    )?;
                }
            }
        }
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
    let surface = font
        .render(value)
        .blended(sdl_color(color))
        .map_err(|error| error.to_string())?;
    let textures = canvas.texture_creator();
    let texture = textures
        .create_texture_from_surface(&surface)
        .map_err(|error| error.to_string())?;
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
    use sdl2::pixels::PixelFormatEnum;

    #[test]
    fn remote_failure_keeps_current_page_and_allows_the_next_result() -> Result<(), String> {
        let url = network::parse("http://127.0.0.1:8080/")?;
        let next = network::resolve(&url, "/next")?;
        let mut browser = Browser::remote(
            url.clone(),
            std::sync::Arc::new(Renderer::new(&std::env::current_exe().unwrap())?),
            std::sync::Arc::new(network::Session::new(None, 0, 0)?),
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
        assert!(browser.poll_remote(&mut page));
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
            .send(Ok(Rendered {
                url: next.clone(),
                html,
                page: next_page,
            }))
            .unwrap();
        assert!(browser.poll_remote(&mut page));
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
        let mut fonts = Fonts {
            context: &ttf,
            path: font_path()?,
            loaded: HashMap::new(),
        };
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
            network::parse("http://127.0.0.1:8080/")?,
            std::sync::Arc::new(Renderer::new(&fonts.path)?),
            std::sync::Arc::new(network::Session::new(None, 0, 0)?),
        );
        let blank = remote.page(&mut fonts, 320)?;
        draw(&mut canvas, &mut fonts, &blank, &remote, 320, 126)?;

        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures/pagina-estilizada.html");
        let mut browser = Browser::open(&fixture)?;
        let page = browser.page(&mut fonts, 320)?;
        let viewport = 160 - BAR_HEIGHT as u32;
        assert!(page.height > viewport as i32);

        draw(&mut canvas, &mut fonts, &page, &browser, 320, viewport)?;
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
