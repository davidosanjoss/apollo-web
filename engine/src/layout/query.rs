//! Shared CSS matching for script queries.
use super::css::selector::{Before, Element, Selector};

pub struct Query(Vec<Selector>);

/// One element of a chain from the root to the element being tested, for
/// documents that are not stored as `Node` trees, such as the script DOM.
#[derive(Clone, Copy)]
pub struct Link<'a> {
    pub name: &'a str,
    pub attrs: &'a [(String, String)],
    pub first_child: bool,
}

impl Query {
    pub fn parse(source: &str) -> Option<Self> {
        if source.len() > 512 {
            return None;
        }
        let selectors = split_list(source)
            .into_iter()
            .map(Selector::parse)
            .collect::<Option<Vec<_>>>()?;
        Some(Self(selectors))
    }

    /// Tests the last element of `chain`; the others are its ancestors.
    /// Each element comes with the element siblings before it, for `+` and
    /// `~`.
    pub fn matches_chain(&self, chain: &[(Link<'_>, &[Link<'_>])]) -> bool {
        fn convert<'a>((link, before): &(Link<'a>, &'a [Link<'a>])) -> Element<'a> {
            Element {
                name: link.name,
                attrs: link.attrs,
                first_child: link.first_child,
                before: Before::Links(before),
            }
        }
        let Some((current, ancestors)) = chain.split_last() else {
            return false;
        };
        let ancestors: Vec<Element<'_>> = ancestors.iter().map(convert).collect();
        self.0
            .iter()
            .any(|selector| selector.matches(convert(current), &ancestors))
    }
}

/// Splits a selector list on commas outside brackets and quotes.
fn split_list(source: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut depth, mut quote, mut start) = (0usize, None, 0);
    for (index, ch) in source.char_indices() {
        match (quote, ch) {
            (Some(open), _) if ch == open => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(ch),
            (None, '[' | '(') => depth += 1,
            (None, ']' | ')') => depth = depth.saturating_sub(1),
            (None, ',') if depth == 0 => {
                parts.push(&source[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    parts.push(&source[start..]);
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attribute_selectors_match_names_values_and_operators() {
        let attrs = vec![
            (
                "data-src".to_owned(),
                "https://img.example/a.jpg".to_owned(),
            ),
            ("lang".to_owned(), "pt-BR".to_owned()),
            ("class".to_owned(), "lazy foto".to_owned()),
        ];
        let chain = [(
            Link {
                name: "img",
                attrs: &attrs,
                first_child: true,
            },
            &[][..],
        )];
        for selector in [
            "[data-src]",
            "img[data-src^='https://']",
            "[data-src$=\".jpg\"]",
            "[data-src*=example]",
            "[class~=foto]",
            "[lang|=pt]",
            "[lang=PT-br i]",
            "p, img[data-src]",
            "[data-src=\"a,b\"], .lazy",
        ] {
            assert!(
                Query::parse(selector).unwrap().matches_chain(&chain),
                "{selector}"
            );
        }
        for selector in [
            "[alt]",
            "[lang=pt]",
            "[data-src^='http:']",
            "img[class~=laz]",
        ] {
            assert!(
                !Query::parse(selector).unwrap().matches_chain(&chain),
                "{selector}"
            );
        }
        assert!(Query::parse("[data-src").is_none());
    }
}
