use super::Color;
use crate::{Node, is_block};

pub(super) mod selector;
pub(super) use selector::Element;
use selector::Selector;

const MAX_RULES: usize = 256;
const PROPERTY_COUNT: usize = 20;

#[derive(Clone, Copy)]
pub(super) enum Width {
    Pixels(i32),
    Percent(i32),
}

impl Width {
    pub(super) fn resolve(self, available: i32) -> i32 {
        match self {
            Self::Pixels(value) => value,
            Self::Percent(value) => {
                (i64::from(available) * i64::from(value) / 100).min(8192) as i32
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
            "top" => Some(Self::Top),
            "right" => Some(Self::Right),
            "bottom" => Some(Self::Bottom),
            "left" => Some(Self::Left),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Display {
    None,
    Inline,
    Block,
    Flex,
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
    pub(super) gap: i32,
    pub(super) flex_grow: i32,
    pub(super) zero_basis: bool,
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
            gap: 0,
            flex_grow: 0,
            zero_basis: false,
        }
    }
}

#[derive(Clone, Copy)]
enum Property {
    Display(Display),
    Color(Color),
    Background(Option<Color>),
    Size(u16),
    Margin(Side, Option<i32>),
    Padding(Side, i32),
    Width(Option<Width>),
    MaxWidth(Option<Width>),
    Height(Option<i32>),
    BoxSizing(bool),
    FlexColumn(bool),
    Gap(i32),
    FlexGrow(i32),
    ZeroBasis(bool),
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
        }
    }

    fn apply(self, style: &mut Style) {
        match self {
            Self::Display(value) => style.display = value,
            Self::Color(value) => style.color = value,
            Self::Background(value) => style.background = value,
            Self::Size(value) => style.size = value,
            Self::Margin(side, value) => style.margin[side as usize] = value,
            Self::Padding(side, value) => style.padding[side as usize] = value,
            Self::Width(value) => style.width = value,
            Self::MaxWidth(value) => style.max_width = value,
            Self::Height(value) => style.height = value,
            Self::BoxSizing(value) => style.border_box = value,
            Self::FlexColumn(value) => style.flex_column = value,
            Self::Gap(value) => style.gap = value,
            Self::FlexGrow(value) => style.flex_grow = value,
            Self::ZeroBasis(value) => style.zero_basis = value,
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
    declarations: [Option<Property>; PROPERTY_COUNT],
}

#[derive(Default)]
pub(super) struct Stylesheet {
    rules: Vec<Rule>,
}

impl Stylesheet {
    pub(super) fn from_document(
        nodes: &[Node],
        external: &std::collections::HashMap<String, String>,
    ) -> Self {
        let mut sheet = Self::default();
        sheet.collect(nodes, external);
        sheet.rules.sort_by_key(|rule| rule.selector.specificity());
        sheet
    }

    fn collect(&mut self, nodes: &[Node], external: &std::collections::HashMap<String, String>) {
        for node in nodes {
            if let Node::Element {
                name,
                children,
                attrs,
            } = node
            {
                match name.as_str() {
                    "style" => {
                        for child in children {
                            if let Node::Text(css) = child {
                                self.add(css);
                            }
                        }
                    }
                    "link" if super::assets::stylesheet(attrs) => {
                        if let Some(css) = attr(attrs, "href").and_then(|href| external.get(href)) {
                            self.add(css);
                        }
                    }
                    "template" | "script" => {}
                    _ => self.collect(children, external),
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
            let mut properties = [None; PROPERTY_COUNT];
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
            }
            "h2" => {
                style.size = 24;
                style.margin = [Some(8); 4];
            }
            "a" if attr(attrs, "href").is_some() => style.color = Color(26, 81, 167),
            _ => {}
        }
        for rule in &self.rules {
            if rule.selector.matches(element, ancestors) {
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
    source
        .split(';')
        .filter_map(|item| {
            let (name, value) = item.split_once(':')?;
            let name = name.trim().to_ascii_lowercase();
            let value = value.trim().to_ascii_lowercase();
            declaration(&name, &value)
        })
        .flatten()
        .flatten()
}

fn declaration(name: &str, value: &str) -> Option<[Option<Property>; 4]> {
    let property = match name {
        "display" => Property::Display(match value {
            "block" => Display::Block,
            "inline" => Display::Inline,
            "none" => Display::None,
            "flex" => Display::Flex,
            _ => return None,
        }),
        "color" => Property::Color(color(value)?),
        "background-color" if value == "transparent" => Property::Background(None),
        "background-color" => Property::Background(Some(color(value)?)),
        "font-size" => Property::Size(pixels(value, 8, 96)? as u16),
        "flex" => {
            let grow = growth(value)?;
            return Some([
                Some(Property::FlexGrow(grow)),
                Some(Property::ZeroBasis(true)),
                None,
                None,
            ]);
        }
        "flex-grow" => Property::FlexGrow(growth(value)?),
        "gap" => Property::Gap(pixels(value, 0, 256)?),
        "flex-direction" if value == "row" => Property::FlexColumn(false),
        "flex-direction" if value == "column" => Property::FlexColumn(true),
        "width" if value == "auto" => Property::Width(None),
        "width" => Property::Width(Some(width(value)?)),
        "max-width" if value == "none" => Property::MaxWidth(None),
        "max-width" => Property::MaxWidth(Some(width(value)?)),
        "height" if value == "auto" => Property::Height(None),
        "height" => Property::Height(Some(pixels(value, 0, 8192)?)),
        "box-sizing" if value == "border-box" => Property::BoxSizing(true),
        "box-sizing" if value == "content-box" => Property::BoxSizing(false),
        "margin" => {
            let sides = shorthand(value, margin)?;
            return Some(std::array::from_fn(|i| {
                Some(Property::Margin(Side::ALL[i], sides[i]))
            }));
        }
        "padding" => {
            let sides = shorthand(value, |value| pixels(value, 0, 256))?;
            return Some(std::array::from_fn(|i| {
                Some(Property::Padding(Side::ALL[i], sides[i]))
            }));
        }
        _ if let Some(side) = name.strip_prefix("margin-").and_then(Side::parse) => {
            Property::Margin(side, margin(value)?)
        }
        _ if let Some(side) = name.strip_prefix("padding-").and_then(Side::parse) => {
            Property::Padding(side, pixels(value, 0, 256)?)
        }
        _ => return None,
    };
    Some([Some(property), None, None, None])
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

fn margin(value: &str) -> Option<Option<i32>> {
    if value == "auto" {
        Some(None)
    } else {
        pixels(value, 0, 256).map(Some)
    }
}

fn growth(value: &str) -> Option<i32> {
    let value = value.parse().ok()?;
    (0..=64).contains(&value).then_some(value)
}

fn width(value: &str) -> Option<Width> {
    if let Some(value) = value.strip_suffix('%') {
        let percent = value.parse().ok()?;
        (0..=1000)
            .contains(&percent)
            .then_some(Width::Percent(percent))
    } else {
        pixels(value, 0, 8192).map(Width::Pixels)
    }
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
