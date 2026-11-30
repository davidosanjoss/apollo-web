//! Inline `<svg>` support. The engine serializes each SVG subtree back to XML
//! and the renderer process rasterizes it inside the sandbox; layout then
//! places the bitmap like an `<img>`.
//!
//! The HTML tokenizer lowercases names, so camelCase SVG names are restored
//! before the markup reaches an XML parser.

use super::css::attr;
use crate::Node;
use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
    hash::{DefaultHasher, Hash, Hasher},
};

/// Inline SVGs rasterized per page and the size of each serialized subtree.
pub const MAX_INLINE: usize = 128;
pub const MAX_MARKUP_BYTES: usize = 128 * 1024;
/// Shared definitions (`<symbol>`, gradients) one SVG may pull from others.
const MAX_SHARED: usize = 512;

/// A serialized inline SVG, keyed for `Assets::image_keys`.
#[derive(Debug, PartialEq, Eq)]
pub struct InlineSvg {
    pub key: String,
    pub markup: String,
}

/// Key of an inline SVG in `Assets::image_keys`. It hashes the subtree as
/// written, so layout finds it without resolving shared definitions again.
pub fn key(node: &Node) -> Option<String> {
    let markup = serialize(node, &HashMap::new())?;
    let mut hasher = DefaultHasher::new();
    markup.hash(&mut hasher);
    Some(format!("svg:{:016x}", hasher.finish()))
}

/// The CSS pixel size an inline SVG asks for: `width`/`height` attributes,
/// else the `viewBox`, else the HTML default for replaced elements.
pub fn size(attrs: &[(String, String)]) -> (i32, i32) {
    let number = |name| {
        attr(attrs, name)
            .map(|value| value.trim().trim_end_matches("px"))
            .and_then(|value| value.parse::<f32>().ok())
            .filter(|value| value.is_finite() && *value >= 1.0 && *value <= 4096.0)
    };
    let view = attr(attrs, "viewbox").and_then(|value| {
        let parts: Vec<f32> = value
            .split(|ch: char| ch == ',' || crate::html_space(ch))
            .filter(|part| !part.is_empty())
            .filter_map(|part| part.parse().ok())
            .collect();
        match parts[..] {
            [_, _, width, height] if width > 0.0 && height > 0.0 => Some((width, height)),
            _ => None,
        }
    });
    let (width, height) = match (number("width"), number("height"), view) {
        (Some(width), Some(height), _) => (width, height),
        (Some(width), None, Some((w, h))) => (width, width * h / w),
        (None, Some(height), Some((w, h))) => (height * w / h, height),
        (None, None, Some((w, h))) => (w, h),
        _ => (300.0, 150.0),
    };
    (
        (width.round() as i32).clamp(1, 4096),
        (height.round() as i32).clamp(1, 4096),
    )
}

/// Collects the outermost `<svg>` elements in document order. Each one carries
/// the definitions it references from other SVGs, as icon sprites do with
/// `<use href="#icon">` pointing at a hidden `<symbol>`.
pub fn collect(nodes: &[Node]) -> Vec<InlineSvg> {
    let mut roots = Vec::new();
    find_roots(nodes, &mut roots);
    let mut shared = HashMap::new();
    for root in &roots {
        definitions(root, &mut shared);
    }
    let mut seen = HashSet::new();
    let mut output = Vec::new();
    for root in roots {
        if output.len() == MAX_INLINE {
            break;
        }
        let Some(key) = key(root) else { continue };
        if !seen.insert(key.clone()) {
            continue;
        }
        if let Some(markup) = serialize(root, &shared) {
            output.push(InlineSvg { key, markup });
        }
    }
    output
}

fn find_roots<'a>(nodes: &'a [Node], roots: &mut Vec<&'a Node>) {
    for node in nodes {
        if let Node::Element { name, children, .. } = node {
            if name == "svg" {
                roots.push(node);
            } else if !matches!(name.as_str(), "head" | "script" | "style" | "template") {
                find_roots(children, roots);
            }
        }
    }
}

/// Elements with an id inside SVGs, which other SVGs may reference.
fn definitions<'a>(node: &'a Node, shared: &mut HashMap<&'a str, &'a Node>) {
    if let Node::Element {
        attrs, children, ..
    } = node
    {
        if let Some(id) = attr(attrs, "id")
            && shared.len() < MAX_SHARED
        {
            shared.entry(id).or_insert(node);
        }
        for child in children {
            definitions(child, shared);
        }
    }
}

/// Serializes an `<svg>` subtree as XML. Shared definitions referenced but
/// not defined locally are appended inside `<defs>`.
fn serialize(node: &Node, shared: &HashMap<&str, &Node>) -> Option<String> {
    let mut output = String::new();
    let mut local = HashSet::new();
    let mut wanted = Vec::new();
    write_element(node, &mut output, &mut local, &mut wanted, true)?;
    if !shared.is_empty() {
        let mut defs = String::new();
        let mut index = 0;
        while index < wanted.len() && index < 64 {
            let id = wanted[index].clone();
            index += 1;
            if local.contains(&id) {
                continue;
            }
            if let Some(definition) = shared.get(id.as_str()) {
                local.insert(id);
                write_element(definition, &mut defs, &mut local, &mut wanted, false)?;
            }
        }
        if !defs.is_empty() {
            let end = output.rfind("</svg>")?;
            output.insert_str(end, &format!("<defs>{defs}</defs>"));
        }
    }
    (output.len() <= MAX_MARKUP_BYTES).then_some(output)
}

fn write_element(
    node: &Node,
    output: &mut String,
    local: &mut HashSet<String>,
    wanted: &mut Vec<String>,
    root: bool,
) -> Option<()> {
    if output.len() > MAX_MARKUP_BYTES {
        return None;
    }
    match node {
        Node::Text(text) => escape(text, output),
        Node::Element {
            name,
            attrs,
            children,
        } => {
            // Scripts never run here; foreign HTML is not rendered by resvg.
            if matches!(name.as_str(), "script" | "foreignobject" | "style") {
                return Some(());
            }
            let name = element_name(name);
            output.push('<');
            output.push_str(name);
            if root {
                output.push_str(r#" xmlns="http://www.w3.org/2000/svg""#);
                output.push_str(r#" xmlns:xlink="http://www.w3.org/1999/xlink""#);
            }
            for (attribute, value) in attrs {
                if attribute.starts_with("on") || attribute.starts_with("xmlns") {
                    continue;
                }
                if attribute == "id" {
                    local.insert(value.clone());
                }
                references(value, attribute, wanted);
                let _ = write!(output, " {}=\"", attribute_name(attribute));
                escape(value, output);
                output.push('"');
            }
            if children.is_empty() {
                output.push_str("/>");
            } else {
                output.push('>');
                for child in children {
                    write_element(child, output, local, wanted, false)?;
                }
                let _ = write!(output, "</{name}>");
            }
        }
    }
    Some(())
}

/// Ids named by `href="#id"` or `url(#id)`.
fn references(value: &str, attribute: &str, wanted: &mut Vec<String>) {
    if wanted.len() >= 64 {
        return;
    }
    if matches!(attribute, "href" | "xlink:href")
        && let Some(id) = value.trim().strip_prefix('#')
    {
        wanted.push(id.to_owned());
    }
    let mut rest = value;
    while let Some(start) = rest.find("url(#") {
        rest = &rest[start + 5..];
        let end = rest.find(')').unwrap_or(rest.len());
        wanted.push(rest[..end].trim_matches(['"', '\'']).to_owned());
        rest = &rest[end..];
    }
}

fn escape(text: &str, output: &mut String) {
    for ch in text.chars() {
        match ch {
            '&' => output.push_str("&amp;"),
            '<' => output.push_str("&lt;"),
            '>' => output.push_str("&gt;"),
            '"' => output.push_str("&quot;"),
            _ => output.push(ch),
        }
    }
}

fn element_name(name: &str) -> &str {
    match name {
        "clippath" => "clipPath",
        "lineargradient" => "linearGradient",
        "radialgradient" => "radialGradient",
        "textpath" => "textPath",
        "feblend" => "feBlend",
        "fecolormatrix" => "feColorMatrix",
        "fecomposite" => "feComposite",
        "feflood" => "feFlood",
        "fegaussianblur" => "feGaussianBlur",
        "femerge" => "feMerge",
        "femergenode" => "feMergeNode",
        "feoffset" => "feOffset",
        "fedropshadow" => "feDropShadow",
        _ => name,
    }
}

fn attribute_name(name: &str) -> &str {
    match name {
        "viewbox" => "viewBox",
        "preserveaspectratio" => "preserveAspectRatio",
        "gradientunits" => "gradientUnits",
        "gradienttransform" => "gradientTransform",
        "patternunits" => "patternUnits",
        "patterncontentunits" => "patternContentUnits",
        "patterntransform" => "patternTransform",
        "clippathunits" => "clipPathUnits",
        "maskunits" => "maskUnits",
        "maskcontentunits" => "maskContentUnits",
        "filterunits" => "filterUnits",
        "primitiveunits" => "primitiveUnits",
        "stddeviation" => "stdDeviation",
        "spreadmethod" => "spreadMethod",
        "markerwidth" => "markerWidth",
        "markerheight" => "markerHeight",
        "markerunits" => "markerUnits",
        "refx" => "refX",
        "refy" => "refY",
        "textlength" => "textLength",
        "lengthadjust" => "lengthAdjust",
        "pathlength" => "pathLength",
        _ => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_svg_case_and_resolves_shared_symbols() {
        let nodes = crate::parse(
            r##"<svg style="display:none"><symbol id="lupa" viewBox="0 0 10 10"><path d="M0 0h10"/></symbol></svg>
            <p><svg width="20" height="20"><use xlink:href="#lupa"/></svg></p>"##,
        )
        .unwrap();
        let svgs = collect(&nodes);
        assert_eq!(svgs.len(), 2);
        let icon = &svgs[1].markup;
        assert!(icon.starts_with(r#"<svg xmlns="http://www.w3.org/2000/svg""#));
        assert!(icon.contains(r##"<use xlink:href="#lupa"/>"##), "{icon}");
        assert!(
            icon.contains(r#"<defs><symbol id="lupa" viewBox="0 0 10 10">"#),
            "{icon}"
        );
        let Some(Node::Element { children, .. }) = nodes
            .iter()
            .find(|node| matches!(node, Node::Element { name, .. } if name == "p"))
        else {
            panic!("p")
        };
        assert_eq!(key(&children[0]).as_deref(), Some(svgs[1].key.as_str()));
    }

    #[test]
    fn drops_scripts_and_event_handlers() {
        let nodes =
            crate::parse(r#"<svg onload="x()"><script>alert(1)</script><rect/></svg>"#).unwrap();
        let markup = &collect(&nodes)[0].markup;
        assert!(
            !markup.contains("onload") && !markup.contains("alert"),
            "{markup}"
        );
    }

    #[test]
    fn size_comes_from_attributes_or_view_box() {
        let attrs = |list: &[(&str, &str)]| -> Vec<(String, String)> {
            list.iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect()
        };
        assert_eq!(size(&attrs(&[("viewbox", "0 0 24 12")])), (24, 12));
        assert_eq!(
            size(&attrs(&[("width", "48"), ("viewbox", "0 0 24 12")])),
            (48, 24)
        );
        assert_eq!(size(&attrs(&[])), (300, 150));
    }
}
