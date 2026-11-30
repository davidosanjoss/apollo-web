use apollo_engine::{layout::layout, parse};

macro_rules! reftest {
    ($name:ident, $input:literal, $reference:literal) => {
        #[test]
        fn $name() {
            let paint = |source| {
                let nodes = parse(source).unwrap();
                layout(&nodes, 800, |word, size| {
                    word.chars().count() as i32 * i32::from(size) / 2
                })
                .commands
            };
            assert_eq!(
                paint(include_str!(concat!("wpt/selectors/", $input))),
                paint(include_str!(concat!("wpt/selectors/", $reference))),
            );
        }
    };
}

reftest!(
    child_requires_a_matching_parent,
    "child-selector-001.xht",
    "child-selector-001-ref.xht"
);
reftest!(
    child_requires_a_direct_parent,
    "child-selector-002.xht",
    "child-selector-002-ref.xht"
);
reftest!(
    child_matches_a_direct_parent,
    "child-selector-003.xht",
    "child-selector-003-ref.xht"
);
reftest!(
    first_child_ignores_whitespace_between_elements,
    "first-child-selector-001.xht",
    "first-child-selector-001-ref.html"
);
