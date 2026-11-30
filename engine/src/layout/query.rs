//! Shared CSS matching for script queries.
use super::css::selector::{Element, Selector};
use crate::Node;

pub struct Query(Vec<Selector>);

impl Query {
    pub fn parse(source: &str) -> Option<Self> {
        if source.len() > 512 {
            return None;
        }
        let selectors = source
            .split(',')
            .map(Selector::parse)
            .collect::<Option<Vec<_>>>()?;
        Some(Self(selectors))
    }

    pub fn matches(&self, mut nodes: &[Node], path: &[usize]) -> bool {
        let mut ancestors = Vec::new();
        for (depth, &index) in path.iter().enumerate() {
            let Some(Node::Element {
                name,
                attrs,
                children,
            }) = nodes.get(index)
            else {
                return false;
            };
            let first_child = !nodes[..index]
                .iter()
                .any(|node| matches!(node, Node::Element { .. }));
            let element = Element {
                name,
                attrs,
                first_child,
            };
            if depth + 1 == path.len() {
                return self
                    .0
                    .iter()
                    .any(|selector| selector.matches(element, &ancestors));
            }
            ancestors.push(element);
            nodes = children;
        }
        false
    }
}
