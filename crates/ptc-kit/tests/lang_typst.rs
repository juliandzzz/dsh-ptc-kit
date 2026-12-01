use ptc_kit::format::render_outline;
use ptc_kit::lang::Language;
use ptc_kit::model::{NodeKind, OutlineOptions};
use ptc_kit::outline_source;

const TYPST_SAMPLE: &str = r##"#import "@preview/touying:0.6.1": *

/// Brand accent color.
#let accent = rgb("#1a56db")

#let palette = (
  primary: accent,
  muted: gray,
)

/** Render a titled card block. */
#let card(title, body) = {
  block(stroke: accent)[*#title* #body]
}

#let double = x => x * 2

= Introduction <sec-intro>
Some prose here.

== Background
More text.

```typ
= Not a heading inside raw block
#let not_a_func() = 1
```

=== Details
#let local_helper(n) = n + 1
Detailed paragraph.

= Conclusion
Final line.
"##;

#[test]
fn typst_extracts_nested_headings_let_bindings_and_leading_docs() {
    let file = outline_source("paper.typ", Language::Typst, TYPST_SAMPLE, &OutlineOptions::default())
        .expect("typst outline");
    assert_eq!(file.language, "typst");
    assert_eq!(file.error_count, 0);

    let by_name = |name: &str| {
        file.items
            .iter()
            .find(|i| i.name == name)
            .unwrap_or_else(|| panic!("missing '{name}' in {:?}", file.items.iter().map(|i| &i.name).collect::<Vec<_>>()))
    };

    // Raw fenced code block must never produce headings or #let bindings
    assert!(!file.items.iter().any(|i| i.name.contains("Not a heading")));
    assert!(!file.items.iter().any(|i| i.name == "not_a_func"));

    let accent = by_name("accent");
    assert_eq!(accent.kind, NodeKind::Const);
    assert_eq!((accent.start, accent.end), (3, 4)); // includes /// doc comment
    assert_eq!(accent.signature, "#let accent = rgb(\"#1a56db\")");

    let palette = by_name("palette");
    assert_eq!(palette.kind, NodeKind::Const);
    assert_eq!((palette.start, palette.end), (6, 9));
    assert_eq!(palette.signature, "#let palette");

    let card = by_name("card");
    assert_eq!(card.kind, NodeKind::Fn);
    assert_eq!((card.start, card.end), (11, 14)); // includes /** */ doc comment
    assert_eq!(card.signature, "#let card(title, body)");

    let double = by_name("double");
    assert_eq!(double.kind, NodeKind::Fn);
    assert_eq!((double.start, double.end), (16, 16));
    assert_eq!(double.signature, "#let double");

    let intro = by_name("Introduction");
    assert_eq!(intro.kind, NodeKind::Heading);
    assert_eq!((intro.start, intro.end), (18, 31)); // stops before = Conclusion
    assert_eq!(intro.signature, "= Introduction <sec-intro>");

    let bg = by_name("Background");
    assert_eq!(bg.qualified_name, "Introduction > Background");
    assert_eq!((bg.start, bg.end), (21, 31));

    let details = by_name("Details");
    assert_eq!(details.qualified_name, "Introduction > Background > Details");
    assert_eq!((details.start, details.end), (29, 31));

    let local_helper = by_name("local_helper");
    assert_eq!(local_helper.kind, NodeKind::Fn);
    assert_eq!(local_helper.qualified_name, "Introduction > Background > Details > local_helper");
    assert_eq!((local_helper.start, local_helper.end), (30, 30));

    let concl = by_name("Conclusion");
    assert_eq!((concl.start, concl.end), (33, 34));

    let rendered = render_outline(&file);
    assert!(rendered.contains("= Introduction <sec-intro>"));
    assert!(rendered.contains("#let card(title, body)"));
}

#[test]
fn typst_depth_filter_collapses_nested_headings() {
    let top = outline_source(
        "paper.typ",
        Language::Typst,
        TYPST_SAMPLE,
        &OutlineOptions { max_depth: Some(0), ..Default::default() },
    )
    .expect("depth 0");
    let names: Vec<&str> = top.items.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(names, vec!["accent", "palette", "card", "double", "Introduction", "Conclusion"]);
}
