#![forbid(unsafe_code)]

pub const MAX_INPUT_BYTES: usize = 4 * 1024 * 1024;
const MAX_DEPTH: usize = 128;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    InputTooLarge,
    TreeTooDeep,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InputTooLarge => write!(f, "HTML excede {MAX_INPUT_BYTES} bytes"),
            Self::TreeTooDeep => write!(f, "árvore HTML excede {MAX_DEPTH} níveis"),
        }
    }
}

impl std::error::Error for Error {}

#[derive(Debug, PartialEq, Eq)]
pub enum Token {
    Start {
        name: String,
        attrs: Vec<(String, String)>,
        /// `<path/>`: only meaningful inside SVG, where it closes the element.
        self_closing: bool,
    },
    End(String),
    Text(String),
}

pub fn tokenize(input: &str) -> Result<Vec<Token>, Error> {
    if input.len() > MAX_INPUT_BYTES {
        return Err(Error::InputTooLarge);
    }
    let mut input = input.strip_prefix('\u{feff}').unwrap_or(input);
    let mut tokens = Vec::new();
    while !input.is_empty() {
        if let Some(comment) = input.strip_prefix("<!--") {
            input = comment.split_once("-->").map_or("", |(_, rest)| rest);
        } else if input
            .get(..9)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("<!doctype"))
        {
            input = input.split_once('>').map_or("", |(_, rest)| rest);
        } else if let Some((token, rest)) = tag(input) {
            tokens.push(token);
            input = rest;
        } else {
            let first = input.chars().next().expect("nonempty input").len_utf8();
            let end = input[first..]
                .find('<')
                .map_or(input.len(), |index| index + first);
            tokens.push(Token::Text(decode_entities(&input[..end])));
            input = &input[end..];
        }

        // This first subset treats script and style bodies as opaque text.
        if let Some(Token::Start { name, .. }) = tokens.last()
            && matches!(name.as_str(), "script" | "style")
        {
            let end_tag = format!("</{name}");
            let end = input
                .as_bytes()
                .windows(end_tag.len())
                .enumerate()
                .find_map(|(index, window)| {
                    let after = input.as_bytes().get(index + window.len());
                    (window.eq_ignore_ascii_case(end_tag.as_bytes())
                        && after.is_some_and(|byte| byte.is_ascii_whitespace() || *byte == b'>'))
                    .then_some(index)
                })
                .unwrap_or(input.len());
            if end != 0 {
                tokens.push(Token::Text(input[..end].to_owned()));
                input = &input[end..];
            }
        }
    }
    Ok(tokens)
}

fn tag(input: &str) -> Option<(Token, &str)> {
    let rest = input.strip_prefix('<')?;
    let (closing, rest) = rest
        .strip_prefix('/')
        .map_or((false, rest), |rest| (true, rest));
    if !rest.as_bytes().first()?.is_ascii_alphabetic() {
        return None;
    }
    let name_end = rest
        .find(|ch: char| !(ch.is_ascii_alphanumeric() || matches!(ch, '-' | ':')))
        .unwrap_or(rest.len());
    let name = rest[..name_end].to_ascii_lowercase();
    let mut rest = rest[name_end..].trim_start_matches(html_space);
    if closing {
        return Some((Token::End(name), rest.strip_prefix('>')?));
    }
    let mut attrs = Vec::new();
    let mut seen = std::collections::HashSet::new();
    loop {
        if let Some(after) = rest.strip_prefix('>') {
            return Some((
                Token::Start {
                    name,
                    attrs,
                    self_closing: false,
                },
                after,
            ));
        }
        if let Some(after) = rest.strip_prefix("/>") {
            return Some((
                Token::Start {
                    name,
                    attrs,
                    self_closing: true,
                },
                after,
            ));
        }
        let end = rest
            .find(|ch| html_space(ch) || matches!(ch, '=' | '>' | '/' | '<' | '"' | '\''))
            .unwrap_or(rest.len());
        if end == 0 {
            return None;
        }
        let attr = rest[..end].to_ascii_lowercase();
        rest = rest[end..].trim_start_matches(html_space);
        let mut value = "";
        if let Some(after) = rest.strip_prefix('=') {
            rest = after.trim_start_matches(html_space);
            if let Some(quote @ ('"' | '\'')) = rest.chars().next() {
                let (quoted, after) = rest[1..].split_once(quote)?;
                value = quoted;
                rest = after;
            } else {
                let end = rest
                    .find(|ch| html_space(ch) || matches!(ch, '>' | '<'))
                    .unwrap_or(rest.len());
                value = &rest[..end];
                rest = &rest[end..];
            }
        }
        if seen.insert(attr.clone()) {
            attrs.push((attr, decode_entities(value)));
        }
        rest = rest.trim_start_matches(html_space);
    }
}

fn html_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{c}')
}

fn decode_entities(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut rest = input;
    while let Some((before, after)) = rest.split_once('&') {
        output.push_str(before);
        // Bound the candidate scan even for repeated ampersands without semicolons.
        let decoded = after
            .as_bytes()
            .iter()
            .take(16)
            .position(|&byte| byte == b';')
            .and_then(|end| {
                let name = after.get(..end)?;
                let ch = match name {
                    "amp" => '&',
                    "lt" => '<',
                    "gt" => '>',
                    "quot" => '"',
                    "apos" => '\'',
                    "nbsp" => '\u{a0}',
                    _ => {
                        let number = name.strip_prefix('#')?;
                        let (radix, digits) = number
                            .strip_prefix(['x', 'X'])
                            .map_or((10, number), |digits| (16, digits));
                        let code = u32::from_str_radix(digits, radix).ok()?;
                        char::from_u32(code)
                            .filter(|&ch| ch != '\0')
                            .unwrap_or('\u{fffd}')
                    }
                };
                Some((ch, &after[end + 1..]))
            });
        if let Some((ch, tail)) = decoded {
            output.push(ch);
            rest = tail;
        } else {
            output.push('&');
            rest = after;
        }
    }
    output.push_str(rest);
    output
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    Element {
        name: String,
        attrs: Vec<(String, String)>,
        children: Vec<Node>,
    },
    Text(String),
}

pub fn parse(input: &str) -> Result<Vec<Node>, Error> {
    let mut roots = Vec::new();
    let mut open = Vec::new();
    for token in tokenize(input)? {
        match token {
            Token::Start {
                name,
                attrs,
                self_closing,
            } => {
                // Foreign content: inside <svg>, "/>" closes the element.
                let foreign = self_closing
                    && (name == "svg"
                        || open.iter().any(|element: &Element| element.name == "svg"));
                let implicit_close = match name.as_str() {
                    "li" => open
                        .iter()
                        .rposition(|element: &Element| {
                            matches!(element.name.as_str(), "li" | "ul" | "ol")
                        })
                        .filter(|&index| open[index].name == "li"),
                    name if is_block(name) => open.iter().rposition(|element| element.name == "p"),
                    _ => None,
                };
                if let Some(index) = implicit_close {
                    close_to(&mut open, &mut roots, index);
                }
                let element = Element {
                    name,
                    attrs,
                    children: Vec::new(),
                };
                if foreign
                    || matches!(
                        element.name.as_str(),
                        "area"
                            | "base"
                            | "br"
                            | "col"
                            | "embed"
                            | "hr"
                            | "img"
                            | "input"
                            | "link"
                            | "meta"
                            | "param"
                            | "source"
                            | "track"
                            | "wbr"
                    )
                {
                    children(&mut open, &mut roots).push(element.into_node());
                } else {
                    if open.len() == MAX_DEPTH {
                        return Err(Error::TreeTooDeep);
                    }
                    open.push(element);
                }
            }
            Token::End(name) => {
                if let Some(index) = open.iter().rposition(|element| element.name == name) {
                    close_to(&mut open, &mut roots, index);
                }
            }
            Token::Text(text) => children(&mut open, &mut roots).push(Node::Text(text)),
        }
    }
    close_to(&mut open, &mut roots, 0);
    Ok(roots)
}

struct Element {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<Node>,
}

impl Element {
    fn into_node(self) -> Node {
        Node::Element {
            name: self.name,
            attrs: self.attrs,
            children: self.children,
        }
    }
}

fn children<'a>(open: &'a mut [Element], roots: &'a mut Vec<Node>) -> &'a mut Vec<Node> {
    open.last_mut()
        .map_or(roots, |element| &mut element.children)
}

fn close_to(open: &mut Vec<Element>, roots: &mut Vec<Node>, depth: usize) {
    while open.len() > depth {
        let element = open.pop().expect("open element");
        children(open, roots).push(element.into_node());
    }
}

fn is_block(name: &str) -> bool {
    matches!(
        name,
        "article"
            | "blockquote"
            | "div"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hr"
            | "li"
            | "main"
            | "ol"
            | "p"
            | "section"
            | "ul"
    )
}

pub fn render_text(nodes: &[Node]) -> String {
    let mut output = String::new();
    let mut pending_space = false;
    paint(nodes, &mut output, &mut pending_space);
    output.trim_matches(html_space).to_owned()
}

fn paint(nodes: &[Node], output: &mut String, pending_space: &mut bool) {
    for node in nodes {
        match node {
            Node::Text(text) => {
                for ch in text.chars() {
                    if html_space(ch) {
                        *pending_space = true;
                    } else {
                        if *pending_space && !output.is_empty() && !output.ends_with('\n') {
                            output.push(' ');
                        }
                        *pending_space = false;
                        output.push(ch);
                    }
                }
            }
            Node::Element { name, children, .. } => match name.as_str() {
                "head" | "script" | "style" | "svg" | "template" => {}
                "br" => {
                    output.push('\n');
                    *pending_space = false;
                }
                name if is_block(name) => {
                    line_break(output, pending_space);
                    paint(children, output, pending_space);
                    line_break(output, pending_space);
                }
                _ => paint(children, output, pending_space),
            },
        }
    }
}

fn line_break(output: &mut String, pending_space: &mut bool) {
    if !output.is_empty() && !output.ends_with('\n') {
        output.push('\n');
    }
    *pending_space = false;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_closing_tags_close_only_inside_svg() {
        let nodes = parse(r#"<svg><path d="M0"/><circle r="1"/></svg><div/>x"#).unwrap();
        let Node::Element { children, .. } = &nodes[0] else {
            panic!("svg")
        };
        assert_eq!(children.len(), 2, "{children:?}");
        // In HTML, "/>" on a normal element is ignored, so the text is a child.
        let Node::Element { children, .. } = &nodes[1] else {
            panic!("div")
        };
        assert_eq!(children, &[Node::Text("x".into())]);
    }

    #[test]
    fn parses_attributes_and_entities() {
        let tokens =
            tokenize(r#"<A HREF="a>b&amp;c" href=ignored checked>Olá &#x1F680;</A>"#).unwrap();
        assert_eq!(
            tokens,
            vec![
                Token::Start {
                    name: "a".into(),
                    attrs: vec![
                        ("href".into(), "a>b&c".into()),
                        ("checked".into(), String::new())
                    ],
                    self_closing: false,
                },
                Token::Text("Olá 🚀".into()),
                Token::End("a".into()),
            ]
        );
    }

    #[test]
    fn recovers_open_elements_and_ignores_unmatched_closing_tags() {
        let nodes = parse("<p>um <b>pedaço<p>dois</xyz><ul><li>três<li>quatro").unwrap();
        assert_eq!(render_text(&nodes), "um pedaço\ndois\ntrês\nquatro");
    }

    #[test]
    fn handles_utf8_and_preserves_nonbreaking_space() {
        assert_eq!(
            render_text(&parse("É&nbsp;isso < 2").unwrap()),
            "É\u{a0}isso < 2"
        );
        assert_eq!(render_text(&parse("é").unwrap()), "é");
    }

    #[test]
    fn script_markup_stays_out_of_the_document_tree() {
        let nodes = parse("<script>let x = '<div>'; </script><p>visível</p>").unwrap();
        assert_eq!(nodes.len(), 2);
        assert_eq!(render_text(&nodes), "visível");
    }

    #[test]
    fn limits_document_size_and_depth() {
        assert_eq!(
            tokenize(&"x".repeat(MAX_INPUT_BYTES + 1)),
            Err(Error::InputTooLarge)
        );
        assert_eq!(
            parse(&"<div>".repeat(MAX_DEPTH + 1)),
            Err(Error::TreeTooDeep)
        );
    }
}

pub mod layout;
