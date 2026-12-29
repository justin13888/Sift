//! The cascade against a plain one: every selector tried on every element, what applies put in
//! order, and the last of each property kept. Generated trees, stylesheets and style attributes.

use super::*;

/// The next number of a sequence that looks random and is the same every run.
fn next(state: &mut u64) -> usize {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    usize::try_from(*state % 1_000_003).expect("small")
}

/// The style of every element, as the cascade is written down.
fn plainly(sheet: &Stylesheet, inline: &[Option<String>], nodes: &[Node]) -> Vec<Computed> {
    let mut all: Vec<Computed> = Vec::new();
    for (at, node) in nodes.iter().enumerate() {
        let own = inline[at].as_deref().unwrap_or_default();
        let own = parse_inline(own, &mut Budget::default());
        let mut candidates: Vec<_> = own.iter().map(|d| ((d.important, INLINE), d)).collect();
        for filed in sheet.index.all() {
            if matches_by_trying_everything(&filed.selector().parts, nodes, at) {
                let rank = (filed.specificity, filed.rule);
                let declared = sheet.rules[filed.rule].iter();
                candidates.extend(declared.map(|d| ((d.important, rank), d)));
            }
        }
        candidates.sort_by_key(|(rank, _)| *rank);

        let mut style = Computed::default();
        for (_, d) in candidates {
            style.values[d.property] = Some(Rc::clone(&d.value));
        }
        // What an attribute gives, and what the engine does, where nothing above did.
        let has = |name: &str| node.attribute(name).is_some();
        let unset = match &*node.tag {
            "td" if has("bgcolor") => [None, Some("#00ff00")],
            "font" if has("color") => [Some("#00ff00"), None],
            "a" if has("href") => [Some("#0000ee"), None],
            "mark" => [Some("#000000"), Some("#ffff00")],
            _ => [None, None],
        };
        for (place, colour) in unset.into_iter().enumerate() {
            let read = |colour| {
                let mut value = value::read(PROPERTIES[place], colour).expect("a colour").1;
                if &*node.tag == "a" {
                    value.meaning = Meaning::Link;
                }
                value
            };
            style.values[place] = style.values[place]
                .take()
                .or_else(|| colour.map(|colour| Rc::new(read(colour))));
        }
        let lasting = sheet.contested.all().iter().map(|filed| (filed, true));
        let states = sheet.states.all().iter().map(|filed| (filed, false));
        for (filed, lasts) in lasting.chain(states) {
            if matches_by_trying_everything(&filed.selector().parts, nodes, at) {
                style.lastingly |= lasts;
                for d in &sheet.rules[filed.rule] {
                    if let Some(contested) = style.contested.get_mut(d.property) {
                        *contested = true;
                    }
                }
            }
        }
        let above = |place: usize| node.parent.and_then(|p| all[p].values[place].clone());
        let word = |value: &Option<Rc<Value>>| value.as_ref().map(|v| v.text.to_lowercase());
        if let None | Some("inherit" | "unset" | "currentcolor") = word(&style.values[0]).as_deref()
        {
            style.values[0] = above(0);
        } else {
            style.own_ink = true;
        }
        match word(&style.values[1]).as_deref() {
            Some("inherit") => style.values[1] = above(1),
            Some("currentcolor") if style.values[0].is_some() => {
                style.values[1] = style.values[0].clone()
            }
            _ => {}
        }
        all.push(style);
    }
    all
}

#[test]
fn the_cascade_agrees_with_a_plain_one() {
    const VALUES: &[&str] = &[
        "red",
        "blue",
        "#123",
        "#456",
        "currentColor",
        "inherit",
        "unset",
        "initial",
        "var(--x)",
        "black\\9",
    ];
    let mut seed = 0x5eed_0443;
    let mut from = |items: &[&'static str]| items[next(&mut seed) % items.len()];
    // How many elements ended up with a colour, with one their style attribute gave them, and
    // with one that something unread may have given them.
    let (mut coloured, mut own, mut contested) = (0, 0, 0);
    for _ in 0..1_000 {
        let mut css = String::new();
        for _ in 0..12 {
            let mut list = Vec::new();
            for _ in 0..from(&["1", "1", "2", "3"]).parse().expect("a number") {
                let mut selector = String::new();
                for join in &["", " ", " > "][..from(&["1", "2", "3"]).parse().expect("a number")] {
                    let compound = [
                        from(&["", "p", "P", "td", "*"]),
                        from(&["", "", "#x", "#X", "#y"]),
                        from(&["", "", ".a", ".A", ".b", ".a.b", ".b.a", ".A.a"]),
                        from(&["", "", "", "[title]", "[title=t]"]),
                    ]
                    .concat();
                    let compound = if compound.is_empty() { "*" } else { &compound };
                    selector += &[join, compound].concat();
                }
                list.push(selector + from(&["", "", "", "", ":hover", ":link", ":visited"]));
            }
            let group = from(&[
                "",
                "",
                "",
                "",
                "@media not print",
                "@media print",
                "@media (hover)",
                "@supports (x:y)",
            ]);
            let (open, close) = if group.is_empty() {
                ("", "")
            } else {
                ("{", "}")
            };
            css += &format!(
                "{group}{open}{}{{{}:{}{};{}:{}{}}}{close}",
                list.join(","),
                from(&["color", "background-color", "margin"]),
                from(VALUES),
                from(&["", "", "!important"]),
                from(&["color", "border", "background"]),
                from(VALUES),
                from(&["", "", "!important"]),
            );
        }
        let mut nodes: Vec<Node> = Vec::new();
        let mut inline = Vec::new();
        for at in 0..15_usize {
            let classes = from(&["", "a", "A", "b", "a b", "a A", "b b a"]);
            nodes.push(Node {
                tag: from(&["p", "p", "td", "tr", "P", "div", "font", "a", "mark"]).into(),
                id: Some(from(&["", "x", "X", "y"]).to_owned()).filter(|id| !id.is_empty()),
                classes: classes.split_whitespace().map(str::to_owned).collect(),
                attrs: [
                    ("title", from(&["", "t", "u"])),
                    ("bgcolor", from(&["", "lime"])),
                    ("color", from(&["", "#0f0"])),
                    ("href", from(&["", "/"])),
                ]
                .into_iter()
                .filter(|(_, value)| !value.is_empty())
                .map(|(name, value)| (name.into(), value.into()))
                .collect(),
                parent: at.checked_sub(from(&["1", "1", "2", "9"]).parse().expect("a number")),
            });
            let property = from(&["", "", "color", "background", "border-color"]);
            inline.push((!property.is_empty()).then(|| {
                let value = from(VALUES);
                format!("{property}:{value}{}", from(&["", "", " ! important"]))
            }));
        }

        let mut budget = Budget::default();
        let sheet = Stylesheet::parse(&css, Viewport::default(), &mut budget).expect("small");
        let resolved = resolve(&sheet, &inline, &nodes, &mut budget).expect("small");
        let expected = plainly(&sheet, &inline, &nodes);
        assert_eq!(resolved, expected, "{inline:?} under {css}");
        coloured += resolved.iter().filter(|s| !s.is_empty()).count();
        contested += resolved
            .iter()
            .filter(|s| s.contested != [false; 2])
            .count();
        let without = resolve::<_, &str>(&sheet, &[], &nodes, &mut budget).expect("small");
        own += std::iter::zip(&resolved, &without)
            .filter(|(a, b)| a != b)
            .count();
    }
    assert!(
        coloured > 8_000 && own > 2_000 && contested > 1_000,
        "{coloured} {own} {contested}"
    );
}
