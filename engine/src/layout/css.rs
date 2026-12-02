use super::{Color, Face, Family};
use crate::{Node, html_space, is_block};
use std::collections::HashMap;

pub(super) mod grid;
pub(super) mod selector;
use grid::{Areas, Placement, Tracks};
pub(super) use selector::{Before, Element};
use selector::{Key, Selector};

/// Selectors kept after parsing; large news portals ship a few thousand.
const MAX_RULES: usize = 8192;
const PROPERTY_COUNT: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Width {
    Pixels(i32),
    Percent(i32),
    /// `calc()` of percentages and lengths: hundredths of a percent plus
    /// pixels, as in `calc(50% - 20px)`.
    Calc(i32, i32),
}

impl Width {
    pub(super) fn resolve(self, available: i32) -> i32 {
        match self {
            Self::Pixels(value) => value,
            Self::Percent(value) => {
                (i64::from(available) * i64::from(value) / 100).min(8192) as i32
            }
            Self::Calc(hundredths, pixels) => {
                (i64::from(available) * i64::from(hundredths) / 10_000 + i64::from(pixels))
                    .clamp(0, 8192) as i32
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Side {
    Top,
    Right,
    Bottom,
    Left,
}

impl Side {
    const ALL: [Self; 4] = [Self::Top, Self::Right, Self::Bottom, Self::Left];
    fn parse(name: &str) -> Option<Self> {
        match name {
            "top" | "block-start" => Some(Self::Top),
            "right" | "inline-end" => Some(Self::Right),
            "bottom" | "block-end" => Some(Self::Bottom),
            "left" | "inline-start" => Some(Self::Left),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Align {
    #[default]
    Left,
    Center,
    Right,
}

/// `line-height`: a multiple of the font size, in hundredths, or pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LineHeight {
    Scale(i32),
    Pixels(i32),
}

impl LineHeight {
    pub(super) fn resolve(self, size: u16) -> i32 {
        let size = i32::from(size);
        match self {
            Self::Scale(scale) => size * scale / 100,
            Self::Pixels(pixels) => pixels,
        }
        .clamp(size, size * 4)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Display {
    None,
    Inline,
    Block,
    Flex,
    Grid,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Position {
    #[default]
    Static,
    Relative,
    Absolute,
}

/// `background-size` and `mask-size`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Fit {
    /// The image's own size.
    #[default]
    Auto,
    /// Scaled to fit the box; `cover` draws the same, since images are not
    /// clipped.
    Contain,
    Pixels(i32, Option<i32>),
}

/// An image CSS draws in a box: `background-image` or `mask-image`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Layer {
    /// Key from `assets::css_image_key`; zero for none.
    pub(super) image: u64,
    pub(super) fit: Fit,
    /// Horizontal and vertical place: 0 start, 1 center, 2 end.
    pub(super) place: [u8; 2],
}

#[derive(Clone, Copy)]
pub(super) struct Style {
    pub(super) display: Display,
    pub(super) color: Color,
    pub(super) background: Option<Color>,
    pub(super) size: u16,
    pub(super) margin: [Option<i32>; 4],
    pub(super) padding: [i32; 4],
    pub(super) width: Option<Width>,
    pub(super) max_width: Option<Width>,
    pub(super) height: Option<i32>,
    pub(super) border_box: bool,
    pub(super) flex_column: bool,
    /// `flex-wrap: wrap`: row items that do not fit start a new line.
    pub(super) flex_wrap: bool,
    /// `z-index` on a positioned box; `None` is `auto`.
    pub(super) z_index: Option<i32>,
    pub(super) gap: i32,
    pub(super) flex_grow: i32,
    pub(super) zero_basis: bool,
    /// `visibility: hidden`, `opacity: 0` and `position: fixed` remove the
    /// element. Without JavaScript, fixed overlays such as menus, modals and
    /// banners never open, and invisible boxes would only take up space.
    pub(super) invisible: bool,
    pub(super) transparent: bool,
    pub(super) fixed: bool,
    /// `text-decoration`, inherited so `a { text-decoration: none }` reaches
    /// the words inside nested elements. `None` underlines only links.
    pub(super) underline: Option<bool>,
    pub(super) bold: bool,
    pub(super) align: Align,
    pub(super) line_height: Option<LineHeight>,
    /// Border widths per side, laid out like extra padding.
    pub(super) border: [i32; 4],
    /// Border colors per side; `None` uses the text color.
    pub(super) border_color: [Option<Color>; 4],
    pub(super) position: Position,
    /// `top`, `right`, `bottom` and `left`; pixels may be negative.
    pub(super) inset: [Option<Width>; 4],
    pub(super) row_gap: Option<i32>,
    pub(super) grid_columns: Option<Tracks>,
    pub(super) grid_areas: Option<Areas>,
    pub(super) grid_column: Placement,
    pub(super) grid_row: Placement,
    /// Hash of the `grid-area` name; zero when unnamed.
    pub(super) grid_area: u32,
    /// `overflow: hidden`. Rows that clip are carousels: their items keep
    /// their size and those past the edge are not drawn.
    pub(super) clip: bool,
    pub(super) italic: bool,
    pub(super) family: Family,
    /// `transform` translations, applied like a relative offset.
    pub(super) translate: [Option<Width>; 2],
    /// `text-indent` far to the left, the usual way to hide a label while
    /// keeping it for screen readers. Inherited, like `text-indent`.
    pub(super) hide_text: bool,
    /// `opacity` in 0..=255, applied to everything the element paints.
    pub(super) opacity: u8,
    /// Alpha of `background-color`, so `rgba()` curtains dim the page
    /// instead of covering it.
    pub(super) background_alpha: u8,
    pub(super) background_image: Layer,
    /// `mask-image`: the background color shows only where the image is
    /// opaque, the usual way to tint icons.
    pub(super) mask: Layer,
}

impl Style {
    pub(super) fn face(&self) -> Face {
        Face {
            bold: self.bold,
            italic: self.italic,
            family: self.family,
        }
    }
}

impl Default for Style {
    fn default() -> Self {
        Self {
            display: Display::Inline,
            color: Color(28, 33, 39),
            background: None,
            size: 16,
            margin: [Some(0); 4],
            padding: [0; 4],
            width: None,
            max_width: None,
            height: None,
            border_box: false,
            flex_column: false,
            flex_wrap: false,
            z_index: None,
            gap: 0,
            flex_grow: 0,
            zero_basis: false,
            invisible: false,
            transparent: false,
            fixed: false,
            underline: None,
            bold: false,
            align: Align::Left,
            line_height: None,
            border: [0; 4],
            border_color: [None; 4],
            position: Position::Static,
            inset: [None; 4],
            row_gap: None,
            grid_columns: None,
            grid_areas: None,
            grid_column: Placement::default(),
            grid_row: Placement::default(),
            grid_area: 0,
            clip: false,
            italic: false,
            family: Family::Sans,
            translate: [None; 2],
            hide_text: false,
            opacity: 255,
            background_alpha: 255,
            background_image: Layer::default(),
            mask: Layer::default(),
        }
    }
}

#[derive(Clone, Copy)]
enum Property {
    Display(Display),
    Color(Color),
    Background(Option<(Color, u8)>),
    Size(u16),
    Margin(Side, Option<i32>),
    Padding(Side, i32),
    Width(Option<Width>),
    MaxWidth(Option<Width>),
    Height(Option<i32>),
    BoxSizing(bool),
    FlexColumn(bool),
    FlexWrap(bool),
    ZIndex(Option<i32>),
    Gap(i32),
    FlexGrow(i32),
    ZeroBasis(bool),
    Invisible(bool),
    Transparent(bool),
    Fixed(bool),
    Underline(Option<bool>),
    Bold(bool),
    Align(Align),
    LineHeight(Option<LineHeight>),
    BorderWidth(Side, i32),
    BorderColor(Side, Option<Color>),
    Position(Position),
    Inset(Side, Option<Width>),
    RowGap(Option<i32>),
    GridColumns(Option<Tracks>),
    GridAreas(Option<Areas>),
    GridColumn(Placement),
    GridRow(Placement),
    GridArea(u32),
    Clip(bool),
    Italic(bool),
    Family(Family),
    Translate([Option<Width>; 2]),
    HideText(bool),
    Opacity(u8),
    BackgroundImage(u64),
    BackgroundFit(Fit),
    BackgroundPlace([u8; 2]),
    MaskImage(u64),
    MaskFit(Fit),
    MaskPlace([u8; 2]),
}

impl Property {
    fn index(self) -> usize {
        match self {
            Self::Display(_) => 0,
            Self::Color(_) => 1,
            Self::Background(_) => 2,
            Self::Size(_) => 3,
            Self::Margin(side, _) => 4 + side as usize,
            Self::Padding(side, _) => 8 + side as usize,
            Self::Width(_) => 12,
            Self::MaxWidth(_) => 13,
            Self::Height(_) => 14,
            Self::BoxSizing(_) => 15,
            Self::FlexColumn(_) => 16,
            Self::Gap(_) => 17,
            Self::FlexGrow(_) => 18,
            Self::ZeroBasis(_) => 19,
            Self::Invisible(_) => 20,
            Self::Transparent(_) => 21,
            Self::Fixed(_) => 22,
            Self::Underline(_) => 23,
            Self::Bold(_) => 24,
            Self::Align(_) => 25,
            Self::LineHeight(_) => 26,
            Self::BorderWidth(side, _) => 27 + side as usize,
            Self::BorderColor(side, _) => 31 + side as usize,
            Self::Position(_) => 35,
            Self::Inset(side, _) => 36 + side as usize,
            Self::RowGap(_) => 40,
            Self::GridColumns(_) => 41,
            Self::GridAreas(_) => 42,
            Self::GridColumn(_) => 43,
            Self::GridRow(_) => 44,
            Self::GridArea(_) => 45,
            Self::Clip(_) => 46,
            Self::Italic(_) => 47,
            Self::Family(_) => 48,
            Self::Translate(_) => 49,
            Self::HideText(_) => 50,
            Self::Opacity(_) => 51,
            Self::BackgroundImage(_) => 52,
            Self::BackgroundFit(_) => 53,
            Self::BackgroundPlace(_) => 54,
            Self::MaskImage(_) => 55,
            Self::MaskFit(_) => 56,
            Self::MaskPlace(_) => 57,
            Self::FlexWrap(_) => 58,
            Self::ZIndex(_) => 59,
        }
    }

    fn apply(self, style: &mut Style) {
        match self {
            Self::Display(value) => style.display = value,
            Self::Color(value) => style.color = value,
            Self::Background(value) => {
                style.background = value.map(|(color, _)| color);
                style.background_alpha = value.map_or(255, |(_, alpha)| alpha);
            }
            Self::Size(value) => style.size = value,
            Self::Margin(side, value) => style.margin[side as usize] = value,
            Self::Padding(side, value) => style.padding[side as usize] = value,
            Self::Width(value) => style.width = value,
            Self::MaxWidth(value) => style.max_width = value,
            Self::Height(value) => style.height = value,
            Self::BoxSizing(value) => style.border_box = value,
            Self::FlexColumn(value) => style.flex_column = value,
            Self::FlexWrap(value) => style.flex_wrap = value,
            Self::ZIndex(value) => style.z_index = value,
            Self::Gap(value) => style.gap = value,
            Self::FlexGrow(value) => style.flex_grow = value,
            Self::ZeroBasis(value) => style.zero_basis = value,
            Self::Invisible(value) => style.invisible = value,
            Self::Transparent(value) => style.transparent = value,
            Self::Fixed(value) => style.fixed = value,
            Self::Underline(value) => style.underline = value,
            Self::Bold(value) => style.bold = value,
            Self::Align(value) => style.align = value,
            Self::LineHeight(value) => style.line_height = value,
            Self::BorderWidth(side, value) => style.border[side as usize] = value,
            Self::BorderColor(side, value) => style.border_color[side as usize] = value,
            Self::Position(value) => style.position = value,
            Self::Inset(side, value) => style.inset[side as usize] = value,
            Self::RowGap(value) => style.row_gap = value,
            Self::GridColumns(value) => style.grid_columns = value,
            Self::GridAreas(value) => style.grid_areas = value,
            Self::GridColumn(value) => style.grid_column = value,
            Self::GridRow(value) => style.grid_row = value,
            Self::GridArea(value) => style.grid_area = value,
            Self::Clip(value) => style.clip = value,
            Self::Italic(value) => style.italic = value,
            Self::Family(value) => style.family = value,
            Self::Translate(value) => style.translate = value,
            Self::HideText(value) => style.hide_text = value,
            Self::Opacity(value) => style.opacity = value,
            Self::BackgroundImage(value) => style.background_image.image = value,
            Self::BackgroundFit(value) => style.background_image.fit = value,
            Self::BackgroundPlace(value) => style.background_image.place = value,
            Self::MaskImage(value) => style.mask.image = value,
            Self::MaskFit(value) => style.mask.fit = value,
            Self::MaskPlace(value) => style.mask.place = value,
        }
    }
}

pub(super) fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

struct Rule {
    selector: Selector,
    /// Only the properties the rule sets, shared by its comma-separated selectors.
    declarations: std::rc::Rc<[Property]>,
}

#[derive(Default)]
pub(super) struct Stylesheet {
    rules: Vec<Rule>,
    /// Rule indices grouped by the rightmost id, class or tag of the selector.
    index: HashMap<String, Vec<u32>>,
    universal: Vec<u32>,
    /// Cosmetic filters: matching elements are removed, overriding the page.
    hidden: Vec<Selector>,
    /// With scripts, fixed elements are laid out against the viewport.
    /// Without them, fixed overlays never open, so they are removed.
    pub(super) keep_fixed: bool,
    /// Layout width, for `vw` in `style` attributes.
    viewport: i32,
}

/// Raw rules in source order, before custom properties are substituted.
#[derive(Default)]
struct Source {
    rules: Vec<(String, String)>,
    variables: HashMap<String, String>,
}

impl Stylesheet {
    /// The stylesheet for a document, reused while its CSS, the cosmetic
    /// filters, the width and the scripting mode stay the same: scripts
    /// change the tree far more often than its styles, and parsing a large
    /// site's CSS costs more than laying the page out.
    pub(super) fn cached(
        nodes: &[Node],
        external: &HashMap<String, String>,
        hidden: &[String],
        viewport: i32,
        scripting: bool,
    ) -> std::rc::Rc<Self> {
        use std::hash::{DefaultHasher, Hash, Hasher};
        thread_local! {
            static LAST: std::cell::RefCell<Option<(u64, std::rc::Rc<Stylesheet>)>> =
                const { std::cell::RefCell::new(None) };
        }
        let mut texts = Vec::new();
        collect(nodes, external, viewport, scripting, &mut texts);
        let mut hasher = DefaultHasher::new();
        (&texts, hidden, viewport, scripting).hash(&mut hasher);
        let key = hasher.finish();
        if let Some(sheet) = LAST.with_borrow(|last| {
            last.as_ref()
                .filter(|(last, _)| *last == key)
                .map(|(_, sheet)| sheet.clone())
        }) {
            return sheet;
        }
        let sheet = std::rc::Rc::new(Self::from_texts(&texts, hidden, viewport, scripting));
        LAST.with_borrow_mut(|last| *last = Some((key, sheet.clone())));
        sheet
    }

    #[cfg(test)]
    pub(super) fn from_document(
        nodes: &[Node],
        external: &HashMap<String, String>,
        hidden: &[String],
        viewport: i32,
        scripting: bool,
    ) -> Self {
        let mut texts = Vec::new();
        collect(nodes, external, viewport, scripting, &mut texts);
        Self::from_texts(&texts, hidden, viewport, scripting)
    }

    fn from_texts(texts: &[&str], hidden: &[String], viewport: i32, scripting: bool) -> Self {
        let mut source = Source::default();
        for css in texts {
            source.add(css, viewport);
        }
        let mut sheet = Self {
            viewport,
            keep_fixed: scripting,
            ..Self::default()
        };
        for (selectors, body) in &source.rules {
            let body = substitute(body, &source.variables);
            let mut properties = [None; PROPERTY_COUNT];
            for property in declarations(&body, viewport) {
                properties[property.index()] = Some(property);
            }
            let properties: std::rc::Rc<[Property]> = properties.into_iter().flatten().collect();
            if properties.is_empty() {
                continue;
            }
            for selector in selectors.split(',') {
                if sheet.rules.len() == MAX_RULES {
                    break;
                }
                if let Some(selector) = Selector::parse(selector) {
                    sheet.rules.push(Rule {
                        selector,
                        declarations: properties.clone(),
                    });
                }
            }
        }
        sheet.hidden = hidden
            .iter()
            .take(super::assets::MAX_HIDDEN)
            .filter_map(|selector| Selector::parse(selector))
            .collect();
        // A stable sort keeps source order among selectors of equal specificity.
        sheet.rules.sort_by_key(|rule| rule.selector.specificity());
        for (position, rule) in sheet.rules.iter().enumerate() {
            let position = position as u32;
            match rule.selector.key() {
                Key::Id(id) => sheet.index.entry(format!("#{id}")),
                Key::Class(class) => sheet.index.entry(format!(".{class}")),
                Key::Tag(tag) => sheet.index.entry(tag.to_owned()),
                Key::Any => {
                    sheet.universal.push(position);
                    continue;
                }
            }
            .or_default()
            .push(position);
        }
        sheet
    }

    pub(super) fn style(
        &self,
        element: Element<'_>,
        ancestors: &[Element<'_>],
        inherited: Style,
    ) -> Style {
        let Element { name, attrs, .. } = element;
        let mut style = Style {
            color: inherited.color,
            size: inherited.size,
            underline: inherited.underline,
            bold: inherited.bold,
            align: inherited.align,
            line_height: inherited.line_height,
            italic: inherited.italic,
            family: inherited.family,
            hide_text: inherited.hide_text,
            ..Style::default()
        };
        if is_block(name) || matches!(name, "html" | "body" | "pre" | "nav" | "aside") {
            style.display = Display::Block;
        }
        match name {
            "body" => style.padding = [8; 4],
            "p" => style.margin = [Some(8); 4],
            "h1" => {
                style.size = 32;
                style.margin = [Some(8); 4];
                style.bold = true;
            }
            "h2" => {
                style.size = 24;
                style.margin = [Some(8); 4];
                style.bold = true;
            }
            "h3" | "h4" | "h5" | "h6" | "b" | "strong" | "th" => style.bold = true,
            "center" => style.align = Align::Center,
            "em" | "i" | "cite" | "var" | "dfn" | "address" => style.italic = true,
            "code" | "kbd" | "samp" | "tt" | "pre" => style.family = Family::Mono,
            "a" if attr(attrs, "href").is_some() => style.color = Color(26, 81, 167),
            _ => {}
        }
        let mut candidates = self.universal.clone();
        let mut bucket = |key: &str| {
            if let Some(rules) = self.index.get(key) {
                candidates.extend_from_slice(rules);
            }
        };
        bucket(name);
        if let Some(id) = attr(attrs, "id") {
            bucket(&format!("#{id}"));
        }
        if let Some(classes) = attr(attrs, "class") {
            for class in classes.split(html_space).filter(|class| !class.is_empty()) {
                bucket(&format!(".{class}"));
            }
        }
        candidates.sort_unstable();
        candidates.dedup();
        let filter = selector::AncestorFilter::of(ancestors);
        for rule in candidates
            .into_iter()
            .map(|index| &self.rules[index as usize])
        {
            if rule.selector.may_match(&filter) && rule.selector.matches(element, ancestors) {
                for property in rule.declarations.iter() {
                    property.apply(&mut style);
                }
            }
        }
        if let Some(source) = attr(attrs, "style") {
            for property in declarations(source, self.viewport) {
                property.apply(&mut style);
            }
        }
        if style.invisible
            || style.transparent
            || (style.fixed && !self.keep_fixed)
            || self
                .hidden
                .iter()
                .any(|selector| selector.may_match(&filter) && selector.matches(element, ancestors))
        {
            style.display = Display::None;
        }
        style
    }
}

/// Stylesheets in document order. With scripting, `<noscript>` content is
/// inert, as in browsers: pages put `body { opacity: 0 }` there.
fn collect<'a>(
    nodes: &'a [Node],
    external: &'a HashMap<String, String>,
    viewport: i32,
    scripting: bool,
    source: &mut Vec<&'a str>,
) {
    for node in nodes {
        if let Node::Element {
            name,
            children,
            attrs,
        } = node
        {
            match name.as_str() {
                "style" if media_matches(attr(attrs, "media").unwrap_or("all"), viewport) => {
                    for child in children {
                        if let Node::Text(css) = child {
                            source.push(css);
                        }
                    }
                }
                "link" if super::assets::stylesheet(attrs) => {
                    if let Some(css) = attr(attrs, "href").and_then(|href| external.get(href)) {
                        source.push(css);
                    }
                }
                "template" | "script" | "style" => {}
                "noscript" if scripting => {}
                _ => collect(children, external, viewport, scripting, source),
            }
        }
    }
}

impl Source {
    fn add(&mut self, css: &str, viewport: i32) {
        let mut text = String::with_capacity(css.len());
        let mut remaining = css;
        while let Some((before, comment)) = remaining.split_once("/*") {
            text.push_str(before);
            remaining = comment.split_once("*/").map_or("", |(_, after)| after);
        }
        text.push_str(remaining);
        self.block(&text, viewport, 0);
    }

    /// Reads a list of rules, entering `@media` blocks that match the viewport
    /// and `@supports` blocks. Other at-rules, such as `@font-face` and
    /// `@keyframes`, are skipped with their nested blocks.
    fn block(&mut self, mut css: &str, viewport: i32, depth: usize) {
        while self.rules.len() < MAX_RULES * 2 {
            css = css.trim_start_matches(|ch: char| ch.is_whitespace() || ch == '}' || ch == ';');
            let Some(open) = css.find(['{', ';']) else {
                return;
            };
            let prelude = css[..open].trim();
            if css[open..].starts_with(';') {
                css = &css[open + 1..];
                continue;
            }
            let (body, rest) = block_body(&css[open + 1..]);
            css = rest;
            if let Some(rule) = prelude.strip_prefix('@') {
                let (name, condition) = rule
                    .split_once(|ch: char| ch.is_whitespace() || ch == '(')
                    .map_or((rule, ""), |(name, _)| (name, &rule[name.len()..]));
                let enter = match name.to_ascii_lowercase().as_str() {
                    "media" => media_matches(condition, viewport),
                    "supports" | "layer" => true,
                    _ => false,
                };
                if enter && depth < 8 {
                    self.block(body, viewport, depth + 1);
                }
            } else if !prelude.is_empty() {
                if prelude
                    .split(',')
                    .any(|selector| matches!(selector.trim(), ":root" | "html" | "body"))
                {
                    for item in split_declarations(body) {
                        if let Some((name, value)) = item.split_once(':')
                            && let Some(name) = name.trim().strip_prefix("--")
                            && self.variables.len() < 1024
                        {
                            self.variables
                                .insert(name.to_owned(), value.trim().to_owned());
                        }
                    }
                }
                self.rules.push((prelude.to_owned(), body.to_owned()));
            }
        }
    }
}

/// Splits a block body at its matching closing brace, skipping strings.
fn block_body(css: &str) -> (&str, &str) {
    let mut depth = 0usize;
    let mut quote = None;
    let mut escaped = false;
    for (index, ch) in css.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match (quote, ch) {
            (_, '\\') => escaped = true,
            (Some(open), _) if ch == open => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(ch),
            (None, '{') => depth += 1,
            (None, '}') if depth == 0 => return (&css[..index], &css[index + 1..]),
            (None, '}') => depth -= 1,
            _ => {}
        }
    }
    (css, "")
}

/// Evaluates a media query list against the viewport width. Unknown
/// features do not match, so rules written for other devices stay out.
pub(super) fn media_matches(list: &str, viewport: i32) -> bool {
    list.split(',').any(|query| {
        let query = query.trim().to_ascii_lowercase();
        let (negated, query) = match query.strip_prefix("not ") {
            Some(rest) => (true, rest.trim_start()),
            None => (false, query.strip_prefix("only ").unwrap_or(&query)),
        };
        let mut matches = true;
        for part in query.split(" and ") {
            let part = part.trim();
            let result = if let Some(feature) = part
                .strip_prefix('(')
                .and_then(|part| part.strip_suffix(')'))
            {
                let (name, value) = feature.split_once(':').unwrap_or((feature, ""));
                let (name, value) = (name.trim(), value.trim());
                let length = || length(value, viewport, 16);
                match name {
                    "min-width" => length().is_some_and(|min| viewport >= min),
                    "max-width" => length().is_some_and(|max| viewport <= max),
                    "orientation" => value == "landscape",
                    "prefers-color-scheme" => value == "light",
                    "prefers-reduced-motion" => value == "reduce",
                    "hover" => value == "hover",
                    "pointer" => value == "fine",
                    _ => false,
                }
            } else {
                matches!(part, "" | "all" | "screen")
            };
            matches &= result;
        }
        matches != negated
    })
}

/// Replaces `var(--name, fallback)` with root custom properties or the fallback.
fn substitute<'a>(body: &'a str, variables: &HashMap<String, String>) -> std::borrow::Cow<'a, str> {
    if !body.contains("var(") {
        return std::borrow::Cow::Borrowed(body);
    }
    let mut text = body.to_owned();
    // Bounded passes resolve variables that refer to other variables.
    for _ in 0..4 {
        if !text.contains("var(") {
            break;
        }
        let mut result = String::with_capacity(text.len());
        let mut rest = text.as_str();
        while let Some(start) = rest.find("var(") {
            result.push_str(&rest[..start]);
            let (inside, after) = parenthesized(&rest[start + 4..]);
            let (name, fallback) = inside.split_once(',').unwrap_or((inside, ""));
            let name = name.trim().trim_start_matches("--");
            result.push_str(variables.get(name).map_or(fallback.trim(), String::as_str));
            rest = after;
        }
        result.push_str(rest);
        text = result;
    }
    std::borrow::Cow::Owned(text)
}

fn parenthesized(text: &str) -> (&str, &str) {
    let mut depth = 0usize;
    for (index, ch) in text.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' if depth == 0 => return (&text[..index], &text[index + 1..]),
            ')' => depth -= 1,
            _ => {}
        }
    }
    (text, "")
}

fn declarations(source: &str, viewport: i32) -> impl Iterator<Item = Property> + '_ {
    split_declarations(source)
        .filter_map(move |item| {
            let (name, value) = item.split_once(':')?;
            let name = name.trim().to_ascii_lowercase();
            let value = value.trim().to_ascii_lowercase();
            let value = value
                .strip_suffix("!important")
                .map_or(value.as_str(), str::trim_end);
            border(&name, value, viewport).or_else(|| {
                declaration(&name, value, viewport)
                    .map(|properties| properties.into_iter().flatten().collect())
            })
        })
        .flatten()
}

/// `border`, `border-<side>`, `border-width`, `border-color` and
/// `border-<side>-width|color`. Styles other than `none` and `hidden` draw
/// as solid lines.
fn border(name: &str, value: &str, viewport: i32) -> Option<Vec<Property>> {
    let rest = name.strip_prefix("border")?;
    let (sides, part) = match rest {
        "" => (Side::ALL.to_vec(), ""),
        "-width" => (Side::ALL.to_vec(), "width"),
        "-color" => (Side::ALL.to_vec(), "color"),
        "-style" => (Side::ALL.to_vec(), "style"),
        _ => {
            let rest = rest.strip_prefix('-')?;
            let (side, part) = rest.split_once('-').unwrap_or((rest, ""));
            (vec![Side::parse(side)?], part)
        }
    };
    let mut width = None;
    let mut color_value = None;
    match part {
        "width" => width = Some(border_width(value, viewport)?),
        "color" => color_value = Some(color(value)),
        "style" if matches!(value, "none" | "hidden") => width = Some(0),
        "style" => return Some(Vec::new()),
        "" => {
            for token in tokens(value) {
                if matches!(token, "none" | "hidden") {
                    width = Some(0);
                } else if let Some(pixels) = border_width(token, viewport) {
                    width = width.or(Some(pixels));
                } else if let Some(parsed) = color(token) {
                    color_value = Some(Some(parsed));
                }
            }
            // A border with a style but no width uses the 3 px `medium` width.
            if width.is_none()
                && tokens(value).any(|token| {
                    matches!(
                        token,
                        "solid"
                            | "dashed"
                            | "dotted"
                            | "double"
                            | "groove"
                            | "ridge"
                            | "inset"
                            | "outset"
                    )
                })
            {
                width = Some(3);
            }
            color_value = color_value.or(Some(None));
        }
        _ => return None,
    }
    let mut properties = Vec::new();
    for side in sides {
        if let Some(width) = width {
            properties.push(Property::BorderWidth(side, width));
        }
        if let Some(color) = color_value {
            properties.push(Property::BorderColor(side, color));
        }
    }
    Some(properties)
}

fn border_width(value: &str, viewport: i32) -> Option<i32> {
    match value {
        "thin" => Some(1),
        "medium" => Some(3),
        "thick" => Some(5),
        _ => length(value, viewport, 16).filter(|width| (0..=64).contains(width)),
    }
}

fn declaration(name: &str, value: &str, viewport: i32) -> Option<[Option<Property>; 4]> {
    let px = |value: &str, min, max| {
        length(value, viewport, 16).filter(|number| (min..=max).contains(number))
    };
    let property = match name {
        "display" => Property::Display(match value {
            "block" | "list-item" | "table" | "flow-root" => Display::Block,
            "grid" | "inline-grid" => Display::Grid,
            "inline" | "inline-block" => Display::Inline,
            "none" => Display::None,
            "flex" | "inline-flex" => Display::Flex,
            _ => return None,
        }),
        "color" => Property::Color(color(value)?),
        "transform" | "-webkit-transform" => Property::Translate(translate(value, viewport)?),
        "text-indent" => {
            Property::HideText(length(value, viewport, 16).is_some_and(|indent| indent <= -999))
        }
        "visibility" => Property::Invisible(matches!(value, "hidden" | "collapse")),
        "opacity" => {
            let opacity = match value.strip_suffix('%') {
                Some(percent) => percent.parse::<f32>().ok()? / 100.0,
                None => value.parse::<f32>().ok()?,
            };
            return Some([
                Some(Property::Transparent(opacity < 0.05)),
                Some(Property::Opacity(
                    (opacity.clamp(0.0, 1.0) * 255.0).round() as u8
                )),
                None,
                None,
            ]);
        }
        "position" => {
            return Some([
                Some(Property::Fixed(value == "fixed")),
                Some(Property::Position(match value {
                    "relative" | "sticky" | "-webkit-sticky" => Position::Relative,
                    "absolute" => Position::Absolute,
                    _ => Position::Static,
                })),
                None,
                None,
            ]);
        }
        "top" | "right" | "bottom" | "left" => {
            Property::Inset(Side::parse(name)?, inset(value, viewport)?)
        }
        _ if let Some(side) = name.strip_prefix("inset-").and_then(Side::parse) => {
            Property::Inset(side, inset(value, viewport)?)
        }
        "inset-inline" | "inset-block" => {
            let [start, end] = pair_shorthand(value, |value| inset(value, viewport))?;
            let (first, second) = if name == "inset-inline" {
                (Side::Left, Side::Right)
            } else {
                (Side::Top, Side::Bottom)
            };
            return Some([
                Some(Property::Inset(first, start)),
                Some(Property::Inset(second, end)),
                None,
                None,
            ]);
        }
        "inset" => {
            let sides = shorthand(value, |value| inset(value, viewport))?;
            return Some(std::array::from_fn(|i| {
                Some(Property::Inset(Side::ALL[i], sides[i]))
            }));
        }
        "overflow" | "overflow-x" => Property::Clip(matches!(
            value.split_ascii_whitespace().next()?,
            "hidden" | "clip" | "scroll" | "auto"
        )),
        "grid-template-columns" if value == "none" => Property::GridColumns(None),
        "grid-template-columns" => Property::GridColumns(Some(Tracks::parse(value, |part| {
            length(part, viewport, 16)
        })?)),
        "grid-template-areas" if value == "none" => Property::GridAreas(None),
        "grid-template-areas" => Property::GridAreas(Some(Areas::parse(value)?)),
        "grid-column" => Property::GridColumn(Placement::parse(value)?),
        "grid-row" => Property::GridRow(Placement::parse(value)?),
        "grid-column-start" => Property::GridColumn(Placement::parse(value)?),
        "grid-area" if value.contains('/') => {
            // `row-start / column-start / row-end / column-end`
            let parts: Vec<&str> = value.split('/').map(str::trim).collect();
            let pair = |start: Option<&&str>, end: Option<&&str>| {
                Placement::parse(&format!(
                    "{} / {}",
                    start.copied().unwrap_or("auto"),
                    end.copied().unwrap_or("auto")
                ))
            };
            return Some([
                Some(Property::GridRow(pair(parts.first(), parts.get(2))?)),
                Some(Property::GridColumn(pair(parts.get(1), parts.get(3))?)),
                None,
                None,
            ]);
        }
        "grid-area" if value == "auto" => Property::GridArea(0),
        "grid-area" => Property::GridArea(grid::area_key(value)),
        "row-gap" | "grid-row-gap" => Property::RowGap(Some(px(value, 0, 256)?)),
        "gap" | "grid-gap" => {
            let mut parts = value.split_ascii_whitespace();
            let row = px(parts.next()?, 0, 256)?;
            let column = parts.next().map_or(Some(row), |part| px(part, 0, 256))?;
            return Some([
                Some(Property::RowGap(Some(row))),
                Some(Property::Gap(column)),
                None,
                None,
            ]);
        }
        "font-weight" => Property::Bold(match value {
            "bold" | "bolder" => true,
            "normal" | "lighter" => false,
            _ => value.parse::<u16>().ok()? >= 600,
        }),
        "font-style" => Property::Italic(matches!(
            value.split_ascii_whitespace().next()?,
            "italic" | "oblique"
        )),
        "font-family" => Property::Family(family(value)?),
        "font" => {
            // `[style] [weight] size[/line-height] family`
            let words: Vec<&str> = value.split_ascii_whitespace().collect();
            let bold = words
                .iter()
                .any(|part| matches!(*part, "bold" | "bolder" | "600" | "700" | "800" | "900"));
            let italic = words
                .iter()
                .any(|part| matches!(*part, "italic" | "oblique"));
            let size = words.iter().position(|part| {
                part.split('/')
                    .next()
                    .and_then(|size| font_size(size, viewport))
                    .is_some()
            });
            // Without a size the shorthand is invalid, or a system font keyword.
            let size = size?;
            let face = family(&words[size + 1..].join(" "));
            return Some([
                Some(Property::Bold(bold)),
                Some(Property::Italic(italic)),
                font_size(words[size].split('/').next()?, viewport).map(Property::Size),
                face.map(Property::Family),
            ]);
        }
        "text-align" => Property::Align(match value {
            "center" | "-webkit-center" => Align::Center,
            "right" | "end" | "-webkit-right" => Align::Right,
            "left" | "start" | "justify" | "-webkit-left" => Align::Left,
            _ => return None,
        }),
        "line-height" if value == "normal" => Property::LineHeight(None),
        "line-height" => Property::LineHeight(Some(line_height(value, viewport)?)),
        "text-decoration" | "text-decoration-line" => Property::Underline(match value {
            "none" => Some(false),
            _ if value.contains("underline") => Some(true),
            _ => return None,
        }),
        "flex-basis" if value == "auto" || value == "content" => Property::ZeroBasis(false),
        "flex-basis" => {
            let basis = width(value, viewport)?;
            return Some([
                Some(Property::Width(Some(basis))),
                Some(Property::ZeroBasis(false)),
                None,
                None,
            ]);
        }
        "background" => {
            let layer = layer(value);
            let background = if transparent(value) {
                Some(Property::Background(None))
            } else {
                tokens(value)
                    .find_map(background_color)
                    .map(|color| Property::Background(Some(color)))
            };
            return Some([
                background,
                Some(Property::BackgroundImage(layer.image)),
                Some(Property::BackgroundPlace(layer.place)),
                Some(Property::BackgroundFit(layer.fit)),
            ]);
        }
        "mask" | "-webkit-mask" => {
            let layer = layer(value);
            return Some([
                Some(Property::MaskImage(layer.image)),
                Some(Property::MaskPlace(layer.place)),
                Some(Property::MaskFit(layer.fit)),
                None,
            ]);
        }
        "background-image" => Property::BackgroundImage(layer(value).image),
        "mask-image" | "-webkit-mask-image" => Property::MaskImage(layer(value).image),
        "background-size" => Property::BackgroundFit(fit(value)?),
        "mask-size" | "-webkit-mask-size" => Property::MaskFit(fit(value)?),
        "background-position" => Property::BackgroundPlace(place(tokens(value))),
        "mask-position" | "-webkit-mask-position" => Property::MaskPlace(place(tokens(value))),
        "background-color" if transparent(value) => Property::Background(None),
        "background-color" => Property::Background(Some(background_color(value)?)),
        "font-size" => Property::Size(font_size(value, viewport)?),
        "flex" => {
            let mut parts = value.split_ascii_whitespace();
            let first = parts.next()?;
            let (grow, basis) = match first {
                "auto" => (1, Some("auto")),
                "none" => (0, Some("auto")),
                _ => (growth(first)?, parts.last()),
            };
            // `flex: 1` has a zero basis; `flex: 0 0 66%` sizes the item.
            let basis = match basis {
                None | Some("0" | "0px" | "0%") => None,
                Some("auto" | "content") => {
                    return Some([
                        Some(Property::FlexGrow(grow)),
                        Some(Property::ZeroBasis(false)),
                        None,
                        None,
                    ]);
                }
                Some(basis) => Some(width(basis, viewport)?),
            };
            return Some([
                Some(Property::FlexGrow(grow)),
                Some(Property::ZeroBasis(basis.is_none())),
                basis.map(|basis| Property::Width(Some(basis))),
                None,
            ]);
        }
        "flex-grow" => Property::FlexGrow(growth(value)?),
        "column-gap" | "grid-column-gap" => Property::Gap(px(value, 0, 256)?),
        "flex-wrap" => Property::FlexWrap(value.starts_with("wrap")),
        "z-index" if value == "auto" => Property::ZIndex(None),
        "z-index" => Property::ZIndex(Some(
            value.parse::<i64>().ok()?.clamp(-1_000_000, 1_000_000) as i32,
        )),
        "flex-flow" => {
            let words: Vec<&str> = value.split_ascii_whitespace().collect();
            let column = words
                .iter()
                .find(|word| word.starts_with("row") || word.starts_with("column"))
                .map(|word| Property::FlexColumn(word.starts_with("column")));
            let wrap = words
                .iter()
                .find(|word| word.starts_with("wrap") || **word == "nowrap")
                .map(|word| Property::FlexWrap(word.starts_with("wrap")));
            return Some([column, wrap, None, None]);
        }
        "flex-direction" if value.starts_with("row") => Property::FlexColumn(false),
        "flex-direction" if value.starts_with("column") => Property::FlexColumn(true),
        "width" if value == "auto" => Property::Width(None),
        "width" => Property::Width(Some(width(value, viewport)?)),
        "max-width" if value == "none" => Property::MaxWidth(None),
        "max-width" => Property::MaxWidth(Some(width(value, viewport)?)),
        "height" if value == "auto" => Property::Height(None),
        "height" => Property::Height(Some(px(value, 0, 8192)?)),
        "box-sizing" if value == "border-box" => Property::BoxSizing(true),
        "box-sizing" if value == "content-box" => Property::BoxSizing(false),
        "margin" => {
            let sides = shorthand(value, |value| margin(value, viewport))?;
            return Some(std::array::from_fn(|i| {
                Some(Property::Margin(Side::ALL[i], sides[i]))
            }));
        }
        "padding" => {
            let sides = shorthand(value, |value| px(value, 0, 256))?;
            return Some(std::array::from_fn(|i| {
                Some(Property::Padding(Side::ALL[i], sides[i]))
            }));
        }
        "margin-inline" | "margin-block" => {
            let [start, end] = pair_shorthand(value, |value| margin(value, viewport))?;
            let (first, second) = if name == "margin-inline" {
                (Side::Left, Side::Right)
            } else {
                (Side::Top, Side::Bottom)
            };
            return Some([
                Some(Property::Margin(first, start)),
                Some(Property::Margin(second, end)),
                None,
                None,
            ]);
        }
        "padding-inline" | "padding-block" => {
            let [start, end] = pair_shorthand(value, |value| px(value, 0, 256))?;
            let (first, second) = if name == "padding-inline" {
                (Side::Left, Side::Right)
            } else {
                (Side::Top, Side::Bottom)
            };
            return Some([
                Some(Property::Padding(first, start)),
                Some(Property::Padding(second, end)),
                None,
                None,
            ]);
        }
        _ if let Some(side) = name.strip_prefix("margin-").and_then(Side::parse) => {
            Property::Margin(side, margin(value, viewport)?)
        }
        _ if let Some(side) = name.strip_prefix("padding-").and_then(Side::parse) => {
            Property::Padding(side, px(value, 0, 256)?)
        }
        _ => return None,
    };
    Some([Some(property), None, None, None])
}

fn pair_shorthand<T: Copy>(value: &str, parse: impl Fn(&str) -> Option<T>) -> Option<[T; 2]> {
    let mut parts = value.split_ascii_whitespace();
    let start = parse(parts.next()?)?;
    let end = match parts.next() {
        Some(value) => parse(value)?,
        None => start,
    };
    parts.next().is_none().then_some([start, end])
}

fn shorthand<T: Copy>(value: &str, parse: impl Fn(&str) -> Option<T>) -> Option<[T; 4]> {
    let mut parts = value.split_ascii_whitespace();
    let top = parse(parts.next()?)?;
    let Some(right) = parts.next() else {
        return Some([top; 4]);
    };
    let right = parse(right)?;
    let Some(bottom) = parts.next() else {
        return Some([top, right, top, right]);
    };
    let bottom = parse(bottom)?;
    let left = match parts.next() {
        Some(value) => parse(value)?,
        None => right,
    };
    parts.next().is_none().then_some([top, right, bottom, left])
}

fn margin(value: &str, viewport: i32) -> Option<Option<i32>> {
    if value == "auto" {
        Some(None)
    } else {
        // Negative margins are not supported; clamp them to zero.
        length(value, viewport, 16).map(|number| Some(number.clamp(0, 256)))
    }
}

/// The first family in a `font-family` list that maps to an installed
/// generic face. Web fonts are skipped in favor of their fallbacks.
fn family(value: &str) -> Option<Family> {
    value.split(',').find_map(|name| {
        let name = name.trim().trim_matches(['"', '\'']).trim();
        Some(match name {
            "serif" | "georgia" | "times" | "times new roman" | "cambria" | "garamond"
            | "palatino" | "book antiqua" | "baskerville" | "merriweather" | "lora"
            | "playfair display" | "pt serif" | "noto serif" | "source serif pro"
            | "libre baskerville" | "dejavu serif" | "liberation serif" | "fraunces" => {
                Family::Serif
            }
            "monospace" | "courier" | "courier new" | "consolas" | "menlo" | "monaco"
            | "source code pro" | "fira code" | "fira mono" | "jetbrains mono" | "roboto mono"
            | "dejavu sans mono" | "liberation mono" | "sfmono-regular" | "ui-monospace" => {
                Family::Mono
            }
            "sans-serif" | "system-ui" | "ui-sans-serif" | "-apple-system" | "arial"
            | "helvetica" | "helvetica neue" | "verdana" | "tahoma" | "segoe ui" | "roboto"
            | "open sans" | "opensans" | "lato" | "montserrat" | "inter" | "noto sans"
            | "source sans pro" | "ubuntu" | "dejavu sans" | "liberation sans" => Family::Sans,
            _ if name.starts_with("times") => Family::Serif,
            _ => return None,
        })
    })
}

/// `top`, `left` and friends: `auto`, a length that may be negative, or a
/// percentage of the containing block.
fn inset(value: &str, viewport: i32) -> Option<Option<Width>> {
    if value == "auto" {
        return Some(None);
    }
    if let Some(percent) = value.strip_suffix('%') {
        let percent: f32 = percent.parse().ok()?;
        return (-1000.0..=1000.0)
            .contains(&percent)
            .then_some(Some(Width::Percent(percent as i32)));
    }
    length(value, viewport, 16).map(|pixels| Some(Width::Pixels(pixels)))
}

/// The first `translate` function of a `transform`, which carousels and
/// sliding menus set from scripts. Other transforms are ignored.
fn translate(value: &str, viewport: i32) -> Option<[Option<Width>; 2]> {
    if value == "none" {
        return Some([None, None]);
    }
    let lower = value.to_ascii_lowercase();
    let start = lower.find("translate")?;
    let rest = &lower[start + "translate".len()..];
    let open = rest.find('(')?;
    let kind = &rest[..open];
    let close = rest.find(')')?;
    let arguments: Vec<&str> = rest[open + 1..close]
        .split(',')
        .map(|part| part.trim_matches(html_space))
        .collect();
    let amount = |value: &str| {
        if value == "0" {
            Some(None)
        } else {
            inset(value, viewport)
        }
    };
    match (kind, arguments.as_slice()) {
        ("x", [x]) => Some([amount(x)?, None]),
        ("y", [y]) => Some([None, amount(y)?]),
        ("", [x]) => Some([amount(x)?, None]),
        ("" | "3d", [x, y, ..]) => Some([amount(x)?, amount(y)?]),
        _ => None,
    }
}

fn growth(value: &str) -> Option<i32> {
    let value: f32 = value.parse().ok()?;
    (0.0..=64.0).contains(&value).then(|| value.ceil() as i32)
}

fn width(value: &str, viewport: i32) -> Option<Width> {
    if let Some(expression) = value
        .strip_prefix("calc(")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        return calc(expression, viewport);
    }
    if let Some(value) = value.strip_suffix('%') {
        let percent: f32 = value.parse().ok()?;
        (0.0..=1000.0)
            .contains(&percent)
            .then_some(Width::Percent(percent as i32))
    } else {
        length(value, viewport, 16)
            .filter(|number| (0..=8192).contains(number))
            .map(Width::Pixels)
    }
}

/// `calc()` with a sum of percentages and lengths, the form layouts use to
/// subtract gutters. Products, quotients and nested functions are not read.
fn calc(expression: &str, viewport: i32) -> Option<Width> {
    let (mut hundredths, mut pixels) = (0f32, 0i32);
    let mut sign = 1.0f32;
    let mut expect_term = true;
    for word in expression.split_ascii_whitespace() {
        match word {
            "+" | "-" if !expect_term => {
                sign = if word == "-" { -1.0 } else { 1.0 };
                expect_term = true;
            }
            _ if expect_term => {
                if let Some(percent) = word.strip_suffix('%') {
                    let percent: f32 = percent.parse().ok()?;
                    hundredths += sign * percent * 100.0;
                } else {
                    let length = length(word, viewport, 16)?;
                    pixels += if sign < 0.0 { -length } else { length };
                }
                expect_term = false;
            }
            _ => return None,
        }
    }
    (!expect_term && (-100_000.0..=100_000.0).contains(&hundredths) && pixels.abs() <= 8192)
        .then_some(Width::Calc(hundredths.round() as i32, pixels))
}

/// Converts a CSS length to pixels. `em` uses `font` as its base, `rem`
/// the 16 px root size, and viewport units the layout width.
fn length(value: &str, viewport: i32, font: i32) -> Option<i32> {
    if value == "0" {
        return Some(0);
    }
    let split = value
        .find(|ch: char| !(ch.is_ascii_digit() || matches!(ch, '.' | '-' | '+')))
        .unwrap_or(value.len());
    let (number, unit) = value.split_at(split);
    let number: f32 = number.parse().ok()?;
    let pixels = match unit {
        "px" => number,
        "rem" => number * 16.0,
        "em" => number * font as f32,
        "pt" => number * 4.0 / 3.0,
        "vw" => number * viewport as f32 / 100.0,
        "vh" => number * viewport as f32 * 0.65 / 100.0,
        _ => return None,
    };
    pixels
        .is_finite()
        .then(|| pixels.round().clamp(-8192.0, 8192.0) as i32)
}

fn font_size(value: &str, viewport: i32) -> Option<u16> {
    let size = match value {
        "xx-small" => 9,
        "x-small" => 10,
        "small" | "smaller" => 13,
        "medium" => 16,
        "large" | "larger" => 18,
        "x-large" => 24,
        "xx-large" => 32,
        _ if value.ends_with('%') => {
            let percent: f32 = value.strip_suffix('%')?.parse().ok()?;
            (16.0 * percent / 100.0).round() as i32
        }
        _ => length(value, viewport, 16)?,
    };
    Some(size.clamp(8, 96) as u16)
}

/// Splits a block body into declarations at semicolons outside parentheses
/// and strings, so `url(data:image/svg+xml;charset=utf8,...)` stays whole.
fn split_declarations(body: &str) -> impl Iterator<Item = &str> {
    let mut depth = 0usize;
    let mut quote = None;
    let mut start = 0;
    let mut parts = Vec::new();
    for (index, ch) in body.char_indices() {
        match (quote, ch) {
            (Some(open), _) if ch == open => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(ch),
            (None, '(') => depth += 1,
            (None, ')') => depth = depth.saturating_sub(1),
            (None, ';') if depth == 0 => {
                parts.push(&body[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    parts.push(&body[start..]);
    parts.into_iter()
}

/// The image, place and size in a `background` or `mask` value. Only the
/// first layer counts.
fn layer(value: &str) -> Layer {
    let first = split_top(value, ',').next().unwrap_or_default();
    let (main, size) = match split_top(first, '/').collect::<Vec<_>>()[..] {
        [main, size, ..] => (main, Some(size)),
        _ => (first, None),
    };
    let image = tokens(main)
        .find_map(|token| {
            let inner = token.strip_prefix("url(")?.strip_suffix(')')?.trim();
            let inner = inner
                .strip_prefix(['"', '\''])
                .and_then(|inner| inner.strip_suffix(['"', '\'']))
                .unwrap_or(inner);
            Some(super::assets::css_image_key(inner))
        })
        .unwrap_or(0);
    // The size follows the slash, before any repeat or box keywords.
    let fit = size
        .and_then(|size| {
            let words: Vec<&str> = tokens(size).take(2).collect();
            fit(&words.join(" ")).or_else(|| words.first().and_then(|word| fit(word)))
        })
        .unwrap_or_default();
    let words = tokens(main).filter(|token| {
        matches!(*token, "left" | "right" | "top" | "bottom" | "center") || token.ends_with('%')
    });
    Layer {
        image,
        fit,
        place: place(words),
    }
}

/// Splits at `separator` outside parentheses.
fn split_top(value: &str, separator: char) -> impl Iterator<Item = &str> {
    let mut depth = 0usize;
    let mut start = 0;
    let mut parts = Vec::new();
    for (index, ch) in value.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ if ch == separator && depth == 0 => {
                parts.push(&value[start..index]);
                start = index + ch.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&value[start..]);
    parts.into_iter()
}

fn fit(value: &str) -> Option<Fit> {
    let mut words = value.split_ascii_whitespace();
    let first = words.next()?;
    Some(match first {
        "contain" | "cover" | "100%" => Fit::Contain,
        "auto" => Fit::Auto,
        _ => {
            let size = |word: &str| {
                word.strip_suffix("px")
                    .and_then(|number| number.parse::<f32>().ok())
                    .filter(|number| number.is_finite() && (1.0..=4096.0).contains(number))
                    .map(|number| number.round() as i32)
            };
            Fit::Pixels(size(first)?, words.next().and_then(size))
        }
    })
}

/// `left top`, `center`, `50% 50%` and the like. A lone keyword names one
/// axis and centers the other.
fn place<'a>(words: impl Iterator<Item = &'a str>) -> [u8; 2] {
    let words: Vec<&str> = words.take(2).collect();
    let value = |word: &str| match word {
        "left" | "top" | "0%" | "0" => Some(0),
        "center" | "50%" => Some(1),
        "right" | "bottom" | "100%" => Some(2),
        _ => None,
    };
    match words[..] {
        [] => [0, 0],
        [only] => match only {
            "top" | "bottom" => [1, value(only).unwrap_or(0)],
            _ => [value(only).unwrap_or(0), 1],
        },
        [first, second] => {
            if matches!(first, "top" | "bottom") || matches!(second, "left" | "right") {
                [value(second).unwrap_or(0), value(first).unwrap_or(0)]
            } else {
                [value(first).unwrap_or(0), value(second).unwrap_or(0)]
            }
        }
        _ => [0, 0],
    }
}

/// Splits a value at spaces outside parentheses, so `rgb(0 0 0)` stays whole.
fn tokens(value: &str) -> impl Iterator<Item = &str> {
    let mut depth = 0usize;
    let mut start = 0;
    let mut parts = Vec::new();
    for (index, ch) in value.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ if ch.is_ascii_whitespace() && depth == 0 => {
                parts.push(&value[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    parts.push(&value[start..]);
    parts.into_iter().filter(|part| !part.is_empty())
}

fn line_height(value: &str, viewport: i32) -> Option<LineHeight> {
    let scale = |number: f32| (number * 100.0).round() as i32;
    if let Ok(number) = value.parse::<f32>() {
        return Some(LineHeight::Scale(scale(number)));
    }
    if let Some(percent) = value.strip_suffix('%') {
        return Some(LineHeight::Scale(scale(
            percent.parse::<f32>().ok()? / 100.0,
        )));
    }
    if let Some(em) = value.strip_suffix("em").filter(|_| !value.ends_with("rem")) {
        return Some(LineHeight::Scale(scale(em.parse().ok()?)));
    }
    Some(LineHeight::Pixels(length(value, viewport, 16)?))
}

fn transparent(value: &str) -> bool {
    matches!(value, "transparent" | "none" | "unset" | "initial")
        || color_alpha(value).is_some_and(|(_, alpha)| alpha < 0.1)
}

/// A background color and its alpha, kept apart so the window can blend it.
fn background_color(value: &str) -> Option<(Color, u8)> {
    let (color, alpha) = color_alpha(value)?;
    (alpha >= 0.1).then(|| (color, (alpha.clamp(0.0, 1.0) * 255.0).round() as u8))
}

fn color(value: &str) -> Option<Color> {
    let (Color(red, green, blue), alpha) = color_alpha(value)?;
    // Without compositing, translucent colors are blended over white.
    let blend = |channel: u8| (f32::from(channel) * alpha + 255.0 * (1.0 - alpha)).round() as u8;
    (alpha >= 0.1).then(|| Color(blend(red), blend(green), blend(blue)))
}

/// A CSS color with its alpha, for `canvas` styles.
pub fn parse_color(value: &str) -> Option<(Color, f32)> {
    let value = value.trim().to_ascii_lowercase();
    if value == "transparent" {
        return Some((Color(0, 0, 0), 0.0));
    }
    color_alpha(&value)
}

fn color_alpha(value: &str) -> Option<(Color, f32)> {
    if let Some(arguments) = value
        .strip_prefix("rgba(")
        .or_else(|| value.strip_prefix("rgb("))
        .and_then(|value| value.strip_suffix(')'))
    {
        let parts: Vec<&str> = arguments
            .split([',', '/', ' '])
            .filter(|part| !part.is_empty())
            .collect();
        let channel = |part: &str| -> Option<u8> {
            Some(match part.strip_suffix('%') {
                Some(percent) => (percent.parse::<f32>().ok()? * 2.55)
                    .round()
                    .clamp(0.0, 255.0) as u8,
                None => part.parse::<f32>().ok()?.round().clamp(0.0, 255.0) as u8,
            })
        };
        let alpha = parts.get(3).map_or(Some(1.0), |part| alpha(part))?;
        return Some((
            Color(
                channel(parts.first()?)?,
                channel(parts.get(1)?)?,
                channel(parts.get(2)?)?,
            ),
            alpha,
        ));
    }
    if let Some(arguments) = value
        .strip_prefix("hsla(")
        .or_else(|| value.strip_prefix("hsl("))
        .and_then(|value| value.strip_suffix(')'))
    {
        let parts: Vec<&str> = arguments
            .split([',', '/', ' '])
            .filter(|part| !part.is_empty())
            .collect();
        let hue: f32 = parts.first()?.trim_end_matches("deg").parse().ok()?;
        let percent = |part: &str| -> Option<f32> {
            Some(part.strip_suffix('%')?.parse::<f32>().ok()? / 100.0)
        };
        let (saturation, lightness) = (percent(parts.get(1)?)?, percent(parts.get(2)?)?);
        let alpha = parts.get(3).map_or(Some(1.0), |part| alpha(part))?;
        let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
        let hue = hue.rem_euclid(360.0) / 60.0;
        let x = chroma * (1.0 - (hue % 2.0 - 1.0).abs());
        let (r, g, b) = match hue as u8 {
            0 => (chroma, x, 0.0),
            1 => (x, chroma, 0.0),
            2 => (0.0, chroma, x),
            3 => (0.0, x, chroma),
            4 => (x, 0.0, chroma),
            _ => (chroma, 0.0, x),
        };
        let m = lightness - chroma / 2.0;
        let channel = |value: f32| ((value + m) * 255.0).round().clamp(0.0, 255.0) as u8;
        return Some((Color(channel(r), channel(g), channel(b)), alpha));
    }
    let hex = match value {
        "black" => "000000",
        "white" => "ffffff",
        "red" => "ff0000",
        "green" => "008000",
        "blue" => "0000ff",
        "gray" | "grey" => "808080",
        "silver" => "c0c0c0",
        "darkgray" | "darkgrey" => "a9a9a9",
        "lightgray" | "lightgrey" => "d3d3d3",
        "whitesmoke" => "f5f5f5",
        "navy" => "000080",
        "maroon" => "800000",
        "orange" => "ffa500",
        "yellow" => "ffff00",
        "purple" => "800080",
        "teal" => "008080",
        "transparent" => return Some((Color(0, 0, 0), 0.0)),
        _ => value.strip_prefix('#')?,
    };
    let digit = |index| u8::from_str_radix(hex.get(index..index + 1)?, 16).ok();
    let pair = |index| u8::from_str_radix(hex.get(index..index + 2)?, 16).ok();
    match hex.len() {
        3 | 4 => Some((
            Color(digit(0)? * 17, digit(1)? * 17, digit(2)? * 17),
            if hex.len() == 4 {
                f32::from(digit(3)? * 17) / 255.0
            } else {
                1.0
            },
        )),
        6 | 8 => Some((
            Color(pair(0)?, pair(2)?, pair(4)?),
            if hex.len() == 8 {
                f32::from(pair(6)?) / 255.0
            } else {
                1.0
            },
        )),
        _ => None,
    }
}

fn alpha(value: &str) -> Option<f32> {
    let alpha = match value.strip_suffix('%') {
        Some(percent) => percent.parse::<f32>().ok()? / 100.0,
        None => value.parse().ok()?,
    };
    Some(f32::clamp(alpha, 0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(css: &str, viewport: i32) -> Stylesheet {
        let nodes = crate::parse(&format!("<style>{css}</style>")).unwrap();
        Stylesheet::from_document(&nodes, &HashMap::new(), &[], viewport, false)
    }

    fn style(sheet: &Stylesheet, name: &str, class: &str) -> Style {
        let attrs = vec![("class".to_owned(), class.to_owned())];
        let element = Element {
            name,
            attrs: &attrs,
            first_child: false,
            before: Before::Unknown,
        };
        sheet.style(element, &[], Style::default())
    }

    #[test]
    fn calc_sums_percentages_and_lengths() {
        assert_eq!(width("calc(50% - 20px)", 800), Some(Width::Calc(5000, -20)));
        assert_eq!(Width::Calc(5000, -20).resolve(840), 400);
        assert_eq!(
            width("calc(100% - 2rem + 4px)", 800),
            Some(Width::Calc(10000, -28))
        );
        assert_eq!(
            width("calc(33.333% - 10px)", 800).map(|w| w.resolve(300)),
            Some(89)
        );
        assert_eq!(width("calc(50% * 2)", 800), None);
        assert_eq!(width("calc(50% -)", 800), None);
    }

    #[test]
    fn ancestor_filter_skips_only_selectors_that_cannot_match() {
        let css = ".menu .item b { color: red } nav b { color: blue } .x + b { color: green }";
        let sheet = sheet(css, 800);
        let attrs = |class: &str| vec![("class".to_owned(), class.to_owned())];
        let (menu, item, plain) = (attrs("menu"), attrs("item"), attrs("other"));
        let element = |name, attrs| Element {
            name,
            attrs,
            first_child: false,
            before: Before::Unknown,
        };
        let b = element("b", &[]);
        let red = sheet.style(
            b,
            &[element("div", &menu), element("span", &item)],
            Style::default(),
        );
        assert_eq!(red.color, Color(255, 0, 0));
        let none = sheet.style(
            b,
            &[element("div", &plain), element("span", &item)],
            Style::default(),
        );
        assert_eq!(none.color, Style::default().color);
        let blue = sheet.style(b, &[element("nav", &plain)], Style::default());
        assert_eq!(blue.color, Color(0, 0, 255));
    }

    #[test]
    fn semicolons_inside_urls_and_strings_do_not_end_declarations() {
        let parts: Vec<&str> = split_declarations(
            "mask:url(data:image/svg+xml;charset=utf8,x);content:'a;b';color:red",
        )
        .collect();
        assert_eq!(
            parts,
            [
                "mask:url(data:image/svg+xml;charset=utf8,x)",
                "content:'a;b'",
                "color:red"
            ]
        );
        let layer = layer("url(\"a.svg\") no-repeat center / 20px 10px");
        assert_eq!(layer.image, super::super::assets::css_image_key("A.svg"));
        assert_eq!(layer.place, [1, 1]);
        assert_eq!(layer.fit, Fit::Pixels(20, Some(10)));
        assert_eq!(place(["top"].into_iter()), [1, 0]);
        assert_eq!(place(["right", "bottom"].into_iter()), [2, 2]);
        assert_eq!(fit("cover"), Some(Fit::Contain));
    }

    #[test]
    fn media_queries_follow_the_viewport_and_skip_other_at_rules() {
        let css = "
            @font-face { font-family: X; src: url(x.woff2) }
            @keyframes spin { from { width: 1px } to { width: 2px } }
            .a { padding: 1px }
            @media print, screen and (min-width: 40em) { .a { padding: 2px } }
            @media (max-width: 600px) { .a { padding: 3px } }
            @supports (display: grid) { @media screen { .b { padding: 4px } } }
            .c { padding: 5px }";
        let wide = sheet(css, 900);
        assert_eq!(style(&wide, "div", "a").padding, [2; 4]);
        assert_eq!(style(&wide, "div", "b").padding, [4; 4]);
        assert_eq!(style(&wide, "div", "c").padding, [5; 4]);
        assert_eq!(style(&sheet(css, 500), "div", "a").padding, [3; 4]);
        assert!(!media_matches("print", 900));
        assert!(!media_matches("not screen", 900));
        assert!(media_matches(
            "only screen and (min-width:768px) and (max-width:1023px)",
            900
        ));
    }

    #[test]
    fn values_accept_variables_relative_units_and_functional_colors() {
        let css = ":root { --brand: #00f; --space: 1rem }
            .a { color: var(--brand); padding: var(--space); margin: var(--missing, 2em) }
            .b { color: rgb(255 0 0 / 50%) !important; background: hsl(120, 100%, 25%) }
            .c { background-color: rgba(0, 0, 0, 0); font-size: 1.5rem; width: 50vw }";
        let sheet = sheet(css, 800);
        let a = style(&sheet, "p", "a");
        assert_eq!(a.color, Color(0, 0, 255));
        assert_eq!(a.padding, [16; 4]);
        assert_eq!(a.margin, [Some(32); 4]);
        let b = style(&sheet, "p", "b");
        assert_eq!(b.color, Color(255, 128, 128));
        assert_eq!(b.background, Some(Color(0, 128, 0)));
        let c = style(&sheet, "p", "c");
        assert_eq!(c.background, None);
        assert_eq!(c.size, 24);
        assert_eq!(c.width.map(|width| width.resolve(0)), Some(400));
    }

    #[test]
    fn font_families_map_to_installed_faces_and_italic_inherits() {
        let sheet = sheet(
            ".a{font-family:OGloboTitleFont, Georgia, serif}.b{font:italic 700 14px/1.2 'Fira Code', monospace}\
             .c{font-family:SomeWebFont}",
            900,
        );
        assert!(style(&sheet, "p", "a").family == Family::Serif);
        let b = style(&sheet, "p", "b");
        assert!(b.family == Family::Mono && b.italic && b.bold && b.size == 14);
        assert!(style(&sheet, "p", "c").family == Family::Sans);
        let em = Element {
            name: "em",
            attrs: &[],
            first_child: false,
            before: Before::Unknown,
        };
        assert!(sheet.style(em, &[], Style::default()).italic);
    }

    #[test]
    fn invisible_and_fixed_overlays_leave_the_flow() {
        let css = "#curtain { position: fixed; opacity: 0; visibility: hidden }
            .ghost { opacity: 0 } .seen { visibility: visible }
            .open { opacity: .7; visibility: visible; position: static }";
        let sheet = sheet(css, 800);
        assert!(style(&sheet, "div", "ghost").display == Display::None);
        assert!(style(&sheet, "div", "seen").display == Display::Block);
        assert!(style(&sheet, "div", "ghost open").display == Display::Block);
        let attrs = vec![("id".to_owned(), "curtain".to_owned())];
        let curtain = Element {
            name: "div",
            attrs: &attrs,
            first_child: false,
            before: Before::Unknown,
        };
        assert!(sheet.style(curtain, &[], Style::default()).display == Display::None);
    }

    #[test]
    fn flex_basis_sizes_items_and_decoration_is_inherited() {
        let css = ".main { flex: 0 0 66% } .side { flex: 1 } .auto { flex: auto }
            .plain { text-decoration: none } .sized { flex-basis: 200px }";
        let sheet = sheet(css, 800);
        let main = style(&sheet, "div", "main");
        assert_eq!(main.width.map(|width| width.resolve(600)), Some(396));
        assert!(!main.zero_basis && main.flex_grow == 0);
        let side = style(&sheet, "div", "side");
        assert!(side.zero_basis && side.flex_grow == 1 && side.width.is_none());
        assert!(!style(&sheet, "div", "auto").zero_basis);
        assert_eq!(
            style(&sheet, "div", "sized")
                .width
                .map(|width| width.resolve(0)),
            Some(200)
        );
        let plain = style(&sheet, "a", "plain");
        let attrs = Vec::new();
        let child = Element {
            name: "span",
            attrs: &attrs,
            first_child: true,
            before: Before::Unknown,
        };
        assert_eq!(sheet.style(child, &[], plain).underline, Some(false));
    }

    #[test]
    fn indexed_rules_keep_specificity_and_source_order() {
        let css =
            "div.x { padding: 1px } .x { padding: 2px } * { margin: 3px } .y.x { padding: 4px }";
        let sheet = sheet(css, 800);
        assert_eq!(style(&sheet, "div", "x").padding, [1; 4]);
        assert_eq!(style(&sheet, "span", "x").padding, [2; 4]);
        assert_eq!(style(&sheet, "span", "y x").padding, [4; 4]);
        assert_eq!(style(&sheet, "span", "").margin, [Some(3); 4]);
    }

    #[test]
    fn logical_properties_and_escaped_class_selectors_match() {
        let css = r"
            .drawer { position: fixed; inset-inline-start: -280px; inset-block: 10px 20px; padding-inline: 4px 8px; margin-block-start: 6px; }
            .rOeITkjXmih5b-CVntJQQw\=\= { color: red; }
            .md\:flex { display: flex; }
        ";
        let sheet = sheet(css, 800);
        let drawer = style(&sheet, "div", "drawer");
        assert_eq!(drawer.inset[Side::Left as usize], Some(Width::Pixels(-280)));
        assert_eq!(drawer.inset[Side::Top as usize], Some(Width::Pixels(10)));
        assert_eq!(drawer.inset[Side::Bottom as usize], Some(Width::Pixels(20)));
        assert_eq!(drawer.padding, [0, 8, 0, 4]);
        assert_eq!(drawer.margin[Side::Top as usize], Some(6));
        assert_eq!(
            style(&sheet, "div", "rOeITkjXmih5b-CVntJQQw==").color,
            Color(255, 0, 0)
        );
        assert!(style(&sheet, "div", "md:flex").display == Display::Flex);
    }
}
