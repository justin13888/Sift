//! Reading a message: the body, its refusals and links, attachments, resources, closing.

use super::*;

/// Fetch a message's body and run it through the seven stages.
/// Render a message, and print everything the reader's chrome is drawn from.
///
/// **This calls the same [`App::open_document`] the macOS shell calls**, rather than repeating
/// the seven stages beside it. D-65's claim is that the harness drives the application through
/// the entry points a shell uses; a second render here would make that claim false in the one
/// place it is most worth being true.
pub(super) fn body(app: &mut App, args: &[&str]) -> Output {
    let [reference] = args else {
        return Err("body <id|#n>".to_owned());
    };
    let id = resolve(app, reference)?;
    let document = app.open_document(id, false, false)?;

    let mut out = vec![
        format!("stages: {}", document.stages.join(" -> ")),
        format!("token: {}", document.token),
        format!(
            "{} fetching position(s), {} withheld, {} link(s)",
            document.fetching_positions,
            document.blocked,
            document.links.len()
        ),
    ];
    out.extend(withheld_lines(&document));
    out.extend(link_lines(&document));
    out.push(document.html);
    Ok(out)
}

/// FR-29's chrome as text: the count, then each refusal and the rule behind it.
///
/// The count leads because that is what the reader leads with, and the list follows because a
/// count with nothing behind it tells a user something happened without telling them what.
pub(super) fn blocked(app: &mut App, args: &[&str]) -> Output {
    let [reference] = args else {
        return Err("blocked <id|#n>".to_owned());
    };
    let id = resolve(app, reference)?;
    let document = app.open_document(id, false, false)?;
    let mut out = vec![match document.blocked {
        0 => "nothing was withheld".to_owned(),
        1 => "1 remote resource not loaded".to_owned(),
        n => format!("{n} remote resources not loaded"),
    }];
    out.extend(withheld_lines(&document));
    out.push(if document.may_always_allow {
        "`always load from this sender` is offered".to_owned()
    } else {
        "`always load from this sender` is absent — nothing authenticated this message, so \
         there is no origin to key a durable allowance on"
            .to_owned()
    });
    Ok(out)
}

/// FR-30 and FR-42 — where each link goes, and where the unsubscribe destination does.
pub(super) fn links(app: &mut App, args: &[&str]) -> Output {
    let [reference] = args else {
        return Err("links <id|#n>".to_owned());
    };
    let id = resolve(app, reference)?;
    let document = app.open_document(id, false, false)?;
    let mut out = vec![format!("{} link(s)", document.links.len())];
    out.extend(link_lines(&document));
    let Some(offered) = &document.unsubscribe else {
        out.push("no unsubscribe destination is declared".to_owned());
        return Ok(out);
    };
    out.push(format!(
        "unsubscribe: {} — {}",
        offered.link.displayed,
        if offered.link.needs_a_mail_handler {
            "requires a mail handler; Sift will not send it"
        } else {
            "opens in the browser on confirmation; Sift never requests it"
        }
    ));
    // What the confirmation says beside the address (D-138).
    out.push(format!("  host {}", offered.host));
    if offered.unencrypted {
        out.push("  not encrypted".to_owned());
    }
    if offered.unattested {
        out.push(
            "  the sender is not attested; opening it can confirm this address is in use"
                .to_owned(),
        );
    }
    Ok(out)
}

fn withheld_lines(document: &sift_app::document::Document) -> Vec<String> {
    document
        .withheld
        .iter()
        .map(|w| {
            format!(
                "  withheld {}@{}  {}  — {}",
                w.element, w.attribute, w.displayed, w.rule
            )
        })
        .collect()
}

fn link_lines(document: &sift_app::document::Document) -> Vec<String> {
    document
        .links
        .iter()
        .map(|l| {
            let mut line = format!("  link {}", l.displayed);
            if l.displayed != l.target {
                line.push_str(&format!("  -> {}", l.target));
            }
            if let Some(wrapper) = &l.wrapper {
                line.push_str(&format!("  (wrapped by {wrapper})"));
            }
            if l.needs_a_mail_handler {
                line.push_str("  [needs a mail handler]");
            }
            line
        })
        .collect()
}

/// FR-10 — what a message carries, without fetching any of it.
pub(super) fn attachments(app: &mut App, args: &[&str]) -> Output {
    let [reference] = args else {
        return Err("attachments <id|#n>".to_owned());
    };
    let id = resolve(app, reference)?;
    let listed = app.attachments(id)?;
    if listed.is_empty() {
        return Ok(vec!["no attachments".to_owned()]);
    }
    let mut out = vec![format!("{} attachment(s), none fetched", listed.len())];
    for a in &listed {
        out.push(format!(
            "  {}  {}  {} B  as `{}`",
            a.part, a.media_type, a.declared_size, a.file_name
        ));
        if a.warning.required() {
            let mut why = Vec::new();
            if a.warning.declared {
                why.push("the declared type is executable");
            }
            if a.warning.extension {
                why.push("the name ends in an executable extension");
            }
            if a.warning.disagrees {
                why.push("the declared type and the name disagree");
            }
            out.push(format!("    warn before opening: {}", why.join("; ")));
        }
    }
    Ok(out)
}

/// NFR-53 — resolve the exact final path, show it, and only then write.
///
/// Two verbs rather than one, because the requirement is that the path be shown **before** the
/// write. A single call that saved and then reported would satisfy every test and none of the
/// requirement.
pub(super) fn save(app: &mut App, args: &[&str]) -> Output {
    let (reference, part, directory, commit) = match args {
        [reference, part, directory] => (reference, part, directory, false),
        [reference, part, directory, "write"] => (reference, part, directory, true),
        _ => return Err("save <id|#n> <part> <directory> [write]".to_owned()),
    };
    let id = resolve(app, reference)?;
    let plan = app.plan_attachment_save(id, part, std::path::Path::new(directory))?;

    let mut out = vec![format!("would write: {}", plan.final_path.display())];
    if plan.renamed {
        out.push("  the name was derived — a sender-supplied name never becomes a path".to_owned());
    }
    if !commit {
        out.push("nothing written — repeat with `write` to confirm".to_owned());
        return Ok(out);
    }
    let (written, warning) = app.write_attachment(&plan)?;
    out.push(format!(
        "wrote {written} B to {}",
        plan.final_path.display()
    ));
    if warning.required() {
        out.push("  opening this needs a warning first (FR-10)".to_owned());
    }
    Ok(out)
}

/// Resolve one address under the internal scheme, as the body view's scheme handler does.
///
/// This is the channel N-1 leaves open, and the only one. It exists as a command so that the
/// property can be asserted rather than observed: a fabricated address resolves to nothing, a
/// revoked one stops resolving, and with no filter engine loaded every remote fetch is
/// refused because D-10 makes an absent authority **deny** rather than fall through.
pub(super) fn resource(app: &mut App, args: &[&str]) -> Output {
    let [url] = args else {
        return Err("resource <url|#n>".to_owned());
    };
    // `#n` addresses position n of the live document. Tokens are minted per document and are
    // unguessable by design, so a scripted session cannot name one in advance — which is the
    // same problem `#n` solves for message identities, and the same answer.
    let owned;
    let url = if let Some(index) = url.strip_prefix('#') {
        let token = app
            .resources
            .live_tokens()
            .first()
            .map(|t| (*t).to_owned())
            .ok_or("no document is open — render one with `body` first")?;
        owned = format!(
            "{}://{token}/{index}",
            sift_foundation::identifiers::INTERNAL_SCHEME
        );
        owned.as_str()
    } else {
        *url
    };
    let answer = app.resolve_resource(url, None);
    Ok(vec![match answer {
        sift_broker::broker::Answer::Bytes { length } => format!("bytes: {length}"),
        sift_broker::broker::Answer::Blocked(reason) => format!("blocked: {reason:?}"),
        sift_broker::broker::Answer::Unavailable(why) => format!("unavailable: {why:?}"),
    }])
}

/// Revoke a document's token — D-90's navigation, without a view to navigate.
pub(super) fn close(app: &mut App, args: &[&str]) -> Output {
    let [token] = args else {
        return Err("close <token|#>".to_owned());
    };
    let owned;
    let token: &str = if *token == "#" {
        owned = app
            .resources
            .live_tokens()
            .first()
            .map(|t| (*t).to_owned())
            .ok_or("no document is open")?;
        owned.as_str()
    } else {
        token
    };
    Ok(vec![if app.close_document(token) {
        format!("revoked {token}")
    } else {
        format!("{token} was not open")
    }])
}
