use super::css::attr;
use crate::Node;
use std::collections::HashMap;

pub const MAX_RESOURCES: usize = 12;
pub const MAX_IMAGE_PIXELS: usize = 256 * 1024;
pub const MAX_TOTAL_IMAGE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ResourceKind {
    Css,
    Png,
}

#[derive(Debug, Hash, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Resource {
    pub kind: ResourceKind,
    pub href: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Bitmap {
    pub fn valid(&self) -> bool {
        self.width > 0
            && self.height > 0
            && self.width <= 1024
            && self.height <= 1024
            && self.width as usize * self.height as usize <= MAX_IMAGE_PIXELS
            && self.rgba.len() == self.width as usize * self.height as usize * 4
    }
}

#[derive(Clone, Default)]
pub struct Assets {
    pub scripting: bool,
    pub styles: HashMap<String, String>,
    pub images: Vec<Bitmap>,
    pub image_keys: HashMap<String, usize>,
}

pub fn discover(nodes: &[Node]) -> Vec<Resource> {
    let mut found = Vec::new();
    discover_into(nodes, &mut found);
    found
}

fn discover_into(nodes: &[Node], found: &mut Vec<Resource>) {
    for node in nodes {
        if found.len() == MAX_RESOURCES {
            break;
        }
        if let Node::Element {
            name,
            attrs,
            children,
        } = node
        {
            let resource = match name.as_str() {
                "link" if stylesheet(attrs) => {
                    attr(attrs, "href").map(|href| (ResourceKind::Css, href))
                }
                "img" => attr(attrs, "src").map(|src| (ResourceKind::Png, src)),
                "template" | "script" => continue,
                _ => None,
            };
            if let Some((kind, href)) = resource
                && !href.is_empty()
                && href.len() <= 8192
                && !found
                    .iter()
                    .any(|entry| entry.kind == kind && entry.href == href)
            {
                found.push(Resource {
                    kind,
                    href: href.to_owned(),
                });
            }
            discover_into(children, found);
        }
    }
}

pub(super) fn stylesheet(attrs: &[(String, String)]) -> bool {
    attr(attrs, "rel").is_some_and(|value| {
        value
            .split_ascii_whitespace()
            .any(|token| token.eq_ignore_ascii_case("stylesheet"))
            && !value
                .split_ascii_whitespace()
                .any(|token| token.eq_ignore_ascii_case("alternate"))
    }) && attr(attrs, "media")
        .is_none_or(|value| value.is_empty() || value == "all" || value == "screen")
}
