//! The document's paint list is independent of the window and rasterizer.

mod css;

use crate::{Node, html_space};
use css::{Display, Element, Style, Stylesheet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Color(pub u8, pub u8, pub u8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Paint {
    Fill(Rect, Color),
    Text {
        bounds: Rect,
        value: String,
        size: u16,
        color: Color,
        link: Option<usize>,
    },
}

#[derive(Debug, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Page {
    pub commands: Vec<Paint>,
    pub height: i32,
    links: Vec<String>,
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
                Paint::Fill(..) => 0,
            })
            .sum();
        let links = self.links.capacity() * size_of::<String>()
            + self.links.iter().map(String::capacity).sum::<usize>();
        (commands + text_bytes + links) as u64
    }

    #[cfg(feature = "serde")]
    pub fn validate(&self) -> bool {
        const LIMIT: i32 = 128 * 1024 * 1024;
        (0..=LIMIT).contains(&self.height)
            && self
                .links
                .iter()
                .all(|link| link.len() <= crate::MAX_INPUT_BYTES)
            && self.commands.iter().all(|command| {
                let bounds = match command {
                    Paint::Fill(bounds, _) => bounds,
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
                    .all(|value| (0..=LIMIT).contains(&value))
            })
    }

    pub fn link_at(&self, x: i32, y: i32) -> Option<&str> {
        self.commands.iter().rev().find_map(|command| {
            let Paint::Text { bounds, link, .. } = command else {
                return None;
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

pub fn layout(nodes: &[Node], width: i32, measure: impl FnMut(&str, u16) -> i32) -> Page {
    let sheet = Stylesheet::from_document(nodes);
    let mut state = Layout {
        page: Page {
            commands: Vec::new(),
            height: 0,
            links: Vec::new(),
        },
        sheet: &sheet,
        measure,
        y: 0,
        ancestors: Vec::new(),
    };
    let mut line = Line::new(0, width.max(1));
    state.nodes(nodes, Style::default(), None, &mut line);
    state.finish_line(&mut line);
    state.page.height = state.y;
    state.page
}

struct Line {
    left: i32,
    right: i32,
    x: i32,
    height: i32,
    pending_space: bool,
}

impl Line {
    fn new(left: i32, right: i32) -> Self {
        Self {
            left,
            right,
            x: left,
            height: 0,
            pending_space: false,
        }
    }
}

struct Layout<'a, 'nodes, F> {
    page: Page,
    sheet: &'a Stylesheet,
    measure: F,
    y: i32,
    ancestors: Vec<Element<'nodes>>,
}

impl<'nodes, F: FnMut(&str, u16) -> i32> Layout<'_, 'nodes, F> {
    fn finish_line(&mut self, line: &mut Line) {
        self.y += line.height;
        *line = Line::new(line.left, line.right);
    }

    fn nodes(
        &mut self,
        nodes: &'nodes [Node],
        inherited: Style,
        link: Option<usize>,
        line: &mut Line,
    ) {
        let mut first_child = true;
        for node in nodes {
            match node {
                Node::Text(text) => self.text(text, inherited, link, line),
                Node::Element {
                    name,
                    attrs,
                    children,
                } => {
                    let element = Element {
                        name,
                        attrs,
                        first_child,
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
                    if name == "br" {
                        line.height = line.height.max(line_height(style.size));
                        self.finish_line(line);
                        continue;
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

                    self.ancestors.push(element);
                    if style.display == Display::Block {
                        self.block(children, style, link, line);
                    } else {
                        self.nodes(children, style, link, line);
                    }
                    self.ancestors.pop();
                }
            }
        }
    }

    fn block(&mut self, nodes: &'nodes [Node], style: Style, link: Option<usize>, line: &mut Line) {
        self.finish_line(line);
        self.y += style.margin;
        let x = (line.left + style.margin).min(line.right - 1);
        let available = (line.right - x - style.margin).max(1);
        let width = style.width.unwrap_or(available).min(available);
        let mut bounds = Rect {
            x,
            y: self.y,
            width,
            height: 0,
        };
        let fill = style.background.map(|color| {
            let index = self.page.commands.len();
            self.page.commands.push(Paint::Fill(bounds, color));
            (index, color)
        });

        let padding = style.padding.min((width - 1) / 2);
        let mut inner = Line::new(x + padding, x + width - padding);
        self.y += style.padding;
        self.nodes(nodes, style, link, &mut inner);
        self.finish_line(&mut inner);
        self.y += style.padding;
        bounds.height = self.y - bounds.y;
        if let Some((index, color)) = fill {
            self.page.commands[index] = Paint::Fill(bounds, color);
        }
        self.y += style.margin;
    }

    fn text(&mut self, mut text: &str, style: Style, link: Option<usize>, line: &mut Line) {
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
        let width = (self.measure)(word, style.size).clamp(0, i32::MAX / 4);
        let mut gap = if line.pending_space && line.x > line.left {
            (self.measure)(" ", style.size).clamp(0, i32::MAX / 4)
        } else {
            0
        };
        if line.x > line.left && width + gap > line.right - line.x {
            self.finish_line(line);
            gap = 0;
        }
        let height = line_height(style.size);
        let bounds = Rect {
            x: line.x + gap,
            y: self.y,
            width,
            height,
        };
        line.x = (bounds.x + width).min(line.right);
        line.height = line.height.max(height);
        line.pending_space = false;
        self.page.commands.push(Paint::Text {
            bounds,
            value: word.to_owned(),
            size: style.size,
            color: style.color,
            link,
        });
    }
}

fn line_height(size: u16) -> i32 {
    i32::from(size) * 3 / 2
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(source: &str, width: i32) -> Page {
        layout(&crate::parse(source).unwrap(), width, |text, _| {
            text.chars().count() as i32 * 5
        })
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
                Paint::Fill(..) => None,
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
                Paint::Fill(..) => None,
            })
            .collect();
        assert_eq!(
            text,
            [("verde", Color(0, 128, 0)), ("azul", Color(0, 0, 255)),]
        );
    }

    #[test]
    fn paints_background_before_wrapped_text_and_hits_link_bounds() {
        let page = page(
            "<div style='width: 30px; margin: 2px; padding: 4px; background-color: #abc'>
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
                },
            ]
        );
        assert_eq!(page.link_at(6, 30), Some("next.html"));
        assert_eq!(page.link_at(21, 30), None);
    }
}
