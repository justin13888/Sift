//! Text and grounds that show what is beneath them (#474). [`assert_dark_and_legible`] mixes each
//! as the view paints it, so what is asked is that the result can be read.

use super::*;

/// The alpha of the text colour that an element ends up with.
fn alpha(out: &Rendered, handle: &str) -> f64 {
    let ink = override_for(out, handle, "color").and_then(parse);
    ink.unwrap_or_else(|| panic!("no ink written: {}", out.html))
        .a
}

#[test]
fn a_translucent_ground_is_what_it_makes_over_the_one_beneath_it() {
    for body in [
        // #474's first two.
        "<p style='background-color:rgba(0,0,0,.05);color:#000'>x</p>",
        "<div style='background-color:#fff'><p style='background-color:rgba(255,0,0,.1);color:#fff'>x</p></div>",
        // Text that sets no colour, and grounds on grounds.
        "<p style='background-color:rgba(0,0,0,.05)'>x</p>",
        "<div style='background-color:rgba(0,0,0,.1)'><div style='background-color:rgba(0,0,0,.1)'>\
         <p style='color:#222'>x</p></div></div>",
        "<style>body{background-color:rgba(0,0,0,.05)}</style>\
         <p style='background-color:rgba(0,0,0,.05);color:#333'>x</p>",
    ] {
        assert_dark_and_legible(body);
    }
    // This page is light, as its sender's was dark, and so is what its white tint makes.
    let on_black = "<div style='background-color:#000'>\
                    <p style='background-color:rgba(255,255,255,.1);color:#fff'>x</p></div>";
    let out = rendered(&html(on_black), true, false);
    assert!(matches!(out.transform, TransformOutcome::Ran { .. }));
    let (ink, ground) = shown(&out);
    assert!(contrast_ratio(ink, ground) >= contrast_threshold(false));
    // The ground itself is never repaired: it is what the transform made of the sender's.
    let written = override_for(&out, "sift-1", "background-color").and_then(parse);
    assert_eq!(written.map(|ground| ground.a), Some(0.1), "{}", out.html);
}

#[test]
fn translucent_text_is_kept_where_it_reads_well_and_is_opaque_where_it_had_to_be_repaired() {
    for (body, kept) in [
        ("<p style='color:rgba(0,0,0,.8)'>x</p>", Some(0.8)),
        // #474's third.
        ("<p style='color:rgba(0,0,0,.3)'>x</p>", None),
        (
            "<p style='background-color:rgba(255,255,255,.5);color:rgba(0,0,0,.3)'>x</p>",
            None,
        ),
        (
            "<p style='background-color:#fff;color:rgba(0,0,0,.2)'>x</p>",
            None,
        ),
    ] {
        let out = assert_dark_and_legible(body);
        assert_eq!(alpha(&out, "sift-0"), kept.unwrap_or(1.0), "{}", out.html);
    }
    // The page's own ink is held to the same.
    for (alpha, kept) in [("0.87", true), ("0.3", false)] {
        let body = format!("<style>body{{color:rgba(0,0,0,{alpha})}}</style>x");
        let out = assert_dark_and_legible(&body);
        let Canvas::Dark { foreground, .. } = &out.canvas else {
            unreachable!("asserted above");
        };
        assert_eq!(foreground.starts_with("rgba"), kept, "{foreground}");
    }
}

#[test]
fn text_its_sender_hid_stays_hidden() {
    for body in [
        "<p style='color:transparent'>x</p>",
        "<p style='color:rgba(0,0,0,0);background-color:#fff'>x</p>",
        "<p style='color:transparent;background-color:rgba(0,0,0,.5)'><b>x</b></p>",
        "<div style='color:transparent'><p style='background-color:#777'>x</p></div>",
    ] {
        let out = rendered(&html(body), true, false);
        assert!(
            matches!(out.transform, TransformOutcome::Ran { .. }),
            "{body}: {:?}",
            out.transform
        );
        let (ink, _) = shown::shown(&out).pop().expect("an element");
        assert_eq!(ink, None, "{body}: {}", out.html);
    }
}

#[test]
fn a_mix_that_nothing_reads_well_on_withholds_the_dark_page() {
    // Between them these make the grey that nothing is legible on.
    let body = "<div style='background-color:rgba(0,0,0,.48)'><p>x</p></div>";
    let out = rendered(&html(body), true, false);
    assert!(
        matches!(out.transform, TransformOutcome::Withheld { .. }),
        "{:?}: {}",
        out.transform,
        out.html
    );
}
