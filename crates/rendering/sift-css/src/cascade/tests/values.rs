//! A value that is certainly invalid is dropped, and one Sift cannot judge is called unknown.

use super::*;

/// What one element computes to from `declarations`, in a rule and in its style attribute.
fn both(declarations: &str) -> [Computed; 2] {
    let nodes = [node("p", None)];
    let rule = resolve_css(&format!("p{{{declarations}}}"), &nodes, &[]).remove(0);
    let own = resolve_css("", &nodes, &[Some(declarations.to_owned())]).remove(0);
    [rule, own]
}

#[test]
fn an_invalid_value_leaves_the_one_before_it() {
    for invalid in [
        "black\\9",
        "black\\0/",
        "bogus",
        "#12345",
        "#12345g",
        "#222\\9",
        "222222",
        "0",
        "10px",
        "red blue",
        "red inherit",
        "red !ie",
        "\"red\"",
        "url(red)",
        "url(\"red\")",
        "red,blue",
        "[red]",
        "r/**/ed",
        "red{}",
        // Checked against WebKit, as are the ones it accepts below.
        "rgb()",
        "rgb(1,2)",
        "rgb(1 2)",
        "RGB(1,2)",
        "rgb(34,34,34,)",
        "rgb(34,,34,34)",
        "rgb(34,34 34)",
        "rgb(34 34 34 34)",
        "rgb(34 34 34, .5)",
        "rgb(34,34,34 / .5)",
        "rgb(34 34 34 /)",
        "rgb(34,34,34,.5,1)",
        "rgb(10%,20,30)",
        "rgb(10px,20,30)",
        "rgb(34,34,34,10px)",
        "rgba(#000,.5)",
        "rgba(#abcdef, 50%)",
        "rgb(1/**/,2)",
        "hsl(120deg)",
        "hsl(120,50,50)",
        "hsl(50%,50%,50%)",
        "hsl(120px,50%,50%)",
        "hsla(120,50%,50%,.5,.5)",
    ] {
        for (property, longhand) in [
            ("color", "color"),
            ("background-color", "background-color"),
            ("background", "background-color"),
            ("outline-color", "outline-color"),
            ("border", "border-color"),
        ] {
            // A border can hold a number, and then sets no colour. A background can hold an image as
            // well, and is then transparent.
            let holds = ["0", "10px", "url(red)", "url(\"red\")"].contains(&invalid);
            if holds && property == "background" {
                for style in both(&format!("background:#222222;background:{invalid}")) {
                    assert_eq!(style.get(longhand), Some("transparent"), "{invalid}");
                }
                continue;
            }
            for important in ["", "!important"] {
                let css = format!("{property}:#222222;{property}:{invalid}{important}");
                for style in both(&css) {
                    assert_eq!(style.get(longhand), Some("#222222"), "{css}");
                    assert_eq!(style.len(), 1, "{css}");
                }
            }
        }
    }
    // Between rules and between sources too, whichever would otherwise have won.
    let nodes = [node("p", None)];
    for (css, style) in [
        ("p{color:#222222}p{color:black\\9}", ""),
        ("p{color:#222222}", "color:black\\9"),
        ("p{color:bogus!important}", "color:#222222"),
    ] {
        let c = resolve_css(css, &nodes, &[Some(style.to_owned())]);
        assert_eq!(c[0].get("color"), Some("#222222"), "{css} {style}");
    }
    // One more thing beside a colour costs a shorthand the whole of it.
    for css in [
        "background:#222222;background:#fff none\\9",
        "background:#222222;background:#fff url(x) bogus",
        "background:#222222;background:#fff red",
        "background:#222222;background:#fff 1px\\9",
    ] {
        for style in both(css) {
            assert_eq!(style.get("background-color"), Some("#222222"), "{css}");
        }
    }
}

#[test]
fn a_value_an_engine_may_accept_is_unknown_and_not_the_one_before_it() {
    for value in [
        "var(--x)",
        "var(--x, red)",
        "rgb(var(--x))",
        "bogus(var(--x))",
        "bogus var(--x)",
        "--mine(red)",
        "oklch(50% 0.1 20)",
        "color-mix(in srgb, red, blue)",
        "light-dark(red, blue)",
        "rgb(from red r g b)",
        "rgb(calc(1) 2 3)",
        "rgb(calc(34),34)",
        "rgb(1, env(x))",
        "rgb(from red r g)",
        "rgb(none,2,3)",
        "rgb(red,.5)",
        // WebKit has room for this number, and the tokenizer here does not.
        "hsl(1e39,50%,50%)",
        "hwb(120,0%,0%)",
        "not-invented-yet(1)",
        "-apple-system-label",
        "ButtonFace",
        "revert",
        "revert-layer",
    ] {
        for (property, longhand) in [
            ("color", "color"),
            ("background-color", "background-color"),
            ("background", "background-color"),
            ("border", "border-color"),
        ] {
            let css = format!("{property}:#222222;{property}:{value}");
            for style in both(&css) {
                assert!(style.is_unknown(longhand), "{css}: {style:?}");
                assert_eq!(style.colour(longhand), None, "{css}");
            }
        }
        // It inherits, as the colour it stands for does.
        let nodes = [node("div", None), node("p", Some(0))];
        let c = resolve_css(&format!("div{{color:{value}}}"), &nodes, &[]);
        assert!(c[1].is_unknown("color"), "{value}");
    }
    assert!(!Computed::default().is_unknown("color"));
}

#[test]
fn a_keyword_is_the_colour_it_stands_for() {
    let nodes = [node("div", None), node("p", Some(0))];
    let red = crate::colour::named("red");
    let blue = crate::colour::named("blue");
    let of = |style: &str| {
        let css = "div{color:red;background:blue}p{color:green;background:green}";
        let c = resolve_css(css, &nodes, &[None, Some(style.to_owned())]);
        (c[1].colour("color"), c[1].colour("background-color"))
    };
    assert_eq!(of("color:inherit;background:INHERIT"), (red, blue));
    assert_eq!(of("color:currentColor;background:currentColor"), (red, red));
    let (ink, ground) = of("color:unset;background:unset");
    assert_eq!((ink, ground.map(|c| c.a)), (red, Some(0.0)));
    let black = crate::colour::named("black");
    assert_eq!(of("color:initial").0, black);
    assert_eq!(
        of("color:windowtext;background:Window"),
        (black, crate::colour::named("white"))
    );
    assert_eq!(of("color:tomato").0, crate::colour::parse("#ff6347"));
    // Text in no colour is the page's, so a ground of it is not known.
    let c = resolve_css("p{background:currentColor}", &nodes, &[]);
    assert!(c[1].is_unknown("background-color"));
}

#[test]
fn a_shorthand_with_no_colour_leaves_a_border_be_and_a_background_transparent() {
    for css in [
        "border:1px solid",
        "border:calc(1px + 1px) none",
        "border:0",
    ] {
        for style in both(css) {
            assert!(style.is_empty(), "{css}: {style:?}");
        }
    }
    for css in [
        "background:none",
        "background:url(x) no-repeat center / cover, url(https://a.test/x--y.png)",
        "background:linear-gradient(red, #fff)",
        "background:-webkit-gradient(linear, 0 0, 0 100%, from(red), to(blue))",
    ] {
        for style in both(&format!("background-color:#222;{css}")) {
            assert_eq!(style.get("background-color"), Some("transparent"), "{css}");
            assert_eq!(style.len(), 1, "{css}");
        }
    }
    // Its colour is then no larger than the letters.
    for style in both("background:#fff text") {
        assert!(style.is_unknown("background-color"));
    }
    for style in both("background:#fff url(https://a.test/x--y.png) repeat-x 0 50%") {
        assert_eq!(style.get("background-color"), Some("#fff"));
    }
}
