//! The document's paint list is independent of the window and rasterizer.

pub mod assets;
mod css;
pub use css::parse_color;
pub mod forms;
pub mod query;
pub mod svg;
use forms::{Control, Form, MAX_CONTROLS};

use assets::{Assets, Bitmap};

use crate::{Node, html_space};
use css::{Align, Before, Display, Element, Position, Style, Stylesheet, grid};

pub const MAX_SCRIPT_TIMER_DELAY_MS: u32 = 60_000;

/// Attribute the script document adds to exported `<canvas>` elements that
/// have a drawing surface. Scripts never see it.
pub const CANVAS_ATTRIBUTE: &str = "\u{1}canvas";

/// A row item: its node, whether it is the first child, its flex basis,
/// its `flex-grow`, and whether it has an explicit width.
type FlexItem<'nodes> = (&'nodes Node, bool, i32, i32, bool);

const MAX_LAYOUT_EXTENT: i32 = 128 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Color(pub u8, pub u8, pub u8);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

/// Generic font families. Page fonts map to the closest one installed;
/// web fonts are not downloaded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Family {
    #[default]
    Sans,
    Serif,
    Mono,
}

/// What text measurement needs besides the size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Face {
    pub bold: bool,
    pub italic: bool,
    pub family: Family,
}

#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Paint {
    Fill(Rect, Color),
    Control {
        bounds: Rect,
        control: usize,
    },
    Image {
        bounds: Rect,
        bitmap: usize,
        link: Option<usize>,
        /// Draws only the image's alpha, in this color: a CSS mask over a
        /// background color.
        #[cfg_attr(feature = "serde", serde(default))]
        tint: Option<Color>,
    },
    Text {
        bounds: Rect,
        value: String,
        size: u16,
        color: Color,
        link: Option<usize>,
        #[cfg_attr(feature = "serde", serde(default))]
        underline: bool,
        #[cfg_attr(feature = "serde", serde(default))]
        bold: bool,
        #[cfg_attr(feature = "serde", serde(default))]
        italic: bool,
        #[cfg_attr(feature = "serde", serde(default))]
        family: Family,
    },
}

#[derive(Debug, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Page {
    pub commands: Vec<Paint>,
    pub height: i32,
    links: Vec<String>,
    pub images: Vec<Bitmap>,
    pub forms: Vec<Form>,
    pub controls: Vec<Control>,
    pub javascript_failed: bool,
    pub javascript_bytes: u64,
    pub javascript_timer_ms: Option<u32>,
    /// Border boxes of laid out elements, keyed by the address of their
    /// `Node`, for script geometry queries. Filled only when scripting and
    /// never sent between processes.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub boxes: Vec<(usize, Rect, bool)>,
    /// Ranges of `commands` that stay in place when the page scrolls:
    /// `position: fixed` elements, painted over the rest.
    #[cfg_attr(feature = "serde", serde(default))]
    pub fixed: Vec<(usize, usize)>,
    /// Alpha of each command, from `opacity` and translucent backgrounds.
    /// Empty when everything is opaque; otherwise as long as `commands`.
    #[cfg_attr(feature = "serde", serde(default))]
    pub alpha: Vec<u8>,
}

/// An element's box while layout runs: the paint commands it produced and,
/// for blocks, the area it took in the flow.
struct Recorded {
    node: usize,
    start: usize,
    end: usize,
    frame: Rect,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum Focus {
    Link(usize),
    Control(usize),
}

impl Page {
    pub fn estimated_bytes(&self) -> u64 {
        use std::mem::size_of;
        let commands = self.commands.capacity() * size_of::<Paint>();
        let text_bytes: usize = self
            .commands
            .iter()
            .map(|command| match command {
                Paint::Text { value, .. } => value.capacity(),
                Paint::Fill(..) | Paint::Image { .. } | Paint::Control { .. } => 0,
            })
            .sum();
        let links = self.links.capacity() * size_of::<String>()
            + self.links.iter().map(String::capacity).sum::<usize>();
        let images = self
            .images
            .iter()
            .map(|bitmap| bitmap.rgba.capacity())
            .sum::<usize>();
        let forms = self
            .forms
            .iter()
            .map(|form| form.action.capacity())
            .sum::<usize>();
        let controls = self
            .controls
            .iter()
            .map(|control| {
                control.name.capacity() + control.value.capacity() + control.label.capacity()
            })
            .sum::<usize>();
        (commands + text_bytes + links + images + forms + controls) as u64 + self.javascript_bytes
    }

    #[cfg(feature = "serde")]
    pub fn validate(&self) -> bool {
        self.fixed.len() <= 256
            && (self.alpha.is_empty() || self.alpha.len() == self.commands.len())
            && self
                .fixed
                .iter()
                .all(|&(start, end)| start <= end && end <= self.commands.len())
            && (0..=MAX_LAYOUT_EXTENT).contains(&self.height)
            && self.javascript_bytes <= 256 * 1024 * 1024
            && self
                .javascript_timer_ms
                .is_none_or(|delay| !self.javascript_failed && delay <= MAX_SCRIPT_TIMER_DELAY_MS)
            && self.forms.len() <= MAX_CONTROLS
            && self.forms.iter().all(|form| form.action.len() <= 8192)
            && self.controls.len() <= MAX_CONTROLS
            && self.controls.iter().all(|control| {
                (if control.kind == forms::ControlKind::ScriptButton {
                    forms::valid_script_id(&control.name)
                } else {
                    control.form.is_none_or(|form| form < self.forms.len())
                }) && [&control.name, &control.label, &control.value]
                    .into_iter()
                    .all(|value| {
                        value.chars().count() <= forms::MAX_FORM_TEXT
                            && !value.chars().any(char::is_control)
                    })
            })
            && self.images.len() <= assets::MAX_PAGE_IMAGES
            && self.images.iter().all(Bitmap::valid)
            && self
                .images
                .iter()
                .map(|bitmap| bitmap.rgba.len())
                .sum::<usize>()
                <= assets::MAX_PAGE_IMAGE_BYTES
            && self
                .links
                .iter()
                .all(|link| link.len() <= crate::MAX_INPUT_BYTES)
            && self.commands.iter().all(|command| {
                let bounds = match command {
                    Paint::Fill(bounds, _) => bounds,
                    Paint::Control { bounds, control } => {
                        if *control >= self.controls.len() {
                            return false;
                        }
                        bounds
                    }

                    Paint::Image {
                        bounds,
                        bitmap,
                        link,
                        ..
                    } => {
                        if *bitmap >= self.images.len()
                            || link.is_some_and(|index| index >= self.links.len())
                        {
                            return false;
                        }
                        bounds
                    }
                    Paint::Text {
                        bounds,
                        size,
                        value,
                        link,
                        ..
                    } => {
                        if !(8..=96).contains(size)
                            || value.contains('\0')
                            || value.chars().count() > 256
                            || link.is_some_and(|index| index >= self.links.len())
                        {
                            return false;
                        }
                        bounds
                    }
                };
                [bounds.x, bounds.y, bounds.width, bounds.height]
                    .into_iter()
                    .all(|value| (0..=MAX_LAYOUT_EXTENT).contains(&value))
            })
    }

    pub fn link(&self, index: usize) -> Option<&str> {
        self.links.get(index).map(String::as_str)
    }

    pub fn focus_at(&self, x: i32, y: i32) -> Option<Focus> {
        self.commands
            .iter()
            .rev()
            .filter_map(focus_target)
            .find_map(|(focus, bounds)| {
                (x >= bounds.x
                    && x < bounds.x + bounds.width
                    && y >= bounds.y
                    && y < bounds.y + bounds.height)
                    .then_some(focus)
            })
    }

    pub fn focus_order(&self) -> Vec<(Focus, Rect)> {
        let mut seen = std::collections::HashSet::new();
        self.commands
            .iter()
            .filter_map(focus_target)
            .filter(|(focus, bounds)| bounds.width > 0 && bounds.height > 0 && seen.insert(*focus))
            .collect()
    }

    pub fn link_at(&self, x: i32, y: i32) -> Option<&str> {
        self.commands.iter().rev().find_map(|command| {
            let (bounds, link) = match command {
                Paint::Text { bounds, link, .. } | Paint::Image { bounds, link, .. } => {
                    (bounds, link)
                }
                Paint::Fill(..) | Paint::Control { .. } => return None,
            };
            (x >= bounds.x
                && x < bounds.x + bounds.width
                && y >= bounds.y
                && y < bounds.y + bounds.height)
                .then(|| link.map(|index| self.links[index].as_str()))
                .flatten()
        })
    }
}

fn focus_target(command: &Paint) -> Option<(Focus, Rect)> {
    match command {
        Paint::Text {
            bounds,
            link: Some(link),
            ..
        }
        | Paint::Image {
            bounds,
            link: Some(link),
            ..
        } => Some((Focus::Link(*link), *bounds)),
        Paint::Control { bounds, control } => Some((Focus::Control(*control), *bounds)),
        _ => None,
    }
}

pub fn layout(nodes: &[Node], width: i32, mut measure: impl FnMut(&str, u16) -> i32) -> Page {
    layout_with_assets(nodes, Assets::default(), width, move |word, size, _| {
        measure(word, size)
    })
}

pub fn layout_with_assets(
    nodes: &[Node],
    assets: Assets,
    width: i32,
    measure: impl FnMut(&str, u16, Face) -> i32,
) -> Page {
    let mut sheet = Stylesheet::from_document(
        nodes,
        &assets.styles,
        &assets.hidden,
        width.clamp(1, 8192),
        assets.scripting,
    );
    sheet.keep_fixed = assets.scripting;
    let viewport_height = if assets.viewport_height > 0 {
        assets.viewport_height.min(8192)
    } else {
        800
    };
    let mut state = Layout {
        page: Page {
            commands: Vec::new(),
            height: 0,
            links: Vec::new(),
            images: assets.images,
            forms: Vec::new(),
            controls: Vec::new(),
            javascript_failed: false,
            javascript_bytes: 0,
            javascript_timer_ms: None,
            boxes: Vec::new(),
            fixed: Vec::new(),
            alpha: Vec::new(),
        },
        sheet: &sheet,
        image_keys: &assets.image_keys,
        css_images: &assets.css_images,
        measure,
        y: 0,
        form: None,
        scripting: assets.scripting,
        ancestors: Vec::new(),
        containers: Vec::new(),
        viewport: width.clamp(1, 8192),
        absolute_depth: 0,
        recorded: assets.scripting.then(Vec::new),
        stacking: Vec::new(),
        preceding: None,
        viewport_height,
    };
    let mut line = Line::new(0, width.clamp(1, 8192));
    state.nodes(nodes, Style::default(), None, &mut line);
    state.finish_line(&mut line);
    if let Some(recorded) = state.recorded.take() {
        let fixed = state.page.fixed.clone();
        state.page.boxes = recorded
            .into_iter()
            .map(|item| {
                let pinned = fixed.iter().any(|&(start, end)| {
                    item.start >= start && item.end <= end && item.start < item.end
                });
                let painted = state.page.commands[item.start..item.end]
                    .iter()
                    .map(|command| match command {
                        Paint::Fill(bounds, _)
                        | Paint::Text { bounds, .. }
                        | Paint::Image { bounds, .. }
                        | Paint::Control { bounds, .. } => *bounds,
                    })
                    .reduce(union);
                let rect = match painted {
                    Some(painted) if item.frame.height > 0 => union(painted, item.frame),
                    Some(painted) => painted,
                    None => item.frame,
                };
                (item.node, rect, pinned)
            })
            .collect();
    }
    if !state.page.alpha.is_empty() {
        let length = state.page.commands.len();
        state.page.alpha.resize(length, 255);
    }
    let stacking = std::mem::take(&mut state.stacking);
    stack(&mut state.page, stacking);
    state.page.height = state.page.commands.iter().fold(state.y, |height, command| {
        let bounds = match command {
            Paint::Fill(bounds, _)
            | Paint::Text { bounds, .. }
            | Paint::Image { bounds, .. }
            | Paint::Control { bounds, .. } => bounds,
        };
        height.max((bounds.y + bounds.height).min(MAX_LAYOUT_EXTENT))
    });
    state.page
}

/// The paint commands of a stacking context and its `z-index`.
#[derive(Clone, Copy)]
struct Context {
    start: usize,
    end: usize,
    z: i32,
}

/// Paint order of CSS stacking: within each context, children with a
/// negative `z-index` paint right after the context's own background, then
/// the flow, then positioned children with `z-index` 0 or `auto` in document
/// order, then positive ones, lowest first.
fn stack(page: &mut Page, mut contexts: Vec<Context>) {
    if contexts.is_empty() {
        return;
    }
    contexts.sort_by(|a, b| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
    let mut order = Vec::with_capacity(page.commands.len());
    emit(
        &page.commands,
        0,
        page.commands.len(),
        &contexts,
        &mut order,
    );
    if order.len() != page.commands.len() {
        return;
    }
    let mut position = vec![0; order.len()];
    for (new, &old) in order.iter().enumerate() {
        position[old] = new;
    }
    // A fixed range is a context, so it moves as one block.
    page.fixed.retain_mut(|(start, end)| {
        let Some(&first) = position.get(*start) else {
            return false;
        };
        let contiguous = (*start..*end).all(|old| position[old] == first + (old - *start));
        *end = first + (*end - *start);
        *start = first;
        contiguous
    });
    if page.alpha.len() == order.len() {
        page.alpha = order.iter().map(|&old| page.alpha[old]).collect();
    }
    let mut commands: Vec<Option<Paint>> = std::mem::take(&mut page.commands)
        .into_iter()
        .map(Some)
        .collect();
    page.commands = order
        .into_iter()
        .filter_map(|old| commands[old].take())
        .collect();
}

/// Appends the commands in `start..end` in paint order. `contexts` holds
/// the contexts inside that range, outer ones before those they contain.
fn emit(
    commands: &[Paint],
    start: usize,
    end: usize,
    contexts: &[Context],
    order: &mut Vec<usize>,
) {
    let mut base = Vec::new();
    let mut below: Vec<(i32, Vec<usize>)> = Vec::new();
    let mut level: Vec<usize> = Vec::new();
    let mut raised: Vec<(i32, Vec<usize>)> = Vec::new();
    let mut cursor = start;
    let mut index = 0;
    while index < contexts.len() {
        let child = contexts[index];
        // Contexts nested in this child come right after it.
        let nested = contexts[index + 1..]
            .iter()
            .take_while(|inner| inner.start < child.end)
            .count();
        if child.start < cursor || child.end > end {
            index += 1 + nested;
            continue;
        }
        base.extend(cursor..child.start);
        let mut own = Vec::new();
        emit(
            commands,
            child.start,
            child.end,
            &contexts[index + 1..index + 1 + nested],
            &mut own,
        );
        match child.z {
            z if z < 0 => below.push((z, own)),
            0 => level.extend(own),
            z => raised.push((z, own)),
        }
        cursor = child.end;
        index += 1 + nested;
    }
    base.extend(cursor..end);
    // The context's background: its own fill, or for the page the fills
    // that span its whole width (html and body backgrounds).
    let width = commands
        .iter()
        .map(|command| bounds_of(command).width)
        .max()
        .unwrap_or(0);
    let background = base
        .iter()
        .take_while(|&&index| {
            matches!(commands[index], Paint::Fill(bounds, _)
                if start != 0 && index == start || start == 0 && bounds.width >= width && bounds.width > 0)
        })
        .count();
    order.extend(&base[..background]);
    below.sort_by_key(|(z, _)| *z);
    for (_, own) in below {
        order.extend(own);
    }
    order.extend(&base[background..]);
    order.extend(level);
    raised.sort_by_key(|(z, _)| *z);
    for (_, own) in raised {
        order.extend(own);
    }
}

fn bounds_of(command: &Paint) -> Rect {
    match command {
        Paint::Fill(bounds, _)
        | Paint::Text { bounds, .. }
        | Paint::Image { bounds, .. }
        | Paint::Control { bounds, .. } => *bounds,
    }
}

/// The nodes before `node` in `nodes`, which contains it.
fn preceding<'a>(nodes: &'a [Node], node: &Node) -> &'a [Node] {
    let offset = (std::ptr::from_ref(node) as usize).wrapping_sub(nodes.as_ptr() as usize);
    let index = offset / std::mem::size_of::<Node>().max(1);
    &nodes[..index.min(nodes.len())]
}

/// Where a CSS image lands in its box. Images are drawn once and never past
/// the box, since the renderer does not clip them.
fn place_layer(bounds: Rect, image: assets::CssImage, layer: css::Layer) -> Option<Rect> {
    let natural = (
        f64::from(image.width.max(1)),
        f64::from(image.height.max(1)),
    );
    let fitted = |width: f64, height: f64| {
        let scale = (f64::from(bounds.width) / width).min(f64::from(bounds.height) / height);
        (width * scale, height * scale)
    };
    let (mut width, mut height) = match layer.fit {
        css::Fit::Auto => natural,
        css::Fit::Pixels(width, Some(height)) => (f64::from(width), f64::from(height)),
        css::Fit::Pixels(width, None) => {
            (f64::from(width), f64::from(width) * natural.1 / natural.0)
        }
        css::Fit::Contain => fitted(natural.0, natural.1),
    };
    // Never past the box, keeping the aspect ratio.
    if width > f64::from(bounds.width) || height > f64::from(bounds.height) {
        (width, height) = fitted(width, height);
    }
    let (width, height) = (width.round() as i32, height.round() as i32);
    if width <= 0 || height <= 0 {
        return None;
    }
    let offset = |space: i32, place: u8| space.max(0) * i32::from(place) / 2;
    Some(Rect {
        x: bounds.x + offset(bounds.width - width, layer.place[0]),
        y: bounds.y + offset(bounds.height - height, layer.place[1]),
        width,
        height,
    })
}

fn union(a: Rect, b: Rect) -> Rect {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    Rect {
        x,
        y,
        width: (a.x + a.width).max(b.x + b.width) - x,
        height: (a.y + a.height).max(b.y + b.height) - y,
    }
}

struct Line {
    left: i32,
    right: i32,
    x: i32,
    height: i32,
    pending_space: bool,
    /// First paint command placed on this line, for `text-align`.
    first: Option<usize>,
    align: Align,
}

impl Line {
    fn new(left: i32, right: i32) -> Self {
        Self {
            left,
            right,
            x: left,
            height: 0,
            pending_space: false,
            first: None,
            align: Align::Left,
        }
    }

    fn place(&mut self, next_command: usize, align: Align) {
        self.first.get_or_insert(next_command);
        self.align = align;
    }
}

struct Layout<'a, 'nodes, F> {
    page: Page,
    sheet: &'a Stylesheet,
    image_keys: &'a std::collections::HashMap<String, usize>,
    css_images: &'a std::collections::HashMap<u64, assets::CssImage>,
    measure: F,
    y: i32,
    form: Option<usize>,
    scripting: bool,
    ancestors: Vec<Element<'nodes>>,
    /// Boxes of positioned ancestors, for `position: absolute` descendants.
    containers: Vec<Container>,
    viewport: i32,
    /// Nesting of absolute boxes, bounded so overlays inside overlays stop.
    absolute_depth: usize,
    /// Element boxes for scripts, when scripting.
    recorded: Option<Vec<Recorded>>,
    /// Stacking contexts met so far, for `z-index`.
    stacking: Vec<Context>,
    /// Siblings before a flex or grid item laid out on its own, for `+`/`~`.
    preceding: Option<&'nodes [Node]>,
    viewport_height: i32,
}

#[derive(Clone, Copy)]
struct Container {
    x: i32,
    y: i32,
    width: i32,
    height: Option<i32>,
}

impl<'nodes, F: FnMut(&str, u16, Face) -> i32> Layout<'_, 'nodes, F> {
    fn finish_line(&mut self, line: &mut Line) {
        if let Some(first) = line.first
            && line.align != Align::Left
        {
            let free = (line.right - line.x).max(0);
            let shift = if line.align == Align::Center {
                free / 2
            } else {
                free
            };
            for command in &mut self.page.commands[first..] {
                if let Paint::Text { bounds, .. }
                | Paint::Image { bounds, .. }
                | Paint::Control { bounds, .. } = command
                {
                    bounds.x += shift;
                }
            }
        }
        self.advance(line.height);
        *line = Line::new(line.left, line.right);
    }

    fn nodes(
        &mut self,
        nodes: &'nodes [Node],
        inherited: Style,
        link: Option<usize>,
        line: &mut Line,
    ) {
        self.items(nodes, inherited, link, line, true, false);
    }

    fn items(
        &mut self,
        nodes: &'nodes [Node],
        inherited: Style,
        link: Option<usize>,
        line: &mut Line,
        mut first_child: bool,
        row_item: bool,
    ) {
        for (index, node) in nodes.iter().enumerate() {
            match node {
                Node::Text(text) => self.text(text, inherited, link, line),
                Node::Element { name, attrs, .. } => {
                    let before = match self.preceding.take() {
                        Some(preceding) if index == 0 => preceding,
                        _ => &nodes[..index],
                    };
                    let element = Element {
                        name,
                        attrs,
                        first_child,
                        before: Before::Nodes(before),
                    };
                    first_child = false;
                    if matches!(
                        name.as_str(),
                        "head" | "style" | "script" | "template" | "title"
                    ) {
                        continue;
                    }
                    let style = self.sheet.style(element, &self.ancestors, inherited);
                    if style.display == Display::None {
                        continue;
                    }
                    self.positioned(node, element, style, link, line, row_item);
                }
            }
        }
    }

    /// Lays out one element whose style is known, positioning it first when
    /// it is absolute or relative.
    fn positioned(
        &mut self,
        node: &'nodes Node,
        element: Element<'nodes>,
        style: Style,
        link: Option<usize>,
        line: &mut Line,
        row_item: bool,
    ) {
        // Positioned boxes with a `z-index`, and fixed ones, form stacking
        // contexts that are reordered once the page is laid out.
        // Partial opacity also forms a context, so raised children stay
        // inside the faded group.
        // Positioned boxes without a z-index paint with the z-index 0
        // layer, after the flow; they are grouped here like contexts.
        let context =
            if (style.fixed && self.sheet.keep_fixed) || style.position != Position::Static {
                Some(style.z_index.unwrap_or(0))
            } else if style.opacity < 255 {
                Some(0)
            } else {
                None
            };
        let start = self.page.commands.len();
        if self.recorded.is_none() {
            self.place(node, element, style, link, line, row_item);
            self.fade(start..self.page.commands.len(), style.opacity);
            self.stacking_context(start, context);
            return;
        }
        let (top, left, right) = (self.y, line.left, line.right);
        self.place(node, element, style, link, line, row_item);
        self.fade(start..self.page.commands.len(), style.opacity);
        self.stacking_context(start, context);
        let block = !matches!(style.display, Display::Inline) || row_item;
        let frame = Rect {
            x: left,
            y: top,
            width: if block { (right - left).max(0) } else { 0 },
            height: if block { (self.y - top).max(0) } else { 0 },
        };
        let end = self.page.commands.len();
        if let Some(recorded) = &mut self.recorded
            && recorded.len() < 1 << 20
        {
            recorded.push(Recorded {
                node: std::ptr::from_ref(node) as usize,
                start,
                end,
                frame,
            });
        }
    }

    /// Multiplies the alpha of `range` by `alpha`.
    fn fade(&mut self, range: std::ops::Range<usize>, alpha: u8) {
        if alpha == 255 || range.is_empty() {
            return;
        }
        let length = self.page.commands.len();
        self.page.alpha.resize(length, 255);
        for value in &mut self.page.alpha[range.start.min(length)..range.end.min(length)] {
            *value = (u16::from(*value) * u16::from(alpha) / 255) as u8;
        }
    }

    fn stacking_context(&mut self, start: usize, z: Option<i32>) {
        let end = self.page.commands.len();
        if let Some(z) = z
            && end > start
            && self.stacking.len() < 4096
        {
            self.stacking.push(Context { start, end, z });
        }
    }

    fn place(
        &mut self,
        node: &'nodes Node,
        element: Element<'nodes>,
        style: Style,
        link: Option<usize>,
        line: &mut Line,
        row_item: bool,
    ) {
        let translated = style.translate.iter().any(Option::is_some);
        if style.fixed && self.sheet.keep_fixed {
            return self.fixed(node, element, style, link, line);
        }
        match style.position {
            Position::Absolute => self.absolute(node, element, style, link, line),
            Position::Relative | Position::Static
                if translated
                    || (style.position == Position::Relative
                        && style.inset.iter().any(Option::is_some)) =>
            {
                let start = self.page.commands.len();
                self.element(node, element, style, link, line, row_item);
                let container = self.container();
                let [top, right, bottom, left] = if style.position == Position::Relative {
                    style.inset
                } else {
                    [None; 4]
                };
                let [tx, ty] = style.translate;
                let dx = match (left, right) {
                    (Some(left), _) => left.resolve(container.width),
                    (None, Some(right)) => -right.resolve(container.width),
                    _ => 0,
                } + tx.map_or(0, |value| value.resolve(container.width));
                let height = container.height.unwrap_or(0);
                let dy = match (top, bottom) {
                    (Some(top), _) => top.resolve(height),
                    (None, Some(bottom)) => -bottom.resolve(height),
                    _ => 0,
                } + ty.map_or(0, |value| value.resolve(height));
                if translated && self.off_page(start, dx, dy) {
                    self.hide(start);
                } else {
                    self.shift(start, dx, dy);
                }
            }
            _ => self.element(node, element, style, link, line, row_item),
        }
    }

    fn element(
        &mut self,
        node: &'nodes Node,
        element: Element<'nodes>,
        mut style: Style,
        link: Option<usize>,
        line: &mut Line,
        row_item: bool,
    ) {
        let Node::Element {
            name,
            attrs,
            children,
        } = node
        else {
            return;
        };
        // With scripting, `<noscript>` is inert.
        if name == "noscript" && self.scripting {
            return;
        }
        if name == "br" {
            let height = style
                .line_height
                .map_or(line_height(style.size), |value| value.resolve(style.size));
            line.height = line.height.max(height);
            self.finish_line(line);
            return;
        }

        let link = if name == "a"
            && let Some(href) = css::attr(attrs, "href")
        {
            let index = self.page.links.len();
            self.page.links.push(href.to_owned());
            Some(index)
        } else {
            link
        };

        if name == "svg" {
            if let Some(bitmap) = svg::key(node)
                .and_then(|key| self.image_keys.get(&key))
                .copied()
                && bitmap < self.page.images.len()
            {
                // The bitmap is rasterized at twice the CSS size for sharpness.
                let (width, height) = svg::size(attrs);
                let mut style = style;
                if style.width.is_none() {
                    style.width = Some(css::Width::Pixels(width));
                    if style.height.is_none() {
                        style.height = Some(height);
                    }
                }
                self.image(bitmap, style, link, line);
            }
            return;
        }

        if name == "canvas" && self.scripting {
            // Drawn by scripts in the renderer; its bitmap is keyed by the
            // surface id the document exports. Fallback content is skipped.
            let size = |name, default| {
                css::attr(attrs, name)
                    .and_then(|value| value.trim().parse::<i32>().ok())
                    .filter(|value| (1..=8192).contains(value))
                    .unwrap_or(default)
            };
            if let Some(bitmap) = css::attr(attrs, CANVAS_ATTRIBUTE)
                .and_then(|id| self.image_keys.get(&format!("canvas:{id}")))
                .copied()
                && bitmap < self.page.images.len()
            {
                let mut style = style;
                if style.width.is_none() {
                    style.width = Some(css::Width::Pixels(size("width", 300)));
                    if style.height.is_none() {
                        style.height = Some(size("height", 150));
                    }
                }
                self.image(bitmap, style, link, line);
            }
            return;
        }

        if name == "img" {
            // HTML width and height act as presentational hints.
            let hint = |name| {
                css::attr(attrs, name)
                    .and_then(|value| value.trim().parse::<i32>().ok())
                    .filter(|value| (1..=8192).contains(value))
            };
            if let Some(bitmap) = assets::image_source(attrs)
                .and_then(|src| self.image_keys.get(src))
                .copied()
                && bitmap < self.page.images.len()
            {
                let mut style = style;
                if style.width.is_none()
                    && let Some(width) = hint("width")
                {
                    style.width = Some(css::Width::Pixels(width));
                    if style.height.is_none() {
                        style.height = hint("height");
                    }
                }
                self.image(bitmap, style, link, line);
            } else if let (Some(width), Some(height)) = (hint("width"), hint("height")) {
                // A sized image that did not load (over the page budget, or
                // refused) keeps its box, as the site's own placeholder would.
                self.placeholder(style, width, height, line);
            } else if let Some(alt) = css::attr(attrs, "alt") {
                self.text(alt, style, link, line);
            }
            return;
        }

        if self.scripting {
            if name == "button"
                && self.page.controls.len() < MAX_CONTROLS
                && let Some(control) = Control::script_button(attrs, children)
            {
                self.control(control, style, line);
                return;
            }
            if matches!(name.as_str(), "input" | "textarea")
                && self.page.controls.len() < MAX_CONTROLS
                && let Some(control) = Control::script_input(self.form, name, attrs, children)
            {
                // A flex item already got its slot from the row, often
                // through `width: 0; flex-grow: 1`: the field fills it.
                let mut style = style;
                if row_item {
                    style.width = Some(css::Width::Percent(100));
                    style.display = Display::Inline;
                }
                self.control(control, style, line);
                return;
            }
        } else if let Some(form) = self.form
            && matches!(name.as_str(), "input" | "button")
            && self.page.controls.len() < MAX_CONTROLS
            && let Some(control) = Control::from_node(form, name, attrs, children)
        {
            self.control(control, style, line);
            return;
        }
        let previous_form = self.form;
        if name == "form" {
            self.form = None;
            let action = css::attr(attrs, "action").unwrap_or_default();
            if self.page.forms.len() < MAX_CONTROLS
                && action.len() <= 8192
                && css::attr(attrs, "method")
                    .is_none_or(|method| method.eq_ignore_ascii_case("get"))
            {
                self.form = Some(self.page.forms.len());
                self.page.forms.push(Form {
                    action: action.to_owned(),
                });
            }
        }
        if row_item {
            if style.display == Display::Inline {
                style.display = Display::Block;
            }
            style.width = None;
            style.max_width = None;
        }
        self.ancestors.push(element);
        if matches!(
            style.display,
            Display::Block | Display::Flex | Display::Grid
        ) {
            self.block(children, style, link, line);
        } else {
            self.nodes(children, style, link, line);
        }
        self.ancestors.pop();
        self.form = previous_form;
    }

    fn advance(&mut self, height: i32) {
        self.y = (self.y + height).min(MAX_LAYOUT_EXTENT);
    }

    fn block(&mut self, nodes: &'nodes [Node], style: Style, link: Option<usize>, line: &mut Line) {
        self.finish_line(line);
        let [top, right, bottom, left] = style.margin;
        // Borders take space like padding and are painted over its edges.
        let [pad_top, pad_right, pad_bottom, pad_left] =
            std::array::from_fn(|side| style.padding[side] + style.border[side]);
        self.advance(top.unwrap_or(0));
        let containing = (line.right - line.left).max(0);
        let space = (containing - left.unwrap_or(0) - right.unwrap_or(0)).max(0);
        let horizontal_padding = pad_left + pad_right;
        let border_width = |value: i32| {
            if style.border_box {
                value.max(horizontal_padding)
            } else {
                value + horizontal_padding
            }
        };
        let mut width = style.width.map_or(space.max(horizontal_padding), |value| {
            border_width(value.resolve(containing))
        });
        if let Some(max_width) = style.max_width {
            width = width.min(border_width(max_width.resolve(containing)));
        }
        let remaining = (space - width).max(0);
        let offset = left.unwrap_or(if right.is_none() {
            remaining / 2
        } else {
            remaining
        });
        let x = line.left + offset;
        let mut bounds = Rect {
            x,
            y: self.y,
            width,
            height: 0,
        };
        let fill = style.background.map(|color| {
            let index = self.page.commands.len();
            self.page.commands.push(Paint::Fill(bounds, color));
            self.fade(index..index + 1, style.background_alpha);
            (index, color)
        });
        // The background image, or the masked background, goes in a slot
        // above the fill once the box has its height.
        let layer_slot = (style.background_image.image != 0 || style.mask.image != 0).then(|| {
            let index = self.page.commands.len();
            self.page
                .commands
                .push(Paint::Fill(Rect::default(), Color(0, 0, 0)));
            index
        });
        let content = self.page.commands.len();

        let content_left = x + pad_left;
        let mut inner = Line::new(content_left, (x + width - pad_right).max(content_left));
        self.advance(pad_top);
        let positioned = style.position != Position::Static;
        if positioned {
            let height = match style.height {
                Some(height) if style.border_box => Some(height),
                Some(height) => Some(height + pad_top + pad_bottom),
                None => None,
            };
            self.containers.push(Container {
                x,
                y: bounds.y,
                width,
                height,
            });
        }
        match style.display {
            Display::Flex => self.flex(nodes, style, link, &mut inner),
            Display::Grid => self.grid(nodes, style, link, &mut inner),
            _ => {
                self.nodes(nodes, style, link, &mut inner);
                self.finish_line(&mut inner);
            }
        }
        if positioned {
            self.containers.pop();
        }

        let padding = pad_top + pad_bottom;
        let height = match style.height {
            Some(height) if style.border_box => height.max(padding),
            Some(height) => height + padding,
            None => self.y - bounds.y + pad_bottom,
        };
        self.y = bounds.y;
        self.advance(height.min(MAX_LAYOUT_EXTENT));
        bounds.height = self.y - bounds.y;
        if let Some((index, color)) = fill {
            self.page.commands[index] = Paint::Fill(bounds, color);
        }
        if let Some(slot) = layer_slot {
            self.layer(slot, fill.map(|(index, _)| index), bounds, style);
        }
        if style.clip {
            self.clip(content, bounds, style.height.is_some());
        }
        self.borders(bounds, style);
        self.advance(bottom.unwrap_or(0));
    }

    /// Paints `background-image`, or the background color through
    /// `mask-image`, into `slot`. A mask that did not load hides the
    /// background rather than leave a solid square where an icon should be.
    fn layer(&mut self, slot: usize, fill: Option<usize>, bounds: Rect, style: Style) {
        let (layer, tint) = if style.mask.image != 0 {
            if let Some(fill) = fill {
                self.page.commands[fill] = Paint::Fill(Rect::default(), Color(0, 0, 0));
            }
            let Some(color) = style.background else {
                return;
            };
            (style.mask, Some(color))
        } else {
            (style.background_image, None)
        };
        let Some(image) = self.css_images.get(&layer.image).copied() else {
            return;
        };
        if image.bitmap >= self.page.images.len() || bounds.width <= 0 || bounds.height <= 0 {
            return;
        }
        let Some(rect) = place_layer(bounds, image, layer) else {
            return;
        };
        self.page.commands[slot] = Paint::Image {
            bounds: rect,
            bitmap: image.bitmap,
            link: None,
            tint,
        };
        if tint.is_some() {
            self.fade(slot..slot + 1, style.background_alpha);
        }
    }

    fn borders(&mut self, bounds: Rect, style: Style) {
        let [top, right, bottom, left] = style
            .border
            .map(|width| width.min(bounds.height.min(bounds.width)));
        let sides = [
            (
                Rect {
                    height: top,
                    ..bounds
                },
                0,
            ),
            (
                Rect {
                    x: bounds.x + bounds.width - right,
                    width: right,
                    ..bounds
                },
                1,
            ),
            (
                Rect {
                    y: bounds.y + bounds.height - bottom,
                    height: bottom,
                    ..bounds
                },
                2,
            ),
            (
                Rect {
                    width: left,
                    ..bounds
                },
                3,
            ),
        ];
        for (rect, side) in sides {
            if rect.width > 0 && rect.height > 0 {
                let color = style.border_color[side].unwrap_or(style.color);
                self.page.commands.push(Paint::Fill(rect, color));
            }
        }
    }

    fn flex(&mut self, nodes: &'nodes [Node], style: Style, link: Option<usize>, line: &mut Line) {
        let mut first_child = true;
        let mut items = Vec::new();
        let available = (line.right - line.left).max(0);
        for (index, node) in nodes.iter().enumerate() {
            let (item_style, first) = match node {
                Node::Text(text) if text.trim_matches(html_space).is_empty() => continue,
                Node::Element { name, attrs, .. } => {
                    let element = Element {
                        name,
                        attrs,
                        first_child,
                        before: Before::Nodes(&nodes[..index]),
                    };
                    first_child = false;
                    let item_style = self.sheet.style(element, &self.ancestors, style);
                    if matches!(
                        name.as_str(),
                        "head" | "style" | "script" | "template" | "title"
                    ) || item_style.display == Display::None
                    {
                        continue;
                    }
                    // Absolute children leave the row and take no slot.
                    if item_style.position == Position::Absolute {
                        self.absolute(node, element, item_style, link, line);
                        continue;
                    }
                    (item_style, element.first_child)
                }
                // Anonymous text items keep the inherited font, so they are
                // measured with the same weight they are painted with.
                Node::Text(_) => (
                    Style {
                        size: style.size,
                        color: style.color,
                        bold: style.bold,
                        underline: style.underline,
                        align: style.align,
                        line_height: style.line_height,
                        ..Style::default()
                    },
                    first_child,
                ),
            };
            let basis = if style.flex_column {
                0
            } else {
                self.flex_basis(node, item_style, available)
            };
            items.push((
                node,
                first,
                basis,
                item_style.flex_grow,
                item_style.width.is_some(),
            ));
        }
        let count = items.len() as i32;
        if count == 0 {
            return;
        }
        let gap = if style.flex_column {
            style.row_gap.unwrap_or(style.gap)
        } else if count == 1 {
            style.gap
        } else {
            style.gap.min(available / (count - 1))
        };
        let fits = i64::from((available - gap * (count - 1)).max(0));
        let total = items.iter().map(|item| i64::from(item.2)).sum::<i64>();
        if style.clip && !style.flex_column && total > fits {
            self.clipped_row(nodes, items, style, link, line, gap);
            return;
        }
        if style.flex_column {
            for (index, (node, first_child, ..)) in items.into_iter().enumerate() {
                if index != 0 {
                    self.advance(gap);
                }
                let mut item = Line::new(line.left, line.right);
                self.preceding = Some(preceding(nodes, node));
                self.items(
                    std::slice::from_ref(node),
                    style,
                    link,
                    &mut item,
                    first_child,
                    false,
                );
                self.preceding = None;
                self.finish_line(&mut item);
            }
            return;
        }
        if !style.flex_wrap || total <= fits {
            self.flex_line(nodes, items, style, link, line, gap);
            return;
        }
        // `flex-wrap`: fill each line with the items whose bases fit, at
        // least one, then lay that line out on its own.
        let row_gap = style.row_gap.unwrap_or(0);
        let column_gap = style.gap;
        let mut items = items.into_iter().peekable();
        let mut first_line = true;
        while items.peek().is_some() {
            let mut chunk = Vec::new();
            let mut used = 0;
            while let Some(item) = items.peek() {
                let extra = if chunk.is_empty() { 0 } else { column_gap };
                if !chunk.is_empty() && used + extra + item.2 > available {
                    break;
                }
                used += extra + item.2;
                chunk.push(items.next().expect("peeked item"));
            }
            if !first_line {
                self.advance(row_gap);
            }
            first_line = false;
            let gap = if chunk.len() > 1 {
                column_gap.min(available / (chunk.len() as i32 - 1))
            } else {
                column_gap
            };
            self.flex_line(nodes, chunk, style, link, line, gap);
        }
    }

    /// Lays out one line of row items side by side: bases shrink to fit,
    /// or grow by `flex-grow` into the free space.
    fn flex_line(
        &mut self,
        nodes: &'nodes [Node],
        items: Vec<FlexItem<'nodes>>,
        style: Style,
        link: Option<usize>,
        line: &mut Line,
        gap: i32,
    ) {
        let count = items.len() as i32;
        let available = (line.right - line.left).max(0);
        let fits = i64::from((available - gap * (count - 1)).max(0));
        let total = items.iter().map(|item| i64::from(item.2)).sum::<i64>();
        let top = self.y;
        let mut bottom = top;
        let growth = items.iter().map(|item| i64::from(item.3)).sum::<i64>();
        let mut basis_used = 0i64;
        let mut growth_used = 0i64;
        let offset = |basis: i64, assigned: i64| -> i32 {
            if total > fits {
                (basis * fits / total) as i32
            } else if growth > 0 {
                (basis + (fits - total) * assigned / growth) as i32
            } else {
                basis as i32
            }
        };
        for (index, (node, first_child, basis, grow, _)) in items.into_iter().enumerate() {
            self.y = top;
            let start = line.left + gap * index as i32;
            let left = start + offset(basis_used, growth_used);
            basis_used += i64::from(basis);
            growth_used += i64::from(grow);
            let mut item = Line::new(left, start + offset(basis_used, growth_used));
            self.preceding = Some(preceding(nodes, node));
            self.items(
                std::slice::from_ref(node),
                style,
                link,
                &mut item,
                first_child,
                true,
            );
            self.preceding = None;
            self.finish_line(&mut item);
            bottom = bottom.max(self.y);
        }
        self.y = bottom;
    }

    fn container(&self) -> Container {
        self.containers.last().copied().unwrap_or(Container {
            x: 0,
            y: 0,
            width: self.viewport,
            height: None,
        })
    }

    /// Whether every command painted since `start` would leave the page
    /// sideways when moved, as a drawer translated out of view does.
    fn off_page(&self, start: usize, dx: i32, dy: i32) -> bool {
        let commands = &self.page.commands[start..];
        !commands.is_empty()
            && commands.iter().all(|command| {
                let rect = match command {
                    Paint::Fill(bounds, _)
                    | Paint::Text { bounds, .. }
                    | Paint::Image { bounds, .. }
                    | Paint::Control { bounds, .. } => bounds,
                };
                rect.x + dx + rect.width <= 0
                    || rect.x + dx >= self.viewport
                    || rect.y + dy + rect.height <= 0
            })
    }

    /// `overflow: hidden`: what was painted since `start` entirely outside
    /// the box is left out, such as the other panels of a sliding menu.
    /// Below the box counts only when its height is fixed.
    fn clip(&mut self, start: usize, bounds: Rect, fixed_height: bool) {
        let (left, right) = (bounds.x, bounds.x + bounds.width);
        let bottom = bounds.y + bounds.height;
        for command in &mut self.page.commands[start..] {
            let rect = match command {
                Paint::Fill(rect, _)
                | Paint::Text { bounds: rect, .. }
                | Paint::Image { bounds: rect, .. }
                | Paint::Control { bounds: rect, .. } => *rect,
            };
            if rect.width > 0
                && (rect.x >= right
                    || rect.x + rect.width <= left
                    || (fixed_height && rect.y >= bottom))
            {
                *command = Paint::Fill(
                    Rect {
                        x: 0,
                        y: 0,
                        width: 0,
                        height: 0,
                    },
                    Color(0, 0, 0),
                );
            }
        }
    }

    /// Removes what was painted since `start`, keeping command indices.
    fn hide(&mut self, start: usize) {
        for command in &mut self.page.commands[start..] {
            *command = Paint::Fill(
                Rect {
                    x: 0,
                    y: 0,
                    width: 0,
                    height: 0,
                },
                Color(0, 0, 0),
            );
        }
    }

    /// Moves the commands painted since `start`, unless that would push one
    /// off the page.
    fn shift(&mut self, start: usize, dx: i32, dy: i32) {
        if dx == 0 && dy == 0 {
            return;
        }
        fn bounds(command: &mut Paint) -> &mut Rect {
            match command {
                Paint::Fill(bounds, _)
                | Paint::Text { bounds, .. }
                | Paint::Image { bounds, .. }
                | Paint::Control { bounds, .. } => bounds,
            }
        }
        let fits = self.page.commands[start..].iter_mut().all(|command| {
            let rect = bounds(command);
            rect.x + dx >= 0
                && rect.y + dy >= 0
                && rect.y + dy + rect.height <= MAX_LAYOUT_EXTENT
                && rect.x + dx + rect.width <= MAX_LAYOUT_EXTENT
        });
        if fits {
            for command in &mut self.page.commands[start..] {
                let rect = bounds(command);
                rect.x += dx;
                rect.y += dy;
            }
        }
    }

    /// `position: fixed`, with scripts: placed against the viewport like an
    /// absolute box, and kept in place and on top while the page scrolls.
    fn fixed(
        &mut self,
        node: &'nodes Node,
        element: Element<'nodes>,
        mut style: Style,
        link: Option<usize>,
        line: &Line,
    ) {
        if style.inset[0].is_none() && style.inset[2].is_none() {
            style.inset[0] = Some(css::Width::Pixels(0));
        }
        style.position = Position::Absolute;
        style.fixed = false;
        let start = self.page.commands.len();
        let containers = std::mem::replace(
            &mut self.containers,
            vec![Container {
                x: 0,
                y: 0,
                width: self.viewport,
                height: Some(self.viewport_height),
            }],
        );
        let y = self.y;
        self.absolute(node, element, style, link, line);
        self.y = y;
        self.containers = containers;
        let end = self.page.commands.len();
        if end > start && self.page.fixed.len() < 256 {
            self.page.fixed.push((start, end));
        }
    }

    /// `position: absolute`: the box leaves the flow and sits against its
    /// nearest positioned ancestor. Boxes placed off the page or squeezed to
    /// one pixel are the usual "visually hidden" patterns and are skipped.
    fn absolute(
        &mut self,
        node: &'nodes Node,
        element: Element<'nodes>,
        mut style: Style,
        link: Option<usize>,
        line: &Line,
    ) {
        if self.absolute_depth >= 4 {
            return;
        }
        let container = self.container();
        let [top, right, bottom, left] = style.inset;
        let height = container.height.unwrap_or(0);
        let horizontal = style.padding[1] + style.padding[3] + style.border[1] + style.border[3];
        let width = if let Some(width) = style.width {
            let width = width.resolve(container.width);
            if style.border_box {
                width.max(horizontal)
            } else {
                width + horizontal
            }
        } else if let (Some(left), Some(right)) = (left, right) {
            container.width - left.resolve(container.width) - right.resolve(container.width)
        } else {
            // Shrink to fit, like a float.
            self.flex_basis(node, style, container.width)
                .min(container.width)
        };
        // Both `top` and `bottom` stretch the box to the container's height.
        if style.height.is_none()
            && let (Some(top), Some(bottom), Some(height)) = (top, bottom, container.height)
        {
            style.height = Some((height - top.resolve(height) - bottom.resolve(height)).max(0));
            style.border_box = true;
        }
        let squeezed = width <= 1 || style.height.is_some_and(|height| height <= 1);
        let x = match (left, right) {
            (Some(left), _) => container.x + left.resolve(container.width),
            (None, Some(right)) => {
                container.x + container.width - right.resolve(container.width) - width
            }
            _ => line.x,
        };
        let y = match (top, bottom) {
            (Some(top), _) => container.y + top.resolve(height),
            _ => self.y,
        };
        // Off-canvas drawers sit beside the page and slide in with a transform.
        let [tx, ty] = style.translate;
        let x = x + tx.map_or(0, |value| value.resolve(width));
        let y = y + ty.map_or(0, |value| value.resolve(height));
        style.translate = [None; 2];
        if squeezed || x < 0 || y < 0 || x >= self.viewport || width > 8192 {
            return;
        }
        style.position = Position::Relative;
        style.inset = [None; 4];
        style.width = Some(css::Width::Pixels(width));
        style.border_box = true;
        style.max_width = None;
        style.margin = [Some(0); 4];
        if style.display == Display::Inline {
            style.display = Display::Block;
        }
        let saved = self.y;
        let start = self.page.commands.len();
        self.y = y;
        self.absolute_depth += 1;
        let mut own = Line::new(x, x + width);
        self.element(node, element, style, link, &mut own, false);
        self.finish_line(&mut own);
        self.absolute_depth -= 1;
        // With only `bottom`, the box ends that far above the container's
        // end. Without a declared height, the container ends where its
        // content painted so far ends, as with captions over a photo.
        if top.is_none()
            && let Some(bottom) = bottom
        {
            let end = match container.height {
                Some(height) => container.y + height - bottom.resolve(height),
                None => saved - bottom.resolve(0),
            };
            let box_height = self.y - y;
            if end - box_height >= container.y {
                self.shift(start, 0, end - self.y);
            }
        }
        self.y = saved;
    }

    /// CSS Grid: items fill columns row by row, or go where `grid-column`,
    /// `grid-row` or `grid-area` say. Each row is as tall as its tallest item.
    fn grid(&mut self, nodes: &'nodes [Node], style: Style, link: Option<usize>, line: &mut Line) {
        const MAX_ITEMS: usize = 512;
        let available = (line.right - line.left).max(0);
        let gap = style.gap.min(available / 2);
        let row_gap = style.row_gap.unwrap_or(style.gap);
        let tracks = match (style.grid_columns, style.grid_areas) {
            (Some(tracks), _) => tracks.expand(available, gap),
            (None, Some(areas)) => {
                vec![grid::Track::Fraction(100); usize::from(areas.columns.max(1))]
            }
            (None, None) => vec![grid::Track::Fraction(100)],
        };
        let count = tracks.len().max(1);
        let mut first_child = true;
        // (node, style, first child, row, column, row span, column span)
        let mut items = Vec::new();
        let mut taken: Vec<Vec<bool>> = Vec::new();
        let mut cursor = (0usize, 0usize);
        for (index, node) in nodes.iter().enumerate() {
            if items.len() == MAX_ITEMS {
                break;
            }
            let (item_style, first) = match node {
                Node::Text(text) if text.trim_matches(html_space).is_empty() => continue,
                Node::Element { name, attrs, .. } => {
                    let element = Element {
                        name,
                        attrs,
                        first_child,
                        before: Before::Nodes(&nodes[..index]),
                    };
                    first_child = false;
                    if matches!(
                        name.as_str(),
                        "head" | "style" | "script" | "template" | "title"
                    ) {
                        continue;
                    }
                    let item_style = self.sheet.style(element, &self.ancestors, style);
                    if item_style.display == Display::None {
                        continue;
                    }
                    if item_style.position == Position::Absolute {
                        self.absolute(node, element, item_style, link, line);
                        continue;
                    }
                    (item_style, element.first_child)
                }
                Node::Text(_) => (style, first_child),
            };
            let area = style
                .grid_areas
                .zip((item_style.grid_area != 0).then_some(item_style.grid_area))
                .and_then(|(areas, key)| areas.find(key));
            let (row, row_span, column, column_span) = if let Some(area) = area {
                (
                    Some(area.0),
                    area.1,
                    Some(area.2.min(count - 1)),
                    area.3.min(count),
                )
            } else {
                let (column, column_span) = item_style.grid_column.resolve(count);
                let (row, row_span) = item_style.grid_row.resolve(64);
                (row, row_span, column, column_span)
            };
            let column_span = column_span.min(count - column.unwrap_or(0));
            let free = |taken: &Vec<Vec<bool>>, row: usize, column: usize| {
                (row..row + row_span).all(|row| {
                    (column..column + column_span)
                        .all(|column| !taken.get(row).is_some_and(|cells| cells[column]))
                })
            };
            let (row, column) = match (row, column) {
                (Some(row), Some(column)) => (row, column),
                (Some(row), None) => {
                    let column = (0..=count - column_span)
                        .find(|&column| free(&taken, row, column))
                        .unwrap_or(0);
                    (row, column)
                }
                (None, fixed) => {
                    // Auto-placement moves forward through the rows.
                    let (mut row, mut column) = cursor;
                    loop {
                        let candidate = fixed.unwrap_or(column);
                        if fixed.is_some_and(|fixed| fixed < column) {
                            row += 1;
                            column = 0;
                            continue;
                        }
                        if candidate + column_span <= count && free(&taken, row, candidate) {
                            column = candidate;
                            break;
                        }
                        column += 1;
                        if column + column_span > count {
                            row += 1;
                            column = 0;
                        }
                        if row > MAX_ITEMS * 2 {
                            break;
                        }
                    }
                    cursor = (row, column + column_span);
                    (row, column)
                }
            };
            for cells_row in row..row + row_span {
                while taken.len() <= cells_row {
                    taken.push(vec![false; count]);
                }
                for cell in &mut taken[cells_row][column..column + column_span] {
                    *cell = true;
                }
            }
            items.push((node, item_style, first, row, column, row_span, column_span));
        }
        if items.is_empty() {
            return;
        }
        // `auto` columns take the widest single-column item.
        let mut content = vec![0; count];
        for (index, track) in tracks.iter().enumerate() {
            if *track == grid::Track::Auto {
                for item in items.iter().filter(|item| item.4 == index && item.6 == 1) {
                    let basis = self.flex_basis(item.0, item.1, available);
                    content[index] = content[index].max(basis);
                }
            }
        }
        let widths = grid::columns(&tracks, available, gap, |index| content[index]);
        let mut lefts = Vec::with_capacity(count);
        let mut x = line.left;
        for width in &widths {
            lefts.push(x);
            x += width + gap;
        }
        items.sort_by_key(|item| (item.3, item.4));
        let rows = items.iter().map(|item| item.3 + item.5).max().unwrap_or(0);
        let top = self.y;
        let mut row_end = vec![top; rows];
        let mut next = 0;
        for row in 0..rows {
            let row_top = if row == 0 {
                top
            } else {
                (row_end[row - 1] + row_gap).min(MAX_LAYOUT_EXTENT)
            };
            row_end[row] = row_end[row].max(row_top);
            while let Some(&(node, _, first, start, column, row_span, column_span)) =
                items.get(next)
                && start == row
            {
                next += 1;
                let left = lefts[column];
                let right = lefts[column + column_span - 1] + widths[column + column_span - 1];
                self.y = row_top;
                let mut cell = Line::new(left, right.max(left));
                self.preceding = Some(preceding(nodes, node));
                self.items(
                    std::slice::from_ref(node),
                    style,
                    link,
                    &mut cell,
                    first,
                    true,
                );
                self.preceding = None;
                self.finish_line(&mut cell);
                let end = row + row_span - 1;
                row_end[end] = row_end[end].max(self.y);
            }
        }
        self.y = row_end.last().copied().unwrap_or(top);
    }

    /// A row with `overflow: hidden` whose items do not fit: a carousel or a
    /// scrolling strip without its script. Items keep their size and those
    /// past the edge stay hidden. Slides sized by their content, as script
    /// carousels leave them, take the whole row, so the first one shows.
    fn clipped_row(
        &mut self,
        nodes: &'nodes [Node],
        items: Vec<(&'nodes Node, bool, i32, i32, bool)>,
        style: Style,
        link: Option<usize>,
        line: &mut Line,
        gap: i32,
    ) {
        let top = self.y;
        let mut bottom = top;
        let mut left = line.left;
        for (node, first, basis, _, sized) in items {
            if left >= line.right {
                break;
            }
            let width = if sized { basis } else { line.right - left };
            self.y = top;
            let mut item = Line::new(left, (left + width).min(line.right));
            self.preceding = Some(preceding(nodes, node));
            self.items(
                std::slice::from_ref(node),
                style,
                link,
                &mut item,
                first,
                true,
            );
            self.preceding = None;
            self.finish_line(&mut item);
            bottom = bottom.max(self.y);
            left += width + gap;
        }
        self.y = bottom;
    }

    fn flex_basis(&mut self, node: &Node, style: Style, available: i32) -> i32 {
        let padding = style.padding[1] + style.padding[3];
        let outer = |size: i32| {
            if style.border_box {
                size.max(padding)
            } else {
                size + padding
            }
        };
        let mut width = if style.zero_basis {
            padding
        } else if let Some(width) = style.width {
            outer(width.resolve(available))
        } else if let Some(replaced) = self.replaced_width(node) {
            replaced + padding
        } else {
            // Approximates the max-content width with the longest of the first
            // lines, so a column that starts with a short label still gets
            // its share of the row.
            let contents = crate::render_text(std::slice::from_ref(node));
            let widest = contents
                .lines()
                .take(16)
                .map(|line| {
                    let sample: String = line.chars().take(256).collect();
                    if sample.is_empty() {
                        0
                    } else {
                        (self.measure)(&sample, style.size, style.face()).clamp(0, 8192)
                    }
                })
                .max()
                .unwrap_or(0);
            // Logos often sit next to hidden text, so images inside count too.
            let mut images = 0;
            self.widest_image(node, 0, &mut images);
            widest.max(images) + padding
        };
        if let Some(max) = style.max_width {
            width = width.min(outer(max.resolve(available)));
        }
        width + style.margin[1].unwrap_or(0) + style.margin[3].unwrap_or(0)
    }

    /// Intrinsic width of an `<img>` with a decoded bitmap or an inline `<svg>`.
    fn replaced_width(&self, node: &Node) -> Option<i32> {
        let Node::Element { name, attrs, .. } = node else {
            return None;
        };
        match name.as_str() {
            "img" => {
                let index = assets::image_source(attrs).and_then(|src| self.image_keys.get(src))?;
                let bitmap = self.page.images.get(*index)?;
                let hint = css::attr(attrs, "width")
                    .and_then(|value| value.trim().parse::<i32>().ok())
                    .filter(|value| (1..=8192).contains(value));
                Some(hint.unwrap_or(bitmap.width as i32))
            }
            "svg" => {
                let key = svg::key(node)?;
                self.image_keys
                    .contains_key(&key)
                    .then(|| svg::size(attrs).0)
            }
            _ => None,
        }
    }

    fn widest_image(&self, node: &Node, depth: usize, widest: &mut i32) {
        if let Some(width) = self.replaced_width(node) {
            *widest = (*widest).max(width);
        } else if let Node::Element { children, .. } = node
            && depth < 8
        {
            for child in children.iter().take(64) {
                self.widest_image(child, depth + 1, widest);
            }
        }
    }

    fn control(&mut self, control: Control, style: Style, line: &mut Line) {
        let available = (line.right - line.left).max(1);
        let default_width = if control.kind.is_text() { 240 } else { 104 };
        let width = style
            .width
            .map_or(default_width, |width| width.resolve(available))
            .min(available)
            .max(1);
        let height = style.height.map_or(30, |height| height.clamp(24, 120));
        let [margin_top, _, margin_bottom, margin_left] = style.margin;
        let margin_top = margin_top.unwrap_or(0);
        let margin_bottom = margin_bottom.unwrap_or(0);
        let margin_left = margin_left.unwrap_or(0);
        let block = style.display == Display::Block;
        if block || (line.x > line.left && width + 8 > line.right - line.x) {
            self.finish_line(line);
        }
        if block && margin_top > 0 {
            self.advance(margin_top);
        }
        let x = if block {
            (line.left + margin_left.max(0)).min(line.right)
        } else {
            (line.x + if line.x > line.left { 8 } else { 0 }).min(line.right)
        };
        let bounds = Rect {
            x,
            y: self.y,
            width,
            height,
        };
        let index = self.page.controls.len();
        self.page.controls.push(control);
        line.first.get_or_insert(self.page.commands.len());
        self.page.commands.push(Paint::Control {
            bounds,
            control: index,
        });
        line.x = (x + width).min(line.right);
        line.height = line.height.max(bounds.height);
        line.pending_space = false;
        if block {
            self.finish_line(line);
            if margin_bottom > 0 {
                self.advance(margin_bottom);
            }
        }
    }

    fn image(&mut self, index: usize, style: Style, link: Option<usize>, line: &mut Line) {
        let bitmap = &self.page.images[index];
        let available = (line.right - line.left).max(1);
        let wanted = style
            .width
            .map_or(bitmap.width as i32, |width| width.resolve(available))
            .max(1);
        let width = wanted.min(available);
        // Keep the aspect ratio when the line is narrower than the image.
        let height = style.height.map_or(
            (i64::from(bitmap.height) * i64::from(width) / i64::from(bitmap.width)) as i32,
            |height| (i64::from(height) * i64::from(width) / i64::from(wanted)) as i32,
        );
        let height = height.max(1);
        if style.display == Display::Block || line.x > line.left && width > line.right - line.x {
            self.finish_line(line);
        }
        line.place(self.page.commands.len(), style.align);
        self.page.commands.push(Paint::Image {
            bounds: Rect {
                x: line.x,
                y: self.y,
                width,
                height,
            },
            bitmap: index,
            link,
            tint: None,
        });
        line.x = (line.x + width).min(line.right);
        line.height = line.height.max(height);
        line.pending_space = false;
        if style.display == Display::Block {
            self.finish_line(line);
        }
    }

    fn placeholder(&mut self, style: Style, width: i32, height: i32, line: &mut Line) {
        let available = (line.right - line.left).max(1);
        let wanted = style
            .width
            .map_or(width, |value| value.resolve(available))
            .max(1);
        let shown = wanted.min(available);
        let height = style.height.unwrap_or(height);
        let height =
            (i64::from(height) * i64::from(shown) / i64::from(wanted)).clamp(1, 8192) as i32;
        if style.display == Display::Block || line.x > line.left && shown > line.right - line.x {
            self.finish_line(line);
        }
        self.page.commands.push(Paint::Fill(
            Rect {
                x: line.x,
                y: self.y,
                width: shown,
                height,
            },
            Color(220, 220, 220),
        ));
        line.x = (line.x + shown).min(line.right);
        line.height = line.height.max(height);
        line.pending_space = false;
        if style.display == Display::Block {
            self.finish_line(line);
        }
    }

    fn text(&mut self, mut text: &str, style: Style, link: Option<usize>, line: &mut Line) {
        if style.hide_text {
            return;
        }
        while !text.is_empty() {
            let trimmed = text.trim_start_matches(html_space);
            line.pending_space |= trimmed.len() != text.len();
            if trimmed.is_empty() {
                break;
            }
            let end = trimmed.find(html_space).unwrap_or(trimmed.len());
            let mut word = &trimmed[..end];
            // Keep individual font measurements and raster surfaces bounded.
            while let Some((split, _)) = word.char_indices().nth(256) {
                self.word(&word[..split], style, link, line);
                word = &word[split..];
            }
            self.word(word, style, link, line);
            text = &trimmed[end..];
        }
    }

    fn word(&mut self, word: &str, style: Style, link: Option<usize>, line: &mut Line) {
        let sanitized;
        let word = if word.contains('\0') {
            sanitized = word.replace('\0', "\u{fffd}");
            &sanitized
        } else {
            word
        };
        let width = (self.measure)(word, style.size, style.face()).clamp(0, i32::MAX / 4);
        let mut gap = if line.pending_space && line.x > line.left {
            (self.measure)(" ", style.size, style.face()).clamp(0, i32::MAX / 4)
        } else {
            0
        };
        if line.x > line.left && width + gap > line.right - line.x {
            self.finish_line(line);
            gap = 0;
        }
        let height = line_height(style.size);
        // With a custom line-height, the glyph box is centered in the line box.
        let (leading, line_box) = style.line_height.map_or((0, height), |value| {
            let line_box = value.resolve(style.size);
            ((line_box - height) / 2, line_box)
        });
        let bounds = Rect {
            x: line.x + gap,
            // A tight line-height moves glyphs up; the page never starts above 0.
            y: (self.y + leading).max(0),
            width,
            height,
        };
        line.x = (bounds.x + width).min(line.right);
        line.height = line.height.max(line_box);
        line.pending_space = false;
        line.place(self.page.commands.len(), style.align);
        self.page.commands.push(Paint::Text {
            bounds,
            value: word.to_owned(),
            size: style.size,
            color: style.color,
            link,
            underline: style.underline.unwrap_or(link.is_some()),
            bold: style.bold,
            italic: style.italic,
            family: style.family,
        });
    }
}

fn line_height(size: u16) -> i32 {
    i32::from(size) * 3 / 2
}

#[cfg(test)]
mod tests {
    use super::{forms::ControlKind, *};

    fn page(source: &str, width: i32) -> Page {
        layout(&crate::parse(source).unwrap(), width, |text, _| {
            text.chars().count() as i32 * 5
        })
    }

    fn texts(page: &Page) -> Vec<(&str, Rect, bool)> {
        page.commands
            .iter()
            .filter_map(|command| match command {
                Paint::Text {
                    value,
                    bounds,
                    bold,
                    ..
                } => Some((value.as_str(), *bounds, *bold)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn aligns_lines_and_marks_bold_text() {
        let page = page(
            "<p style='text-align:center;margin:0'>ab</p>
             <p style='text-align:right;margin:0'>cd <b>ef</b></p>
             <h3 style='font-weight:400'>gh</h3>",
            100,
        );
        let texts = texts(&page);
        // 10 px words in a 100 px line: centered at 45, right-aligned ends at 100.
        assert_eq!(texts[0].1.x, 45);
        assert_eq!(texts[2].1.x + texts[2].1.width, 100);
        assert!(texts[2].2 && !texts[1].2);
        assert!(!texts[3].2, "font-weight 400 overrides the h3 default");
    }

    #[test]
    fn line_height_sets_the_line_box_and_centers_the_glyphs() {
        let page = page(
            "<p style='line-height:40px;margin:0;font-size:16px'>a<br>b</p>",
            100,
        );
        let texts = texts(&page);
        assert_eq!(texts[1].1.y - texts[0].1.y, 40);
        assert_eq!(texts[0].1.y, (40 - 24) / 2);
        assert_eq!(page.height, 80);
        // line-height: 1 gives 16 px lines, so glyphs start 4 px above each box.
        let tight = super::tests::page("<p style='line-height:1;margin:0'>a<br>b</p>", 100);
        assert!(
            tight.validate(),
            "a tight first line must not leave the page"
        );
        let tight_texts = super::tests::texts(&tight);
        assert_eq!((tight_texts[0].1.y, tight_texts[1].1.y), (0, 12));
    }

    fn position(page: &Page, word: &str) -> (i32, i32) {
        let bounds = texts(page)
            .into_iter()
            .find(|text| text.0 == word)
            .unwrap_or_else(|| panic!("{word} missing"))
            .1;
        (bounds.x, bounds.y)
    }

    #[test]
    fn grid_places_items_in_columns_rows_and_areas() {
        let page = page(
            "<style>.g{display:grid;grid-template-columns:100px 1fr;gap:10px 20px}\
             .w{grid-column:1/-1}</style>\
             <div class=g><p style=margin:0>a</p><p style=margin:0>b</p>\
             <p class=w style=margin:0>c</p><p style=margin:0>d</p></div>",
            300,
        );
        assert_eq!(position(&page, "a"), (0, 0));
        assert_eq!(position(&page, "b"), (120, 0));
        let (x, y) = position(&page, "c");
        assert_eq!(x, 0);
        assert!(y > 10, "row gap: {y}");
        assert!(position(&page, "d").1 > y);

        let areas = super::tests::page(
            "<style>.g{display:grid;grid-template-areas:'a a' 'b c'}\
             .x{grid-area:a}.y{grid-area:c}</style>\
             <div class=g><span class=y>y</span><span class=x>x</span><span>z</span></div>",
            200,
        );
        assert_eq!(position(&areas, "x"), (0, 0));
        let (yx, yy) = position(&areas, "y");
        assert_eq!(yx, 100);
        // The unnamed item fills the free cell left of `c`.
        assert_eq!(position(&areas, "z"), (0, yy));
    }

    #[test]
    fn absolute_boxes_leave_the_flow_and_hidden_ones_are_skipped() {
        let page = page(
            "<div style='position:relative;height:100px;margin:0'>\
             <span style='position:absolute;right:0;bottom:0;width:20px'>fim</span>\
             <span style='position:absolute;left:-9999px'>oculto</span>\
             <span style='position:absolute;width:1px;height:1px;overflow:hidden'>leitor</span>\
             <p style=margin:0>fluxo</p></div>",
            200,
        );
        // Out of flow: the paragraph starts at the top of the container.
        assert_eq!(position(&page, "fluxo"), (0, 0));
        let (x, y) = position(&page, "fim");
        assert_eq!(x, 200 - 20);
        assert!(y > 50, "bottom-aligned: {y}");
        assert!(
            texts(&page)
                .iter()
                .all(|text| text.0 != "oculto" && text.0 != "leitor")
        );
        assert!(page.validate());
    }

    #[test]
    fn sibling_combinators_and_fixed_drawers_follow_script_classes() {
        let html = |opened: &str| {
            format!(
                "<style>#cortina.aberta + #gaveta {{ transform: translateX(0) }}
                 #gaveta {{ position: fixed; top: 0; left: 0; width: 200px; transform: translateX(-200px) }}
                 p ~ .depois {{ color: rgb(200, 0, 0) }}</style>
                 <div id=cortina class='{opened}'></div><nav id=gaveta>Seções</nav>
                 <p>a</p><span>b</span><span class=depois>c</span>"
            )
        };
        let render = |html: &str| {
            let assets = Assets {
                scripting: true,
                viewport_height: 600,
                ..Assets::default()
            };
            layout_with_assets(&crate::parse(html).unwrap(), assets, 800, |word, _, _| {
                word.len() as i32 * 8
            })
        };
        let text = |page: &Page, word: &str| {
            page.commands
                .iter()
                .position(|command| matches!(command, Paint::Text { value, .. } if value == word))
        };
        let closed = render(&html(""));
        assert!(text(&closed, "Seções").is_none());
        let open = render(&html("aberta"));
        let index = text(&open, "Seções").expect("drawer shown");
        assert!(
            open.fixed
                .iter()
                .any(|&(start, end)| (start..end).contains(&index))
        );
        assert!(open.commands.iter().any(|command| matches!(command,
            Paint::Text { value, color, .. } if value == "c" && *color == Color(200, 0, 0))));
        assert!(open.commands.iter().any(|command| matches!(command,
            Paint::Text { value, color, .. } if value == "b" && *color != Color(200, 0, 0))));
    }

    #[test]
    fn clipped_rows_that_overflow_show_only_what_fits() {
        let slides = "<ul style='display:flex;overflow:hidden;margin:0;padding:0'>\
            <li>primeiro slide com um titulo longo</li><li>segundo slide com outro titulo</li></ul>";
        let page = page(slides, 200);
        let words: Vec<&str> = texts(&page).into_iter().map(|text| text.0).collect();
        assert!(
            words.contains(&"primeiro") && !words.contains(&"segundo"),
            "{words:?}"
        );
        // The same row with room for both keeps both.
        let fitting = super::tests::page(
            &slides
                .replace("titulo longo", "x")
                .replace("com outro titulo", ""),
            400,
        );
        let words: Vec<&str> = texts(&fitting).into_iter().map(|text| text.0).collect();
        assert!(
            words.contains(&"primeiro") && words.contains(&"segundo"),
            "{words:?}"
        );
    }

    #[test]
    fn relative_offsets_move_the_box_without_moving_the_flow() {
        let page = page(
            "<p style='position:relative;top:5px;left:10px;margin:0'>um</p><p style=margin:0>dois</p>",
            200,
        );
        assert_eq!(position(&page, "um"), (10, 5));
        assert_eq!(position(&page, "dois").1, line_height(16));
    }

    #[test]
    fn borders_take_space_and_paint_each_side() {
        let page = page(
            "<div style='border:2px solid #f00;border-left:none;padding:1px;width:20px'>a</div>",
            100,
        );
        let red: Vec<Rect> = page
            .commands
            .iter()
            .filter_map(|command| match command {
                Paint::Fill(bounds, Color(255, 0, 0)) => Some(*bounds),
                _ => None,
            })
            .collect();
        assert_eq!(red.len(), 3, "{red:?}");
        let text = texts(&page)[0].1;
        assert_eq!((text.x, text.y), (1, 3));
        // 20 px content + 1 px padding on each side, then the 2 px right border.
        assert!(red.iter().any(|side| side.x == 22 && side.width == 2));
    }

    #[test]
    fn style_attributes_resolve_viewport_units_and_calc() {
        let page = page(
            "<div style='width: calc(50vw - 10px); height: 10px; background: red'></div>",
            300,
        );
        assert!(page.commands.iter().any(|command| matches!(
            command,
            Paint::Fill(bounds, Color(255, 0, 0)) if bounds.width == 140
        )));
    }

    #[test]
    fn opacity_and_rgba_backgrounds_set_command_alpha() {
        let page = page(
            "<div style='opacity:0.5'><div style='height:10px;background:rgba(0,0,0,0.5)'></div>texto</div>\
             <div style='height:10px;background:#00ff0080'></div><p>opaco</p>",
            200,
        );
        let alpha: Vec<(String, u8)> = page
            .commands
            .iter()
            .zip(&page.alpha)
            .map(|(command, alpha)| {
                let name = match command {
                    Paint::Fill(_, color) => format!("{color:?}"),
                    Paint::Text { value, .. } => value.clone(),
                    _ => String::new(),
                };
                (name, *alpha)
            })
            .collect();
        // Opacity paints like a positioned box with z-index 0: after the flow.
        let mut alpha = alpha;
        alpha.sort();
        assert_eq!(
            alpha,
            [
                ("Color(0, 0, 0)".into(), 64),
                ("Color(0, 255, 0)".into(), 128),
                ("opaco".into(), 255),
                ("texto".into(), 128),
            ]
        );
    }

    #[test]
    fn z_index_paints_raised_boxes_last_and_wins_clicks() {
        let page = page(
            "<div style='position:relative'>\
               <div style='position:absolute;top:0;left:0;width:50px;height:20px;z-index:10;background:blue'><a href=menu>menu</a></div>\
               <div style='position:absolute;top:0;left:0;width:50px;height:20px;z-index:2;background:green'></div>\
               <div style='height:20px;background:red'><a href=page>page</a></div>\
             </div>",
            200,
        );
        let fills: Vec<Color> = page
            .commands
            .iter()
            .filter_map(|command| match command {
                Paint::Fill(bounds, color) if bounds.width > 0 => Some(*color),
                _ => None,
            })
            .collect();
        assert_eq!(
            fills,
            [Color(255, 0, 0), Color(0, 128, 0), Color(0, 0, 255)]
        );
        assert_eq!(page.link_at(2, 5), Some("menu"));
    }

    #[test]
    fn noscript_is_inert_when_scripts_run() {
        let html = "<noscript><style>body{opacity:0}</style><p>sem js</p></noscript><p>texto</p>";
        let nodes = crate::parse(html).unwrap();
        let text = |scripting| {
            let assets = Assets {
                scripting,
                ..Assets::default()
            };
            layout_with_assets(&nodes, assets, 300, |word, _, _| word.len() as i32 * 5)
                .commands
                .iter()
                .filter_map(|command| match command {
                    Paint::Text { value, .. } => Some(value.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join(" ")
        };
        assert_eq!(text(true), "texto");
        // Without scripts the fallback shows.
        assert_eq!(text(false), "sem js texto");
    }

    #[test]
    fn wrapping_rows_move_items_that_do_not_fit_to_a_new_line() {
        let page = page(
            "<div style='display:flex;flex-wrap:wrap;column-gap:10px;row-gap:4px;width:100px'>\
             <div style='width:60px;height:10px;background:red'></div>\
             <div style='width:60px;height:10px;background:red'></div>\
             <div style='width:30px;height:10px;background:red'></div></div>",
            300,
        );
        let boxes: Vec<Rect> = page
            .commands
            .iter()
            .filter_map(|command| match command {
                Paint::Fill(bounds, Color(255, 0, 0)) => Some(*bounds),
                _ => None,
            })
            .collect();
        assert_eq!(
            boxes,
            [
                Rect {
                    x: 0,
                    y: 0,
                    width: 60,
                    height: 10
                },
                Rect {
                    x: 0,
                    y: 14,
                    width: 60,
                    height: 10
                },
                Rect {
                    x: 70,
                    y: 14,
                    width: 30,
                    height: 10
                },
            ]
        );
    }

    #[test]
    fn masks_tint_icons_and_background_images_keep_their_size() {
        let icon = "data:image/svg+xml;charset=utf8,%3Csvg%20viewBox%3D%220%200%2024%2024%22%3E%3C%2Fsvg%3E";
        let html = format!(
            "<style>.arrow{{display:block;width:30px;height:30px;background-color:#1e4c9a;\
             -webkit-mask:url({icon}) no-repeat center}}\
             .lost{{display:block;width:10px;height:10px;background:red;mask-image:url(missing.svg)}}\
             .bg{{display:block;width:40px;height:20px;background:url('{icon}') right bottom/10px}}</style>\
             <span class=arrow></span><span class=lost></span><span class=bg></span>"
        );
        let nodes = crate::parse(&html).unwrap();
        let mut assets = Assets::default();
        assets.images.push(Bitmap {
            width: 48,
            height: 48,
            rgba: vec![0; 48 * 48 * 4],
        });
        assets.css_images.insert(
            assets::css_image_key(icon),
            assets::CssImage {
                bitmap: 0,
                width: 24,
                height: 24,
            },
        );
        let page = layout_with_assets(&nodes, assets, 300, |word, _, _| word.len() as i32 * 5);
        let images: Vec<_> = page
            .commands
            .iter()
            .filter_map(|command| match command {
                Paint::Image { bounds, tint, .. } => Some((*bounds, *tint)),
                _ => None,
            })
            .collect();
        // The mask centers the 24px icon in its 30px box, in the background color.
        assert_eq!(
            images[0].0,
            Rect {
                x: 3,
                y: 3,
                width: 24,
                height: 24
            }
        );
        assert_eq!(images[0].1, Some(Color(30, 76, 154)));
        // The background image sits at the bottom right, at 10px.
        assert_eq!(
            images[1].0,
            Rect {
                x: 30,
                y: 50,
                width: 10,
                height: 10
            }
        );
        assert_eq!(images[1].1, None);
        assert_eq!(images.len(), 2);
        // No solid squares: the masked fills are gone, and the unloaded mask
        // leaves nothing rather than a red block.
        assert!(!page.commands.iter().any(|command| matches!(
            command,
            Paint::Fill(bounds, _) if bounds.width > 0
        )));
    }

    #[test]
    fn external_styles_preserve_document_order_and_missing_images_show_alt_text() {
        let nodes = crate::parse("<style>p{color:red}</style><link rel=stylesheet href=style.css><p>texto</p><img src=pixel.png><img src=absent.png alt=ausente>").unwrap();
        let mut assets = Assets::default();
        assets
            .styles
            .insert("style.css".into(), "p{color:green}".into());
        assets.images.push(Bitmap {
            width: 1,
            height: 1,
            rgba: vec![0, 0, 255, 255],
        });
        assets.image_keys.insert("pixel.png".into(), 0);
        let page = layout_with_assets(&nodes, assets, 300, |word, _, _| word.len() as i32 * 5);
        assert!(matches!(
            page.commands[0],
            Paint::Text {
                color: Color(0, 128, 0),
                ..
            }
        ));
        assert!(matches!(page.commands[1], Paint::Image { bitmap: 0, .. }));
        assert!(matches!(&page.commands[2], Paint::Text { value, .. } if value == "ausente"));
    }

    #[test]
    fn flex_rows_and_columns_place_children_with_a_gap() {
        for (direction, expected) in [("row", (52, 0)), ("column", (0, 29))] {
            let page = page(
                &format!(
                    "<div style='display:flex;gap:5px;flex-direction:{direction}'><span style='flex:1'>a</span><span style='flex:1'>b</span></div>"
                ),
                100,
            );
            assert!(
                matches!(page.commands[1], Paint::Text { bounds, .. } if (bounds.x, bounds.y) == expected)
            );
        }
    }

    #[test]
    fn flex_grow_leaves_fixed_items_at_their_basis() {
        let page = page(
            "<div style='display:flex;gap:10px'><div style='width:20px'>a</div><div style='flex:1;background-color:red'>b</div><div style='flex:2;background-color:blue'>c</div></div>",
            100,
        );
        let widths: Vec<_> = page
            .commands
            .iter()
            .filter_map(|command| {
                if let Paint::Fill(bounds, _) = command {
                    Some((bounds.x, bounds.width))
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(widths, [(30, 20), (60, 40)]);
    }

    #[test]
    fn keyboard_focus_visits_a_link_once_and_supports_get_form_controls() {
        let page = page(
            "<a href='/next'>More words</a><form action='/search'><input name=q><input type=password name=secret><button>Search</button></form><form method=post><input name=excluded></form>",
            500,
        );
        assert_eq!(page.forms.len(), 1);
        assert_eq!(page.controls.len(), 2);
        assert_eq!(page.controls[0].name, "q");
        assert_eq!(page.controls[1].kind, ControlKind::Submit);
        assert_eq!(
            page.focus_order()
                .into_iter()
                .map(|(focus, _)| focus)
                .collect::<Vec<_>>(),
            [Focus::Link(0), Focus::Control(0), Focus::Control(1)]
        );
    }

    #[test]
    fn scripting_pages_expose_text_password_and_submit_controls_with_handles() {
        let mut nodes =
            crate::parse("<form method=post><input type=email name=login placeholder=Email><input type=password name=passwd><input type=submit value=Next></form><textarea name=note>hi</textarea>")
                .unwrap();
        // Attach internal handle and live value attributes as Document::export does.
        fn tag_handles(nodes: &mut [Node], next: &mut u32) {
            for node in nodes {
                if let Node::Element {
                    name,
                    attrs,
                    children,
                } = node
                {
                    if matches!(name.as_str(), "input" | "textarea") {
                        attrs.push((forms::HANDLE_ATTRIBUTE.into(), next.to_string()));
                        if *next == 1 {
                            attrs.push((forms::VALUE_ATTRIBUTE.into(), "alice@example.com".into()));
                        }
                        *next += 1;
                    }
                    tag_handles(children, next);
                }
            }
        }
        let mut next = 1;
        tag_handles(&mut nodes, &mut next);
        let assets = Assets {
            scripting: true,
            ..Assets::default()
        };
        let page = layout_with_assets(&nodes, assets, 500, |word, _, _| word.len() as i32 * 8);
        assert!(page.validate());
        assert_eq!(page.controls.len(), 4);
        assert_eq!(page.controls[0].kind, ControlKind::Text);
        assert_eq!(page.controls[0].value, "alice@example.com");
        assert_eq!(page.controls[0].handle, Some(1));
        assert_eq!(page.controls[1].kind, ControlKind::Password);
        assert_eq!(page.controls[1].handle, Some(2));
        assert_eq!(page.controls[2].kind, ControlKind::Submit);
        assert_eq!(page.controls[2].label, "Next");
        assert_eq!(page.controls[3].kind, ControlKind::Text);
        assert_eq!(page.controls[3].value, "hi");
    }

    #[test]
    fn applies_specificity_source_order_inline_styles_and_inheritance() {
        let page = page(
            "<style>
                #card { color: red; }
                div.note { color: blue; }
                .note { font-size: 20px; }
                .note { font-size: 22px; }
                .hidden { display: none; }
             </style>
             <div id=card class=note><span>herdado</span>
               <span style='color: #123'>direto</span>
               <p class=hidden>oculto</p>
             </div>",
            300,
        );
        let entries: Vec<_> = page
            .commands
            .iter()
            .filter_map(|command| match command {
                Paint::Text {
                    value, color, size, ..
                } => Some((value.as_str(), *color, *size)),
                Paint::Fill(..) | Paint::Image { .. } | Paint::Control { .. } => None,
            })
            .collect();
        assert_eq!(
            entries,
            [
                ("herdado", Color(255, 0, 0), 22),
                ("direto", Color(17, 34, 51), 22),
            ]
        );
    }

    #[test]
    fn descendant_can_match_a_farther_ancestor_and_first_child_counts_hidden_siblings() {
        let page = page(
            "<style>
                .outer > .middle .target { color: green; }
                .outer .target:first-child { color: red; }
                .outer #target#target { color: blue; }
             </style>
             <section class=outer>
               <div class=middle><div><div class=middle>
                 <span style='display: none'>oculto</span>
                 <span class=target>verde</span>
                 <span class=target id=target>azul</span>
               </div></div></div>
             </section>",
            400,
        );
        let text: Vec<_> = page
            .commands
            .iter()
            .filter_map(|command| match command {
                Paint::Text { value, color, .. } => Some((value.as_str(), *color)),
                Paint::Fill(..) | Paint::Image { .. } | Paint::Control { .. } => None,
            })
            .collect();
        assert_eq!(
            text,
            [("verde", Color(0, 128, 0)), ("azul", Color(0, 0, 255)),]
        );
    }

    #[test]
    fn resolves_box_sizing_percentages_and_automatic_margins() {
        let page = page(
            "<div style='width:50%;max-width:90px;margin:2px auto;padding:4px 10px;height:12px;background-color:red'></div>
             <div style='width:50%;max-width:90px;margin:2px auto;padding:4px 10px;height:12px;box-sizing:border-box;background-color:blue'></div>",
            200,
        );
        assert_eq!(
            page.commands,
            [
                Paint::Fill(
                    Rect {
                        x: 45,
                        y: 2,
                        width: 110,
                        height: 20
                    },
                    Color(255, 0, 0)
                ),
                Paint::Fill(
                    Rect {
                        x: 55,
                        y: 26,
                        width: 90,
                        height: 12
                    },
                    Color(0, 0, 255)
                ),
            ]
        );
        assert_eq!(page.height, 40);
    }

    #[test]
    fn applies_shorthand_and_longhand_in_cascade_order() {
        let page = page(
            "<style>
               div { margin:1px 2px 3px; margin-left:4px; padding-right:99px; padding:2px 3px 4px 5px; }
               #card { padding-left:9px; }
             </style>
             <div id=card style='padding-bottom:6px;background-color:#123'>a</div>",
            100,
        );
        assert_eq!(
            page.commands,
            [
                Paint::Fill(
                    Rect {
                        x: 4,
                        y: 1,
                        width: 94,
                        height: 32
                    },
                    Color(17, 34, 51)
                ),
                Paint::Text {
                    bounds: Rect {
                        x: 13,
                        y: 3,
                        width: 5,
                        height: 24
                    },
                    value: "a".into(),
                    size: 16,
                    color: Color(28, 33, 39),
                    link: None,
                    underline: false,
                    bold: false,
                    italic: false,
                    family: Family::Sans,
                },
            ]
        );
        assert_eq!(page.height, 36);
    }

    #[test]
    fn retains_scrollable_paint_beyond_a_fixed_height_block() {
        let page = page(
            "<div style='height:0;background-color:red'>a<br>b<br>c</div><div>next</div>",
            100,
        );
        assert_eq!(page.height, 72);
        assert!(
            matches!(&page.commands.last().unwrap(), Paint::Text { bounds, value, .. }
            if bounds.y == 0 && value == "next")
        );
    }

    #[test]
    fn paints_background_before_wrapped_text_and_hits_link_bounds() {
        let page = page(
            "<div style='width: 30px; box-sizing: border-box; margin: 2px; padding: 4px; background-color: #abc'>
                 <a href='next.html'>abc def</a>
             </div>",
            100,
        );
        assert_eq!(page.height, 60);
        assert_eq!(
            page.commands,
            [
                Paint::Fill(
                    Rect {
                        x: 2,
                        y: 2,
                        width: 30,
                        height: 56
                    },
                    Color(170, 187, 204)
                ),
                Paint::Text {
                    bounds: Rect {
                        x: 6,
                        y: 6,
                        width: 15,
                        height: 24
                    },
                    value: "abc".into(),
                    size: 16,
                    color: Color(26, 81, 167),
                    link: Some(0),
                    underline: true,
                    bold: false,
                    italic: false,
                    family: Family::Sans,
                },
                Paint::Text {
                    bounds: Rect {
                        x: 6,
                        y: 30,
                        width: 15,
                        height: 24
                    },
                    value: "def".into(),
                    size: 16,
                    color: Color(26, 81, 167),
                    link: Some(0),
                    underline: true,
                    bold: false,
                    italic: false,
                    family: Family::Sans,
                },
            ]
        );
        assert_eq!(page.link_at(6, 30), Some("next.html"));
        assert_eq!(page.link_at(21, 30), None);
    }
}
