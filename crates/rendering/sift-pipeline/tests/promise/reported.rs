//! Every message that the reviews of D-157 found to break its promise, and those found since.

use super::{keeps_the_promise, rendered};
use sift_pipeline::Canvas;

/// Each of these would be lost on its sender's page, or Sift cannot say, so it has the view's white.
#[test]
fn every_message_that_was_reported_keeps_it() {
    // A colour that goes with a class, an element or a place among siblings.
    let on_black = [
        "<style>nobr{color:#fff}</style><nobr>x</nobr>",
        "<style>dfn{color:#fff}</style><dfn>x</dfn>",
        "<style>acronym{color:#fff}</style><acronym>x</acronym>",
        "<style>dir{color:#fff}</style><dir>x</dir>",
        "<style>o\\:p{color:#fff}</style><o:p>x</o:p>",
        "<style>nobr span{color:#fff}</style><nobr><span>x</span></nobr>",
        "<style>:root{--w:#fff}p[align]{color:var(--w)}</style><p align=left>x</p>",
        "<style>:root{--w:#fff}h1,.t{color:var(--w)}</style><h1>x</h1>",
        // What only a page in quirks mode shows.
        "<p style='color:ffffff'>x</p>",
        "<style>p{color:ffffff}</style><p>x</p>",
        "<style>.Note{color:#ffffff}</style><p class=note>x</p>",
        "<style>#Note{color:#ffffff}</style><p id=note>x</p>",
        // What depends on a colour that is lost.
        "<style>.w{color:#ffffff}</style><div class=w><span style='color:revert'>x</span></div>",
        "<style>.w{color:#ffffff}</style>\
         <div class=w><span style='color:light-dark(currentcolor,red)'>x</span></div>",
        // A ground that is lost, of an image and of the engine's own.
        "<p style='background:#000 linear-gradient(#fff,#fff)'>x</p>",
        "<dialog open>x</dialog>",
        // A box that the sender drew behind text elsewhere, and that is no longer there.
        "<div style='position:absolute;top:0;height:99px;width:99px;background-color:#fff'></div>\
         <p style='position:relative'>x</p>",
    ];
    for rest in on_black {
        let message = format!("<body bgcolor=#000000>{rest}");
        assert!(!keeps_the_promise(&message), "{message}");
    }

    // A box that no longer holds what floats in it.
    let boxes = [
        ".b:after{content:'';display:table;clear:both}",
        ".b{overflow:hidden}",
        ".b{overflow:auto}",
        ".b{display:inline-block}",
        ".b{height:99px}",
        ".c{clear:both}",
    ];
    for sheet in boxes {
        for float in [
            "<div style='float:left'>x</div>",
            "<table align=left><tr><td>x</td></tr></table>",
        ] {
            let message = format!(
                "<style>{sheet}</style><body style='background-color:#2b2b2b'><div class=b \
                 style='background-color:#ffffff;color:#333333'>{float}<div class=c></div></div>"
            );
            assert!(!keeps_the_promise(&message), "{message}");
        }
    }

    for message in [
        "<body bgcolor=#003366 text=#ffffff><div style='color:#000000'><table><tr><td>x",
        // Sift's own changes to the tree.
        "<html lang=en><body bgcolor=#000000><style>body>table{color:#fff}</style>\
         <table><tr><td>x</td></tr></table>",
        "<html><head><style>p:first-child{color:#fff}</style></head><body bgcolor=#000000><p>x",
        "<html><head><style>p:only-child{color:#fff}</style></head><body bgcolor=#000000><p>x",
        "<html><head><style>body>p:nth-child(1){color:#fff}</style></head>\
         <body bgcolor=#000000><p>x",
        // The page's text colour with no ground beside it.
        "<body style='color:#fff'><p>x</p>",
        "<html style='color:#fff'><p>x</p>",
        "<body text=white><p>x</p>",
        "<body background=stars.png><style>body{color:#fff}</style><p>y",
        "<style>body{background:url(stars.png);color:#fff}</style><p>y",
        "<style>body{background:linear-gradient(#000,#111);color:#fff}</style><p>y",
        // A dark page around a light box with dark text. It could be read there, and nothing in
        // the colours says that the text stays in the box.
        "<body bgcolor=#222222><table bgcolor=#ffffff><tr><td style='color:#333333'>x",
    ] {
        assert!(!keeps_the_promise(message), "{message}");
    }

    // A condition that Sift cannot evaluate, over a box that the text is not in.
    for page in ["#4a4a4a", "#333333", "#222222"] {
        for group in ["@media (min-width:20em)", "@supports (color:red)"] {
            let message = format!(
                "<body bgcolor={page}><style>{group}{{span{{color:#fff}}}}</style>\
                 <div style='background-color:#fff'><span style='float:left'>x</span></div>"
            );
            assert!(!keeps_the_promise(&message), "{message}");
        }
    }

    // The words an engine writes itself, a colour's name that was missing, a border that the white
    // of `body` hid, and a selection. And a `body` with no box to have a colour.
    for message in [
        "<style>body{display:contents}</style><body bgcolor=#000000 text=#ffffff><p>x</p>",
        "<body bgcolor=#000000><div style=\"display:list-item;list-style-type:decimal;\
         margin-left:100px\"><font color=#ffffff>x</font></div>",
        "<body bgcolor=#000000><style>div{display:inline  LIST-ITEM}</style>\
         <div style=\"list-style-type:'Pay now '\"><font color=#ffffff>x</font></div>",
        "<body bgcolor=#000000><div style='display:/*;*/list-item'><font color=#fff>x</font></div>",
        "<body bgcolor=#000000><div style='display:l\\69st-item'><font color=#fff>x</font></div>",
        "<body bgcolor=#000000><li style='color:#fff'>\
         <div style='display:inherit;color:#000'><font color=#ffffff>x</font></div>",
        "<body bgcolor=#000000 text=#ffffff><p style='color:text'>x</p>",
        "<body bgcolor=#000000 text=#ffffff><style>p{color:text}</style><p>x</p>",
        "<style>html{border-top:100px solid #000000}body{margin-top:-100px}</style>\
         <body bgcolor=#f4f4f4><p style='margin:20px'>dark words</p>",
        "<style>::selection{color:#000000}</style><body bgcolor=#000000 text=#ffffff>\
         <p>selected words</p>",
    ] {
        assert!(!keeps_the_promise(message), "{message}");
    }
}

/// A page's text colour that was chosen for an image, in a box that is as dark. That is only one of
/// the grounds there are, and on it the text is lost without the page's colour as with it.
#[test]
fn a_page_of_an_image_keeps_the_promise_in_every_box() {
    let table = "<table bgcolor=#000000><tr><td>x</td></tr></table>";
    let cell = "<style>td{background-color:#000}</style><table><tr><td>x</td></tr></table>";
    for (page, sheet) in [
        ("", "body{background:url(stars.png);color:#fff}"),
        ("", "body{background:linear-gradient(#000,#111);color:#fff}"),
        ("background=stars.png", "body{color:#fff}"),
    ] {
        for boxed in [table, cell] {
            for after in ["", "<p>y"] {
                keeps_the_promise(&format!(
                    "<body {page}><style>{sheet}</style>{boxed}{after}"
                ));
            }
        }
    }
}

/// A box can be put over text by a margin, so none gets a ground it did not always have. It would
/// cover the text, and no rule about colours can see that.
#[test]
fn no_box_gets_a_ground_that_could_cover_text() {
    for message in [
        "<p>x</p><p style='margin-top:-45px;height:60px;background:#000000;color:#ffffff'>y</p>",
        "<p style='float:left'>x</p>\
         <p style='float:left;margin-left:-90px;width:200px;height:60px;background:#ffffff'>&nbsp;",
        "<table><tr bgcolor=#000000><td style='color:#ffffff'>x</td></tr></table>",
        "<table><tbody bgcolor=#000000><tr><td>x</td></tr></tbody></table>",
        "<style>p{background:#000000}</style><p>x</p>",
    ] {
        for page in ["", "<body bgcolor=#f4f4f4>"] {
            let message = [page, message].concat();
            keeps_the_promise(&message);
            let out = rendered(&message, false).html;
            assert!(!out.contains("bgcolor=\"#000000\""), "{out}");
            // None but the view's own white, where that is the page.
            let grounds = out.matches("background-color").count();
            assert_eq!(grounds, usize::from(page.is_empty()), "{out}");
        }
    }
}

/// What else can be behind text, or change what is seen of it.
#[test]
fn a_page_is_not_kept_where_sift_cannot_say_what_it_does_to_text() {
    let page = "<body bgcolor=#222222 text=#eeeeee>";
    let is_kept = |rest: &str| keeps_the_promise(&format!("{page}{rest}"));
    assert!(is_kept("<p>x</p>"));
    for rest in [
        // Mixed with what is beneath it.
        "<p style='opacity:.5'>x</p>",
        "<p style='background-color:rgba(255,255,255,.9)'>x</p>",
        "<p style='border:9px solid rgba(255,255,255,.9)'>x</p>",
        // A colour with no name.
        "<p style='background-color:var(--x)'>x</p>",
        "<p style='color:lab(50% 1 1)'>x</p>",
        // A thick line is a ground too: a light one, and one in the colour of text.
        "<p style='border-top:60px solid #ffffff'></p><p style='margin-top:-60px'>x</p>",
        "<p style='border-top:60px solid'></p><p style='margin-top:-60px;color:#ffffff'>x</p>",
        "<table border=60><tr><td>x</td></tr></table>",
        // A part of an element, in a colour that Sift does not follow.
        "<style>p::first-line{color:#000}</style><p>x</p>",
        // A rule that asks for what only one of the two forms has.
        "<style>body[bgcolor] p{display:none}</style><p>x</p>",
        "<style>[text] p{display:none}</style><p>x</p>",
        // The sender's own dark mode, which goes with the system's page.
        "<style>@media (prefers-color-scheme:dark){p{color:#fff}}</style><p>x</p>",
        // A rule for the page that may or may not hold.
        "<style>@media (min-width:20em){body{color:#000}}</style><p>x</p>",
        "<style>@media (min-width:20em){html{background-color:#fff}}</style><p>x</p>",
        // And one for text, whichever text that is.
        "<style>@media (min-width:20em){p{color:#000}}</style><h1>x</h1>",
    ] {
        assert!(!is_kept(rest), "{rest}");
    }
    for rest in [
        "<p style='opacity:0'>x</p><p>y</p>",
        "<p style='border:9px solid #111111'>x</p>",
        "<style>td[style]{padding:0}a[href]{color:#aaaaff}</style><p>x</p>",
        "<style>p::-moz-selection{color:#000}</style><p style='display:inline-block'>x</p>",
        "<style>html{border:0}p,.b{border:1px solid #111111}</style><p>x</p>",
    ] {
        assert!(is_kept(rest), "{rest}");
    }
}

/// #470's: the page of `html`, which the view's white for `body` hid.
#[test]
fn a_ground_of_htmls_is_the_page() {
    let body = "<style>html{background-color:#000}p{color:#fff}</style><p>x</p>";
    assert!(keeps_the_promise(body));
    assert_eq!(rendered(body, false).canvas, Canvas::Light);
}
