use super::attr;
use crate::html_space;

const MAX_COMPONENTS: usize = 8;

#[derive(Clone, Copy)]
pub(in crate::layout) struct Element<'a> {
    pub name: &'a str,
    pub attrs: &'a [(String, String)],
    pub first_child: bool,
    /// What precedes the element among its siblings, for `+` and `~`.
    pub before: Before<'a>,
}

/// The siblings before an element: the nodes of a parsed document, or the
/// elements of a script DOM level.
#[derive(Clone, Copy, Default)]
pub(in crate::layout) enum Before<'a> {
    #[default]
    Unknown,
    Nodes(&'a [crate::Node]),
    Links(&'a [super::super::query::Link<'a>]),
}

impl<'a> Element<'a> {
    /// The element siblings before this one, nearest first.
    fn previous(self) -> impl Iterator<Item = Element<'a>> {
        let (nodes, links): (&[crate::Node], &[super::super::query::Link<'a>]) = match self.before {
            Before::Unknown => (&[], &[]),
            Before::Nodes(nodes) => (nodes, &[]),
            Before::Links(links) => (&[], links),
        };
        let from_nodes = (0..nodes.len())
            .rev()
            .filter_map(move |index| match &nodes[index] {
                crate::Node::Element { name, attrs, .. } => Some(Element {
                    name,
                    attrs,
                    first_child: !nodes[..index]
                        .iter()
                        .any(|node| matches!(node, crate::Node::Element { .. })),
                    before: Before::Nodes(&nodes[..index]),
                }),
                crate::Node::Text(_) => None,
            });
        let from_links = (0..links.len()).rev().map(move |index| Element {
            name: links[index].name,
            attrs: links[index].attrs,
            first_child: index == 0,
            before: Before::Links(&links[..index]),
        });
        from_nodes.chain(from_links)
    }
}

pub(in crate::layout) struct Selector {
    first: Compound,
    rest: Vec<(Combinator, Compound)>,
    /// Tags, ids and classes ancestors must have, as bits of an
    /// [`AncestorFilter`]; empty when siblings are involved.
    ancestors: AncestorFilter,
}

/// A Bloom filter of the tags, ids and classes of an element's ancestors.
/// A selector whose required ancestor parts are missing from it cannot
/// match, which skips walking the ancestor chain for most rules.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(in crate::layout) struct AncestorFilter([u64; 4]);

impl AncestorFilter {
    fn add(&mut self, kind: u8, token: &str) {
        // FNV-1a: tokens are short and this runs for every ancestor.
        let mut hash: u32 = 0x811c_9dc5;
        for byte in std::iter::once(kind).chain(token.bytes()) {
            hash = (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193);
        }
        let bit = (hash % 256) as usize;
        self.0[bit / 64] |= 1 << (bit % 64);
    }

    /// The filter of a chain of ancestors.
    pub(in crate::layout) fn of(ancestors: &[Element<'_>]) -> Self {
        let mut filter = Self::default();
        for element in ancestors {
            filter.add(b't', element.name);
            for (name, value) in element.attrs {
                match name.as_str() {
                    "id" => filter.add(b'#', value),
                    "class" => {
                        for class in value.split(html_space).filter(|class| !class.is_empty()) {
                            filter.add(b'.', class);
                        }
                    }
                    _ => {}
                }
            }
        }
        filter
    }

    fn contains(&self, required: &Self) -> bool {
        self.0
            .iter()
            .zip(required.0)
            .all(|(have, need)| have & need == need)
    }
}

pub(super) enum Key<'a> {
    Id(&'a str),
    Class(&'a str),
    Tag(&'a str),
    Any,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Combinator {
    Child,
    Descendant,
    /// `+`: the element right before.
    Adjacent,
    /// `~`: any element before.
    Sibling,
}

#[derive(Default)]
struct Compound {
    tag: Option<String>,
    ids: Vec<String>,
    classes: Vec<String>,
    attributes: Vec<Attribute>,
    first_child_count: usize,
    /// `:not()` arguments: the element must match none of them.
    negations: Vec<Compound>,
}

/// `[name]`, `[name=value]` and the prefix, suffix, substring, word and
/// language-dash forms. Values compare case-sensitively unless `i` is given.
struct Attribute {
    name: String,
    test: Option<(Operator, String, bool)>,
}

#[derive(Clone, Copy)]
enum Operator {
    Equals,
    Prefix,
    Suffix,
    Contains,
    Word,
    Dash,
}

impl Attribute {
    fn parse(source: &str) -> Option<(Self, &str)> {
        let end = source.find(']')?;
        let (inside, rest) = (&source[..end], &source[end + 1..]);
        let inside = inside.trim_matches(html_space);
        let split = inside.find(['=', '~', '|', '^', '$', '*']);
        let Some(split) = split else {
            let (name, tail) = identifier(inside)?;
            return tail.is_empty().then(|| {
                (
                    Self {
                        name: name.to_ascii_lowercase(),
                        test: None,
                    },
                    rest,
                )
            });
        };
        let name = inside[..split].trim_matches(html_space);
        let (name_part, tail) = identifier(name)?;
        if !tail.is_empty() {
            return None;
        }
        let after = &inside[split..];
        let (operator, value) = match after.as_bytes() {
            [b'=', ..] => (Operator::Equals, &after[1..]),
            [b'^', b'=', ..] => (Operator::Prefix, &after[2..]),
            [b'$', b'=', ..] => (Operator::Suffix, &after[2..]),
            [b'*', b'=', ..] => (Operator::Contains, &after[2..]),
            [b'~', b'=', ..] => (Operator::Word, &after[2..]),
            [b'|', b'=', ..] => (Operator::Dash, &after[2..]),
            _ => return None,
        };
        let mut value = value.trim_matches(html_space);
        let mut insensitive = false;
        if let Some(stripped) = value
            .strip_suffix(" i")
            .or_else(|| value.strip_suffix(" I"))
        {
            insensitive = true;
            value = stripped.trim_end_matches(html_space);
        }
        let value = if let Some(quoted) = value
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'))
            .or_else(|| {
                value
                    .strip_prefix('\'')
                    .and_then(|value| value.strip_suffix('\''))
            }) {
            quoted.to_owned()
        } else {
            let (plain, tail) = identifier(value)?;
            if !tail.is_empty() {
                return None;
            }
            plain
        };
        Some((
            Self {
                name: name_part.to_ascii_lowercase(),
                test: Some((operator, value, insensitive)),
            },
            rest,
        ))
    }

    fn matches(&self, attrs: &[(String, String)]) -> bool {
        let Some(actual) = attr(attrs, &self.name) else {
            return false;
        };
        let Some((operator, expected, insensitive)) = &self.test else {
            return true;
        };
        let (actual, expected) = if *insensitive {
            (actual.to_lowercase(), expected.to_lowercase())
        } else {
            (actual.to_owned(), expected.clone())
        };
        match operator {
            Operator::Equals => actual == expected,
            Operator::Prefix => !expected.is_empty() && actual.starts_with(&expected),
            Operator::Suffix => !expected.is_empty() && actual.ends_with(&expected),
            Operator::Contains => !expected.is_empty() && actual.contains(&expected),
            Operator::Word => actual.split(html_space).any(|word| word == expected),
            Operator::Dash => {
                actual == expected
                    || actual
                        .strip_prefix(&expected)
                        .is_some_and(|rest| rest.starts_with('-'))
            }
        }
    }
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
            } else if let Some(next) = after_space.strip_prefix('+') {
                (Combinator::Adjacent, next.trim_start_matches(html_space))
            } else if let Some(next) = after_space.strip_prefix('~') {
                (Combinator::Sibling, next.trim_start_matches(html_space))
            } else if after_space.len() != source.len() {
                (Combinator::Descendant, after_space)
            } else {
                return None;
            };
            let (compound, next) = Compound::parse(next)?;
            rest.push((combinator, compound));
            source = next;
        }
        let mut ancestors = AncestorFilter::default();
        let siblings = rest.iter().any(|(combinator, _)| {
            matches!(combinator, Combinator::Adjacent | Combinator::Sibling)
        });
        if !siblings && !rest.is_empty() {
            // Every compound left of the target must match some ancestor.
            for compound in
                std::iter::once(&first).chain(rest[..rest.len() - 1].iter().map(|(_, c)| c))
            {
                if let Some(tag) = &compound.tag {
                    ancestors.add(b't', tag);
                }
                for id in &compound.ids {
                    ancestors.add(b'#', id);
                }
                for class in &compound.classes {
                    ancestors.add(b'.', class);
                }
            }
        }
        Some(Self {
            first,
            rest,
            ancestors,
        })
    }

    /// Whether the ancestors may hold what this selector needs above the
    /// element. False means it cannot match.
    pub(in crate::layout) fn may_match(&self, ancestors: &AncestorFilter) -> bool {
        ancestors.contains(&self.ancestors)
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
            .fold((0, 0, 0), |total, compound| {
                let (ids, classes, tags) = compound.specificity();
                (total.0 + ids, total.1 + classes, total.2 + tags)
            })
    }

    pub(in crate::layout) fn matches(
        &self,
        current: Element<'_>,
        ancestors: &[Element<'_>],
    ) -> bool {
        if self
            .rest
            .iter()
            .any(|(combinator, _)| matches!(combinator, Combinator::Adjacent | Combinator::Sibling))
        {
            return self.backtrack(self.rest.len(), current, ancestors);
        }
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
                    // Selectors with siblings take the backtracking path.
                    Combinator::Adjacent | Combinator::Sibling => false,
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

impl Selector {
    /// Matches compound `index` against `element`, then the compounds left
    /// of it through each combinator. Used when siblings are involved.
    fn backtrack(&self, index: usize, element: Element<'_>, ancestors: &[Element<'_>]) -> bool {
        let compound = match index {
            0 => &self.first,
            _ => &self.rest[index - 1].1,
        };
        if !compound.matches(element) {
            return false;
        }
        let Some(combinator) = index.checked_sub(1).map(|left| self.rest[left].0) else {
            return true;
        };
        match combinator {
            Combinator::Child => ancestors
                .split_last()
                .is_some_and(|(parent, above)| self.backtrack(index - 1, *parent, above)),
            Combinator::Descendant => (0..ancestors.len())
                .rev()
                .any(|depth| self.backtrack(index - 1, ancestors[depth], &ancestors[..depth])),
            Combinator::Adjacent => element
                .previous()
                .next()
                .is_some_and(|previous| self.backtrack(index - 1, previous, ancestors)),
            Combinator::Sibling => element
                .previous()
                .take(256)
                .any(|previous| self.backtrack(index - 1, previous, ancestors)),
        }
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
        while let Some(prefix @ ('.' | '#' | ':' | '[')) = remaining.chars().next() {
            if prefix == '[' {
                if compound.attributes.len() == MAX_COMPONENTS {
                    return None;
                }
                let (attribute, rest) = Attribute::parse(&remaining[1..])?;
                compound.attributes.push(attribute);
                remaining = rest;
                continue;
            }
            if prefix == ':'
                && let Some(arguments) = remaining[1..]
                    .get(..4)
                    .filter(|head| head.eq_ignore_ascii_case("not("))
                    .map(|_| &remaining[5..])
            {
                let (negations, rest) = Self::negations(arguments)?;
                if compound.negations.len() + negations.len() > MAX_COMPONENTS {
                    return None;
                }
                compound.negations.extend(negations);
                remaining = rest;
                continue;
            }
            let (name, rest) = identifier(&remaining[1..])?;
            match prefix {
                '.' => compound.classes.push(name),
                '#' => compound.ids.push(name),
                ':' if name.eq_ignore_ascii_case("first-child") => compound.first_child_count += 1,
                _ => return None,
            }
            remaining = rest;
        }
        (source.len() != remaining.len()).then_some((compound, remaining))
    }

    /// The comma-separated compounds of a `:not(...)`, up to its `)`.
    /// Nested `:not` and combinators inside are not accepted.
    fn negations(mut source: &str) -> Option<(Vec<Self>, &str)> {
        let mut output = Vec::new();
        loop {
            let (compound, rest) = Self::parse(source.trim_start())?;
            if !compound.negations.is_empty() {
                return None;
            }
            output.push(compound);
            let rest = rest.trim_start();
            if let Some(rest) = rest.strip_prefix(',') {
                source = rest;
            } else {
                return Some((output, rest.strip_prefix(')')?));
            }
        }
    }

    /// `:not()` counts as its most specific argument.
    fn specificity(&self) -> (usize, usize, usize) {
        let own = (
            self.ids.len(),
            self.classes.len() + self.attributes.len() + self.first_child_count,
            usize::from(self.tag.is_some()),
        );
        let negated = self
            .negations
            .iter()
            .map(Self::specificity)
            .max()
            .unwrap_or_default();
        (own.0 + negated.0, own.1 + negated.1, own.2 + negated.2)
    }

    fn matches(&self, element: Element<'_>) -> bool {
        self.negations
            .iter()
            .all(|negation| !negation.matches(element))
            && (self.first_child_count == 0 || element.first_child)
            && self.tag.as_deref().is_none_or(|tag| tag == element.name)
            && self
                .ids
                .iter()
                .all(|id| attr(element.attrs, "id") == Some(id.as_str()))
            && self.classes.iter().all(|class| {
                attr(element.attrs, "class")
                    .is_some_and(|value| value.split(html_space).any(|part| part == class))
            })
            && self
                .attributes
                .iter()
                .all(|attribute| attribute.matches(element.attrs))
    }
}

fn identifier(value: &str) -> Option<(String, &str)> {
    let mut output = String::new();
    let mut chars = value.char_indices().peekable();
    while let Some(&(index, ch)) = chars.peek() {
        if ch == '\\' {
            chars.next();
            let &(_, escaped) = chars.peek()?;
            if escaped == '\n' {
                return None;
            }
            if escaped.is_ascii_hexdigit() {
                let mut code = 0u32;
                let mut count = 0;
                while count < 6
                    && let Some(&(_, digit)) = chars.peek()
                    && let Some(val) = digit.to_digit(16)
                {
                    code = code * 16 + val;
                    count += 1;
                    chars.next();
                }
                if let Some(&(_, ws)) = chars.peek()
                    && matches!(ws, ' ' | '\t' | '\n' | '\r' | '\x0c')
                {
                    chars.next();
                }
                output.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
            } else {
                chars.next();
                output.push(escaped);
            }
        } else if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_') || !ch.is_ascii() {
            chars.next();
            output.push(ch);
        } else {
            let rest = &value[index..];
            return (!output.is_empty()).then_some((output, rest));
        }
    }
    (!output.is_empty()).then_some((output, ""))
}
