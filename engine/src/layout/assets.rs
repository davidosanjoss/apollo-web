use super::css::attr;
use crate::Node;
use std::collections::HashMap;

/// References a document may load: stylesheets, images and scripts.
pub const MAX_RESOURCES: usize = 64;
/// Bitmaps per page: fetched images plus rasterized inline SVGs.
pub const MAX_IMAGES: usize = MAX_RESOURCES + super::svg::MAX_INLINE;
/// Largest decoded image after scaling it down to display size.
pub const MAX_IMAGE_PIXELS: usize = 256 * 1024;
pub const MAX_IMAGE_SIDE: u32 = 1024;
/// Decoded RGBA bytes for all images of one page.
pub const MAX_TOTAL_IMAGE_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ResourceKind {
    Css,
    Image,
    Script,
}

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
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
    #[cfg_attr(feature = "serde", serde(with = "base64_bytes"))]
    pub rgba: Vec<u8>,
}

/// Binary fields cross the sandbox as base64 instead of JSON number arrays,
/// which would take up to four bytes per byte.
#[cfg(feature = "serde")]
pub mod base64_bytes {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(bytes))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let text = String::deserialize(deserializer)?;
        STANDARD.decode(text).map_err(serde::de::Error::custom)
    }
}

impl Bitmap {
    pub fn valid(&self) -> bool {
        self.width > 0
            && self.height > 0
            && self.width <= MAX_IMAGE_SIDE
            && self.height <= MAX_IMAGE_SIDE
            && self.width as usize * self.height as usize <= MAX_IMAGE_PIXELS
            && self.rgba.len() == self.width as usize * self.height as usize * 4
    }
}

#[derive(Clone, Default)]
pub struct Assets {
    pub scripting: bool,
    /// Height of the window, for `position: fixed`; zero when unknown.
    pub viewport_height: i32,
    /// Element-hiding selectors from the shield's cosmetic filters.
    pub hidden: Vec<String>,
    pub styles: HashMap<String, String>,
    pub images: Vec<Bitmap>,
    pub image_keys: HashMap<String, usize>,
    /// Images that CSS names in `background-image` and `mask`, by
    /// [`css_image_key`]: the bitmap and its size in CSS pixels.
    pub css_images: HashMap<u64, CssImage>,
    /// CSS image keys already tried, decoded or not, so a page that keeps
    /// changing does not decode the same broken URL again.
    pub css_tried: std::collections::HashSet<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CssImage {
    pub bitmap: usize,
    pub width: i32,
    pub height: i32,
}

/// Inline images that CSS may name per page, the longest URL read, and
/// their decoded RGBA bytes, a budget apart from the page images so photos
/// cannot crowd out icons.
pub const MAX_CSS_IMAGES: usize = 64;
pub const MAX_CSS_IMAGE_URL: usize = 64 * 1024;
pub const MAX_CSS_IMAGE_BYTES: usize = 1024 * 1024;
/// What one page may carry in all: page images plus CSS images.
pub const MAX_PAGE_IMAGES: usize = MAX_IMAGES + MAX_CSS_IMAGES;
pub const MAX_PAGE_IMAGE_BYTES: usize = MAX_TOTAL_IMAGE_BYTES + MAX_CSS_IMAGE_BYTES;

/// Key of a URL written in CSS. The stylesheet parser sees values in lower
/// case, so the key ignores case; the renderer decodes the original text.
pub fn css_image_key(url: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    for byte in url.trim().bytes() {
        byte.to_ascii_lowercase().hash(&mut hasher);
    }
    // Zero means "no image" in styles.
    hasher.finish().max(1)
}

/// Collects `url(data:image/...)` references in stylesheet text, in order
/// and without repeats.
pub fn css_data_images<'a>(css: &'a str, found: &mut Vec<&'a str>) {
    let mut rest = css;
    while found.len() < MAX_CSS_IMAGES
        && let Some(start) = rest.find("url(")
    {
        rest = &rest[start + 4..];
        let trimmed = rest.trim_start();
        let (url, after) = match trimmed.chars().next() {
            Some(quote @ ('"' | '\'')) => match trimmed[1..].find(quote) {
                Some(end) => (&trimmed[1..1 + end], &trimmed[2 + end..]),
                None => break,
            },
            _ => match trimmed.find(')') {
                Some(end) => (trimmed[..end].trim_end(), &trimmed[end..]),
                None => break,
            },
        };
        rest = after;
        if url.len() <= MAX_CSS_IMAGE_URL
            && url
                .get(..11)
                .is_some_and(|head| head.eq_ignore_ascii_case("data:image/"))
            && !found.contains(&url)
        {
            found.push(url);
        }
    }
}

/// The text of `<style>` elements and `style` attributes, where pages and
/// their scripts put most inline images.
pub fn inline_css(nodes: &[Node]) -> Vec<&str> {
    let mut output = Vec::new();
    let mut stack: Vec<&Node> = nodes.iter().rev().collect();
    while let Some(node) = stack.pop() {
        if let Node::Element {
            name,
            attrs,
            children,
        } = node
        {
            if let Some(style) = attr(attrs, "style") {
                output.push(style);
            }
            if name == "style" {
                output.extend(children.iter().filter_map(|child| match child {
                    Node::Text(text) => Some(text.as_str()),
                    _ => None,
                }));
            } else if !matches!(name.as_str(), "script" | "template") {
                stack.extend(children.iter().rev());
            }
        }
    }
    output
}

/// Limits for the class and id names a document reports to the shield.
pub const MAX_NAMES: usize = 4096;
pub const MAX_NAME_BYTES: usize = 128;
pub const MAX_HIDDEN: usize = 4096;

/// What the main process needs from a document before rendering it.
#[derive(Debug, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Discovery {
    pub resources: Vec<Resource>,
    pub classes: Vec<String>,
    pub ids: Vec<String>,
}

/// Collects subresources plus the distinct class and id names, which select
/// the generic element-hiding rules that apply to this page.
pub fn discover_document(nodes: &[Node], scripting: bool) -> Discovery {
    let mut classes = std::collections::BTreeSet::new();
    let mut ids = std::collections::BTreeSet::new();
    names(nodes, &mut classes, &mut ids);
    Discovery {
        resources: discover(nodes, scripting),
        classes: classes.into_iter().collect(),
        ids: ids.into_iter().collect(),
    }
}

fn names(
    nodes: &[Node],
    classes: &mut std::collections::BTreeSet<String>,
    ids: &mut std::collections::BTreeSet<String>,
) {
    for node in nodes {
        if let Node::Element {
            attrs, children, ..
        } = node
        {
            let short = |name: &&str| !name.is_empty() && name.len() <= MAX_NAME_BYTES;
            if let Some(id) = attr(attrs, "id").filter(short)
                && ids.len() < MAX_NAMES
            {
                ids.insert(id.to_owned());
            }
            for class in attr(attrs, "class")
                .unwrap_or_default()
                .split(crate::html_space)
                .filter(short)
            {
                if classes.len() < MAX_NAMES {
                    classes.insert(class.to_owned());
                }
            }
            names(children, classes, ids);
        }
    }
}

pub fn discover(nodes: &[Node], scripting: bool) -> Vec<Resource> {
    let mut found = Vec::new();
    discover_into(nodes, &mut found, scripting);
    found
}

fn discover_into(nodes: &[Node], found: &mut Vec<Resource>, scripting: bool) {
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
                "img" => image_source(attrs).map(|src| (ResourceKind::Image, src)),
                "script" if scripting && script_type(attrs).is_some() => {
                    attr(attrs, "src").map(|src| (ResourceKind::Script, src))
                }
                "template" | "script" => continue,
                "noscript" if scripting => continue,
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
            discover_into(children, found, scripting);
        }
    }
}

/// Picks the image URL the page would show without JavaScript. Lazy-loading
/// libraries often leave `src` empty or as a `data:` placeholder and keep the
/// real address in `data-src` or a `srcset`.
pub fn image_source(attrs: &[(String, String)]) -> Option<&str> {
    let usable = |value: &&str| {
        let value = value.trim();
        !value.is_empty() && !value.starts_with("data:")
    };
    attr(attrs, "src")
        .filter(usable)
        .or_else(|| attr(attrs, "data-src").filter(usable))
        .or_else(|| {
            ["srcset", "data-srcset"]
                .into_iter()
                .filter_map(|name| attr(attrs, name))
                .find_map(srcset_candidate)
        })
        .map(str::trim)
}

/// Chooses the `srcset` candidate closest to 640 CSS pixels wide.
fn srcset_candidate(srcset: &str) -> Option<&str> {
    srcset
        .split(',')
        .filter_map(|candidate| {
            let mut parts = candidate.split_ascii_whitespace();
            let url = parts.next().filter(|url| !url.starts_with("data:"))?;
            let width = parts
                .next()
                .and_then(|descriptor| descriptor.strip_suffix('w'))
                .and_then(|width| width.parse::<i64>().ok())
                .unwrap_or(640);
            Some(((width - 640).abs(), url))
        })
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, url)| url)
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

/// Returns whether a supported script element is a module.
pub fn script_type(attrs: &[(String, String)]) -> Option<bool> {
    let kind = attr(attrs, "type")
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    match kind.as_str() {
        ""
        | "text/javascript"
        | "application/javascript"
        | "text/ecmascript"
        | "application/ecmascript"
        | "application/x-javascript" => Some(false),
        "module" => Some(true),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attrs(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(name, value)| ((*name).into(), (*value).into()))
            .collect()
    }

    #[test]
    fn image_source_prefers_real_addresses_over_lazy_placeholders() {
        assert_eq!(image_source(&attrs(&[("src", "a.jpg")])), Some("a.jpg"));
        assert_eq!(
            image_source(&attrs(&[
                ("src", "data:image/gif;base64,R0"),
                ("data-src", "b.jpg")
            ])),
            Some("b.jpg")
        );
        assert_eq!(
            image_source(&attrs(&[("srcset", "s.jpg 200w, m.jpg 600w, l.jpg 1600w")])),
            Some("m.jpg")
        );
        assert_eq!(
            image_source(&attrs(&[("data-srcset", "x.jpg 1x, y.jpg 2x")])),
            Some("x.jpg")
        );
        assert_eq!(image_source(&attrs(&[("src", " ")])), None);
    }
}
