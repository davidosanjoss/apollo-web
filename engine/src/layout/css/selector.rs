use super::attr;
use crate::html_space;

const MAX_COMPONENTS: usize = 8;

#[derive(Clone, Copy)]
pub(in crate::layout) struct Element<'a> {
    pub name: &'a str,
    pub attrs: &'a [(String, String)],
    pub first_child: bool,
}

pub(in crate::layout) struct Selector {
    first: Compound,
    rest: Vec<(Combinator, Compound)>,
}

pub(super) enum Key<'a> {
    Id(&'a str),
    Class(&'a str),
    Tag(&'a str),
    Any,
}

#[derive(Clone, Copy)]
enum Combinator {
    Child,
    Descendant,
}

#[derive(Default)]
struct Compound {
    tag: Option<String>,
    ids: Vec<String>,
    classes: Vec<String>,
    first_child_count: usize,
}

impl Selector {
    pub(in crate::layout) fn parse(source: &str) -> Option<Self> {
        let source = source.trim_matches(html_space);
        if source.len() > 256 {
            return None;
        }
        let (first, mut source) = Compound::parse(source)?;
        let mut rest = Vec::new();
        while !source.is_empty() {
            if rest.len() == MAX_COMPONENTS - 1 {
                return None;
            }
            let after_space = source.trim_start_matches(html_space);
            let (combinator, next) = if let Some(next) = after_space.strip_prefix('>') {
                (Combinator::Child, next.trim_start_matches(html_space))
            } else if after_space.len() != source.len() {
                (Combinator::Descendant, after_space)
            } else {
                return None;
            };
            let (compound, next) = Compound::parse(next)?;
            rest.push((combinator, compound));
            source = next;
        }
        Some(Self { first, rest })
    }

    /// The most selective part of the rightmost compound, used to index rules.
    pub(super) fn key(&self) -> Key<'_> {
        let target = self
            .rest
            .last()
            .map_or(&self.first, |(_, compound)| compound);
        if let Some(id) = target.ids.first() {
            Key::Id(id)
        } else if let Some(class) = target.classes.first() {
            Key::Class(class)
        } else if let Some(tag) = &target.tag {
            Key::Tag(tag)
        } else {
            Key::Any
        }
    }

    pub(super) fn specificity(&self) -> (usize, usize, usize) {
        std::iter::once(&self.first)
            .chain(self.rest.iter().map(|(_, compound)| compound))
            .fold((0, 0, 0), |(ids, classes, tags), compound| {
                (
                    ids + compound.ids.len(),
                    classes + compound.classes.len() + compound.first_child_count,
                    tags + usize::from(compound.tag.is_some()),
                )
            })
    }

    pub(in crate::layout) fn matches(
        &self,
        current: Element<'_>,
        ancestors: &[Element<'_>],
    ) -> bool {
        let Some((_, target)) = self.rest.last() else {
            return self.first.matches(current);
        };
        if !target.matches(current) || self.rest.len() > ancestors.len() {
            return false;
        }

        // Track matching prefixes at the immediate parent and anywhere above it.
        // A descendant combinator may match an ancestor beyond the nearest candidate.
        let mut parent = [false; MAX_COMPONENTS];
        let mut above = [false; MAX_COMPONENTS];
        for element in ancestors.iter().copied().chain(std::iter::once(current)) {
            let mut here = [false; MAX_COMPONENTS];
            here[0] = self.first.matches(element);
            for (index, (combinator, compound)) in self.rest.iter().enumerate() {
                let preceding = match combinator {
                    Combinator::Child => parent[index],
                    Combinator::Descendant => above[index],
                };
                here[index + 1] = preceding && compound.matches(element);
            }
            for (previous, current) in above.iter_mut().zip(here) {
                *previous |= current;
            }
            parent = here;
        }
        parent[self.rest.len()]
    }
}

impl Compound {
    fn parse(source: &str) -> Option<(Self, &str)> {
        let mut remaining = source;
        let mut compound = Self::default();
        if let Some(rest) = remaining.strip_prefix('*') {
            remaining = rest;
        } else if let Some((tag, rest)) = identifier(remaining) {
            compound.tag = Some(tag.to_ascii_lowercase());
            remaining = rest;
        }
        while let Some(prefix @ ('.' | '#' | ':')) = remaining.chars().next() {
            let (name, rest) = identifier(&remaining[1..])?;
            match prefix {
                '.' => compound.classes.push(name.to_owned()),
                '#' => compound.ids.push(name.to_owned()),
                ':' if name.eq_ignore_ascii_case("first-child") => compound.first_child_count += 1,
                _ => return None,
            }
            remaining = rest;
        }
        (source.len() != remaining.len()).then_some((compound, remaining))
    }

    fn matches(&self, element: Element<'_>) -> bool {
        (self.first_child_count == 0 || element.first_child)
            && self.tag.as_deref().is_none_or(|tag| tag == element.name)
            && self
                .ids
                .iter()
                .all(|id| attr(element.attrs, "id") == Some(id.as_str()))
            && self.classes.iter().all(|class| {
                attr(element.attrs, "class")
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
