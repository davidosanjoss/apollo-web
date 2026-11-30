use super::Color;
use crate::{Node, html_space, is_block};

const MAX_RULES: usize = 256;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Display {
    None,
    Inline,
    Block,
}

#[derive(Clone, Copy)]
pub(super) struct Style {
    pub(super) display: Display,
    pub(super) color: Color,
    pub(super) background: Option<Color>,
    pub(super) size: u16,
    pub(super) margin: i32,
    pub(super) padding: i32,
    pub(super) width: Option<i32>,
}

impl Default for Style {
    fn default() -> Self {
        Self {
            display: Display::Inline,
            color: Color(28, 33, 39),
            background: None,
            size: 16,
            margin: 0,
            padding: 0,
            width: None,
        }
    }
}

#[derive(Clone, Copy)]
enum Property {
    Display(Display),
    Color(Color),
    Background(Option<Color>),
    Size(u16),
    Margin(i32),
    Padding(i32),
    Width(Option<i32>),
}

impl Property {
    fn index(self) -> usize {
        match self {
            Self::Display(_) => 0,
            Self::Color(_) => 1,
            Self::Background(_) => 2,
            Self::Size(_) => 3,
            Self::Margin(_) => 4,
            Self::Padding(_) => 5,
            Self::Width(_) => 6,
        }
    }

    fn apply(self, style: &mut Style) {
        match self {
            Self::Display(value) => style.display = value,
            Self::Color(value) => style.color = value,
            Self::Background(value) => style.background = value,
            Self::Size(value) => style.size = value,
            Self::Margin(value) => style.margin = value,
            Self::Padding(value) => style.padding = value,
            Self::Width(value) => style.width = value,
        }
    }
}

struct Selector {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
}

impl Selector {
    fn parse(mut source: &str) -> Option<Self> {
        source = source.trim();
        if source.len() > 128 {
            return None;
        }
        let mut selector = Self {
            tag: None,
            id: None,
            classes: Vec::new(),
        };
        if let Some(rest) = source.strip_prefix('*') {
            source = rest;
        } else if !source.starts_with(['.', '#']) {
            let (name, rest) = identifier(source)?;
            selector.tag = Some(name.to_ascii_lowercase());
            source = rest;
        }
        while let Some(prefix) = source.as_bytes().first() {
            let (name, rest) = identifier(source.get(1..)?)?;
            match prefix {
                b'.' => selector.classes.push(name.to_owned()),
                b'#' if selector.id.is_none() => selector.id = Some(name.to_owned()),
                _ => return None,
            }
            source = rest;
        }
        Some(selector)
    }

    fn specificity(&self) -> (bool, usize, bool) {
        (self.id.is_some(), self.classes.len(), self.tag.is_some())
    }

    fn matches(&self, name: &str, attrs: &[(String, String)]) -> bool {
        self.tag.as_deref().is_none_or(|tag| tag == name)
            && self
                .id
                .as_deref()
                .is_none_or(|id| attr(attrs, "id") == Some(id))
            && self.classes.iter().all(|class| {
                attr(attrs, "class")
                    .is_some_and(|value| value.split(html_space).any(|part| part == class))
            })
    }
}

fn identifier(value: &str) -> Option<(&str, &str)> {
    let end = value
        .find(|ch: char| !(ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_')))
        .unwrap_or(value.len());
    (end != 0).then(|| value.split_at(end))
}

pub(super) fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

struct Rule {
    selector: Selector,
    declarations: [Option<Property>; 7],
}

#[derive(Default)]
pub(super) struct Stylesheet {
    rules: Vec<Rule>,
}

impl Stylesheet {
    pub(super) fn from_document(nodes: &[Node]) -> Self {
        let mut sheet = Self::default();
        sheet.collect(nodes);
        sheet.rules.sort_by_key(|rule| rule.selector.specificity());
        sheet
    }

    fn collect(&mut self, nodes: &[Node]) {
        for node in nodes {
            if let Node::Element { name, children, .. } = node {
                match name.as_str() {
                    "style" => {
                        for child in children {
                            if let Node::Text(css) = child {
                                self.add(css);
                            }
                        }
                    }
                    "template" | "script" => {}
                    _ => self.collect(children),
                }
            }
        }
    }

    fn add(&mut self, source: &str) {
        let mut css = String::new();
        let mut remaining = source;
        while let Some((before, comment)) = remaining.split_once("/*") {
            css.push_str(before);
            remaining = comment.split_once("*/").map_or("", |(_, after)| after);
        }
        css.push_str(remaining);
        for block in css
            .split_inclusive('}')
            .filter_map(|part| part.strip_suffix('}'))
        {
            let Some((selectors, body)) = block.split_once('{') else {
                continue;
            };
            let mut properties = [None; 7];
            for property in declarations(body) {
                properties[property.index()] = Some(property);
            }
            if properties.iter().all(Option::is_none) {
                continue;
            }
            for selector in selectors.split(',') {
                if self.rules.len() == MAX_RULES {
                    return;
                }
                if let Some(selector) = Selector::parse(selector) {
                    self.rules.push(Rule {
                        selector,
                        declarations: properties,
                    });
                }
            }
        }
    }

    pub(super) fn style(&self, name: &str, attrs: &[(String, String)], inherited: Style) -> Style {
        let mut style = Style {
            color: inherited.color,
            size: inherited.size,
            ..Style::default()
        };
        if is_block(name) || matches!(name, "html" | "body" | "pre" | "nav" | "aside") {
            style.display = Display::Block;
        }
        match name {
            "body" => style.padding = 8,
            "p" => style.margin = 8,
            "h1" => {
                style.size = 32;
                style.margin = 8;
            }
            "h2" => {
                style.size = 24;
                style.margin = 8;
            }
            "a" if attr(attrs, "href").is_some() => style.color = Color(26, 81, 167),
            _ => {}
        }
        for rule in &self.rules {
            if rule.selector.matches(name, attrs) {
                for property in rule.declarations.iter().flatten() {
                    property.apply(&mut style);
                }
            }
        }
        if let Some(source) = attr(attrs, "style") {
            for property in declarations(source) {
                property.apply(&mut style);
            }
        }
        style
    }
}

fn declarations(source: &str) -> impl Iterator<Item = Property> + '_ {
    source.split(';').filter_map(|item| {
        let (name, value) = item.split_once(':')?;
        let value = value.trim();
        match name.trim().to_ascii_lowercase().as_str() {
            "display" => Some(Property::Display(match value {
                "block" => Display::Block,
                "inline" => Display::Inline,
                "none" => Display::None,
                _ => return None,
            })),
            "color" => color(value).map(Property::Color),
            "background-color" if value == "transparent" => Some(Property::Background(None)),
            "background-color" => color(value).map(|color| Property::Background(Some(color))),
            "font-size" => pixels(value, 8, 96).map(|size| Property::Size(size as u16)),
            "margin" => pixels(value, 0, 256).map(Property::Margin),
            "padding" => pixels(value, 0, 256).map(Property::Padding),
            "width" if value == "auto" => Some(Property::Width(None)),
            "width" => pixels(value, 1, 8192).map(|width| Property::Width(Some(width))),
            _ => None,
        }
    })
}

fn pixels(value: &str, min: i32, max: i32) -> Option<i32> {
    let value = value
        .strip_suffix("px")
        .or_else(|| (value == "0").then_some(value))?;
    let number = value.parse().ok()?;
    (min..=max).contains(&number).then_some(number)
}

fn color(value: &str) -> Option<Color> {
    let hex = match value {
        "black" => "000000",
        "white" => "ffffff",
        "red" => "ff0000",
        "green" => "008000",
        "blue" => "0000ff",
        _ => value.strip_prefix('#')?,
    };
    match hex.len() {
        3 => {
            let digit = |index| u8::from_str_radix(hex.get(index..index + 1)?, 16).ok();
            Some(Color(digit(0)? * 17, digit(1)? * 17, digit(2)? * 17))
        }
        6 => {
            let pair = |index| u8::from_str_radix(hex.get(index..index + 2)?, 16).ok();
            Some(Color(pair(0)?, pair(2)?, pair(4)?))
        }
        _ => None,
    }
}
