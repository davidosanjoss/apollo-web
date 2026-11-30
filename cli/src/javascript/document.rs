use apollo_engine::{Node, layout::query::Query};

const MAX_ELEMENTS: usize = 256;
pub const MAX_TEXT: usize = 4096;
const MAX_CLASS: usize = 1024;

// Edits can replace children by text only. Original element paths never acquire a new element.
pub(super) struct Document {
    nodes: Vec<Node>,
    changed: bool,
    paths: Vec<Vec<usize>>,
}

impl Document {
    pub fn new(nodes: &[Node]) -> Self {
        let mut paths = Vec::new();
        index(nodes, &mut Vec::new(), &mut paths);
        Self {
            nodes: nodes.to_vec(),
            changed: false,
            paths,
        }
    }

    pub fn commit(&mut self, nodes: &mut [Node]) {
        if self.changed {
            nodes.clone_from_slice(&self.nodes);
            self.changed = false;
        }
    }

    fn node(&self, handle: usize) -> Option<&Node> {
        let mut nodes = self.nodes.as_slice();
        let (last, ancestors) = self.paths.get(handle)?.split_last()?;
        for &index in ancestors {
            let Node::Element { children, .. } = nodes.get(index)? else {
                return None;
            };
            nodes = children;
        }
        nodes
            .get(*last)
            .filter(|node| matches!(node, Node::Element { .. }))
    }

    pub fn id(&self, id: &str) -> Option<u32> {
        (0..self.paths.len())
            .find(|&handle| {
                self.node(handle).is_some_and(|node| {
            matches!(node, Node::Element { attrs, .. } if attr(attrs, "id") == Some(id))
        })
            })
            .map(|handle| handle as u32)
    }

    pub fn select(&self, selector: &str) -> Option<Vec<u32>> {
        let query = Query::parse(selector)?;
        Some(
            self.paths
                .iter()
                .enumerate()
                .filter(|(_, path)| query.matches(&self.nodes, path))
                .map(|(handle, _)| handle as u32)
                .collect(),
        )
    }

    pub fn button(&self, handle: u32) -> bool {
        matches!(self.node(handle as usize), Some(Node::Element { name, attrs, .. })
            if name == "button" && attr(attrs, "type").is_some_and(|value| value.eq_ignore_ascii_case("button"))
                && attr(attrs, "disabled").is_none())
    }

    pub fn read(&self, handle: u32, property: &str) -> Option<String> {
        let Node::Element {
            attrs, children, ..
        } = self.node(handle as usize)?
        else {
            return None;
        };
        match property {
            "id" => Some(attr(attrs, "id").unwrap_or_default().to_owned()),
            "text" => {
                let mut text = String::new();
                text_content(children, &mut text);
                Some(text)
            }
            "class" => {
                let value = attr(attrs, "class").unwrap_or_default();
                Some(value[..value.floor_char_boundary(value.len().min(MAX_CLASS))].to_owned())
            }
            _ => None,
        }
    }

    pub fn write(&mut self, handle: u32, property: &str, value: String) {
        let Some((last, ancestors)) = self
            .paths
            .get(handle as usize)
            .and_then(|path| path.split_last())
        else {
            return;
        };
        let mut nodes = self.nodes.as_mut_slice();
        for &index in ancestors {
            let Some(Node::Element { children, .. }) = nodes.get_mut(index) else {
                return;
            };
            nodes = children;
        }
        let Some(Node::Element {
            attrs, children, ..
        }) = nodes.get_mut(*last)
        else {
            return;
        };
        match property {
            "text" if value.len() <= MAX_TEXT => {
                *children = vec![Node::Text(value)];
                self.changed = true;
            }
            "class" if value.len() <= MAX_CLASS => {
                self.changed = true;
                if let Some((_, old)) = attrs.iter_mut().find(|(key, _)| key == "class") {
                    *old = value;
                } else {
                    attrs.push(("class".into(), value));
                }
            }
            _ => {}
        }
    }
}

fn index(nodes: &[Node], path: &mut Vec<usize>, paths: &mut Vec<Vec<usize>>) {
    for (position, node) in nodes.iter().enumerate() {
        if paths.len() == MAX_ELEMENTS {
            return;
        }
        if let Node::Element { name, children, .. } = node {
            if matches!(
                name.as_str(),
                "template" | "script" | "style" | "link" | "meta"
            ) {
                continue;
            }
            path.push(position);
            paths.push(path.clone());
            index(children, path, paths);
            path.pop();
        }
    }
}

fn text_content(nodes: &[Node], text: &mut String) {
    for node in nodes {
        if text.len() >= MAX_TEXT {
            break;
        }
        match node {
            Node::Text(value) => {
                let end = value.floor_char_boundary(value.len().min(MAX_TEXT - text.len()));
                text.push_str(&value[..end]);
                if end < value.len() {
                    break;
                }
            }
            Node::Element { children, .. } => text_content(children, text),
        }
    }
}

pub(super) fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}
