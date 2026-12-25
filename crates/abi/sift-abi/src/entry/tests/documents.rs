use super::*;

pub(super) fn text(s: SiftStr<'_>) -> String {
    // SAFETY: every call site reads a value whose document or listing is still open,
    // which is the liveness half the accessor cannot check for itself.
    unsafe { s.as_str() }.unwrap_or_default().to_owned()
}

#[test]
fn a_documents_counts_distinguish_all_withheld_from_some_withheld() {
    let app = start(run_inline, ignored_root());
    let message = hostile_message(app);
    let document = open(app, message);

    assert!(
        document.fetching_positions > 0,
        "there is something to refuse"
    );
    assert_eq!(
        document.fetching_positions, document.blocked,
        "with no window open no filter engine is held, and an absent authority denies every one"
    );
    let _ = unsafe { sift_shutdown(app) };
}

#[test]
fn the_withheld_disclosure_names_the_shed_rather_than_a_rule_that_never_ran() {
    let app = start(run_inline, ignored_root());
    let message = hostile_message(app);
    let document = open(app, message);
    let token = text(document.token);

    let mut rows = SiftRows::empty();
    assert_eq!(
        unsafe { sift_document_withheld(app, token.as_ptr(), token.len(), &raw mut rows) },
        SiftStatus::Ok
    );
    assert_eq!(rows.len(), document.blocked as usize);

    // SAFETY: the document is open.
    let row = &unsafe { rows.as_slice() }[0];
    assert_eq!(text(row.element), "img");
    assert_eq!(text(row.attribute), "src");
    assert!(text(row.displayed).contains("beacon.tracker.test"));
    assert!(
        text(row.rule).contains("no filter list is loaded"),
        "a user who believes a rule matched believes in a protection that is absent"
    );
    let _ = unsafe { sift_shutdown(app) };
}

/// The control is **absent** rather than disabled. An allowance keyed on nothing applies
/// to every sender, which is the opposite of what the button says it does.
#[test]
fn the_durable_allowance_is_not_offered_when_there_is_nothing_to_key_it_on() {
    let app = start(run_inline, ignored_root());
    let message = hostile_message(app);
    assert_eq!(open(app, message).may_always_allow, 0);
    let _ = unsafe { sift_shutdown(app) };
}

/// FR-8's *load once*, on the boundary.
///
/// The bar's two buttons were assigned to nothing in the macOS shell — `onLoadOnce` and
/// `onAlwaysAllow` were declared and never set — and there was no entry point to assign
/// them to: the broker could allow an origin and nothing across the boundary could ask it
/// to.
///
/// **What this asserts is the crossing, not the semantics.** A document's `blocked` count
/// once came from the filter engine's verdicts and never consulted the allowance state, so
/// a test written against it passed whether `once` meant once, forever, or nothing — which
/// is exactly what an earlier version of this test did. That `once` is scoped to one
/// document, that a durable allowance carries to the next one, and that a spoof inherits
/// neither, are asserted in `sift-broker`, at the layer that decides them.
#[test]
fn the_consent_call_crosses_for_a_live_document() {
    let app = start(run_inline, ignored_root());
    let message = hostile_message(app);
    let document = open(app, message);
    let token = text(document.token);

    assert_eq!(
        unsafe { sift_allow_remote_content(app, token.as_ptr(), token.len(), 0) },
        SiftStatus::Ok,
        "the open document could not be allowed to load"
    );
    // Idempotent: the button can be pressed twice, and the second press must not fail.
    assert_eq!(
        unsafe { sift_allow_remote_content(app, token.as_ptr(), token.len(), 0) },
        SiftStatus::Ok
    );

    let _ = unsafe { sift_shutdown(app) };
}

/// A durable allowance keyed on nothing would apply to every sender, so it must refuse
/// rather than key on a placeholder. The interface is told this before the button is
/// drawn — `may_always_allow` — and this is the boundary refusing anyway, because a shell
/// that offered it regardless must not be able to make it happen.
#[test]
fn a_durable_allowance_is_refused_where_nothing_authenticated_the_sender() {
    let app = start(run_inline, ignored_root());
    let message = hostile_message(app);
    let document = open(app, message);
    assert_eq!(document.may_always_allow, 0, "the fixture changed");
    let token = text(document.token);

    assert_eq!(
        unsafe { sift_allow_remote_content(app, token.as_ptr(), token.len(), 1) },
        SiftStatus::Failed,
        "an allowance was keyed on a sender nothing authenticated"
    );

    let _ = unsafe { sift_shutdown(app) };
}

/// A token the layer never minted, or one already revoked, is a failure rather than a
/// silent success — the shell would otherwise report that content was allowed and show a
/// document that still blocks it.
/// A fabricated address is answered — unavailable, with no stream — rather than failing
/// the call or handing out something to read.
#[test]
fn a_fabricated_address_opens_no_stream() {
    let app = start(run_inline, ignored_root());
    let url = "sift-resource://deadbeef/0";
    let mut answer = SiftResourceAnswer::BYTES;
    let mut stream = core::ptr::dangling_mut::<SiftResourceStream>();
    assert_eq!(
        unsafe {
            sift_resource_open(
                app,
                url.as_ptr(),
                url.len(),
                &raw mut answer,
                &raw mut stream,
            )
        },
        SiftStatus::Ok
    );
    assert_eq!(answer, SiftResourceAnswer::UNAVAILABLE);
    assert!(stream.is_null(), "a refused load was handed a stream");
    let _ = unsafe { sift_shutdown(app) };
}

#[test]
fn a_stream_call_without_a_stream_fails_rather_than_dereferencing() {
    let mut mime = SiftStr::new("");
    let mut len = 0usize;
    let mut buf = [0u8; 4];
    unsafe {
        assert_eq!(
            sift_resource_begin(core::ptr::null_mut(), &raw mut mime),
            SiftStatus::Failed
        );
        assert_eq!(
            sift_resource_read(
                core::ptr::null_mut(),
                buf.as_mut_ptr(),
                buf.len(),
                &raw mut len
            ),
            SiftStatus::Failed
        );
        assert_eq!(sift_resource_close(core::ptr::null_mut()), SiftStatus::Ok);
        let url = "x";
        let mut answer = SiftResourceAnswer::BYTES;
        assert_eq!(
            sift_resource_open(
                core::ptr::null_mut(),
                url.as_ptr(),
                url.len(),
                &raw mut answer,
                core::ptr::null_mut()
            ),
            SiftStatus::Failed
        );
    }
}

/// D-91: navigation cancels a load and answers it. A grant whose document was revoked
/// before the fetch began fails at `begin` — before anything reaches the network — and
/// every later read fails too, rather than reading from a load that was never made.
#[test]
fn a_stream_whose_document_went_fails_before_it_fetches() {
    use sift_block::origin::{Authentication, Infrastructure, Origin};
    let mut broker = sift_broker::broker::Broker::new();
    let token = broker.open_document(
        Origin::derive(&Authentication {
            signing_domain: Some("sender.test".to_owned()),
            ..Authentication::default()
        }),
        vec![sift_broker::broker::Position {
            url: "https://cdn.sender.test/x.png".to_owned(),
            declared_length: None,
            declared_width: Some(600),
            declared_height: Some(400),
            declared_pixels: None,
            style: None,
            alt: Some("an image".to_owned()),
            in_zero_height_container: false,
            request_type: "image".to_owned(),
        }],
    );
    assert!(broker.allow_once(token.as_str()));
    let grant = broker
        .grant(
            &sift_broker::broker::Request {
                url: sift_broker::token::Address {
                    token: token.clone(),
                    position: 0,
                }
                .to_url(),
                transferred_length: None,
            },
            &sift_block::engine::Authority::Loaded(Box::new(
                sift_block::engine::Blocker::from_rules(&[]),
            )),
            &Infrastructure::default(),
        )
        .expect("allowed");
    assert!(broker.revoke(&token));

    let stream = Box::into_raw(Box::new(sift_layer::testing::resource_load(
        grant,
        sift_app::App::new().image_route(),
    )))
    .cast::<SiftResourceStream>();
    let mut mime = SiftStr::new("");
    let mut len = 0usize;
    let mut buf = [0u8; 4];
    unsafe {
        assert_eq!(
            sift_resource_begin(stream, &raw mut mime),
            SiftStatus::Failed
        );
        assert_eq!(
            sift_resource_read(stream, buf.as_mut_ptr(), buf.len(), &raw mut len),
            SiftStatus::Failed
        );
        assert_eq!(sift_resource_close(stream), SiftStatus::Ok);
    }
}

#[test]
fn the_concurrency_a_shell_is_told_is_the_registered_bound() {
    assert_eq!(
        u64::from(sift_resource_concurrency()),
        sift_foundation::limits::L29_DOC_CONCURRENCY
    );
}

#[test]
fn allowing_an_unknown_token_fails() {
    let app = start(run_inline, ignored_root());
    let bogus = "not-a-token";
    assert_eq!(
        unsafe { sift_allow_remote_content(app, bogus.as_ptr(), bogus.len(), 0) },
        SiftStatus::Failed
    );
    let _ = unsafe { sift_shutdown(app) };
}

/// D-93, on the boundary. The governor was a complete tier machine with hysteresis that
/// **no crate depended on**, so the operating system's pressure signal had nowhere to
/// arrive and L3 destroyed nothing, ever.
#[test]
fn critical_pressure_reaches_l3_and_destroys_every_window() {
    use std::sync::atomic::Ordering;
    ephemeral();
    DESTROYED_BY_CRITICAL.store(0, Ordering::SeqCst);

    let mut app: *mut SiftApp = core::ptr::null_mut();
    let mut callbacks = callbacks();
    callbacks.destroy_every_window = count_destroy_critical;
    let init = SiftInit {
        container_root: SiftStr::new(ignored_root()),
        schedule: run_inline,
        schedule_context: core::ptr::null_mut(),
        arm_timer: never_fires,
        oauth_clients: SiftStr::new(""),
        registered_schemes: SiftStr::new(""),
        core_dumps_disabled: 1,
    };
    assert_eq!(
        unsafe { sift_initialize(callbacks, init, &raw mut app) },
        SiftStatus::Ok
    );

    let mut tier = 0u32;
    assert_eq!(
        unsafe { sift_memory_pressure(app, 0, &raw mut tier) },
        SiftStatus::Ok
    );
    assert_eq!(tier, 0, "normal pressure moved off L0");
    assert_eq!(
        DESTROYED_BY_CRITICAL.load(Ordering::SeqCst),
        0,
        "windows were destroyed with no pressure at all"
    );

    assert_eq!(
        unsafe { sift_memory_pressure(app, 2, &raw mut tier) },
        SiftStatus::Ok
    );
    assert_eq!(tier, 3, "critical pressure did not reach L3");
    assert_eq!(
        DESTROYED_BY_CRITICAL.load(Ordering::SeqCst),
        1,
        "L3 did not destroy every window, which is the whole of what L3 is"
    );

    let _ = unsafe { sift_shutdown(app) };
}

/// A level the enumeration does not name is *more* pressure, not less. A platform that
/// grows one must not be able to make Sift do nothing by naming it.
#[test]
fn an_unrecognised_pressure_level_is_treated_as_critical() {
    use std::sync::atomic::Ordering;
    ephemeral();
    DESTROYED_BY_UNKNOWN.store(0, Ordering::SeqCst);

    let mut app: *mut SiftApp = core::ptr::null_mut();
    let mut callbacks = callbacks();
    callbacks.destroy_every_window = count_destroy_unknown;
    let init = SiftInit {
        container_root: SiftStr::new(ignored_root()),
        schedule: run_inline,
        schedule_context: core::ptr::null_mut(),
        arm_timer: never_fires,
        oauth_clients: SiftStr::new(""),
        registered_schemes: SiftStr::new(""),
        core_dumps_disabled: 1,
    };
    assert_eq!(
        unsafe { sift_initialize(callbacks, init, &raw mut app) },
        SiftStatus::Ok
    );

    let mut tier = 0u32;
    let _ = unsafe { sift_memory_pressure(app, 99, &raw mut tier) };
    assert_eq!(tier, 3);
    assert_eq!(DESTROYED_BY_UNKNOWN.load(Ordering::SeqCst), 1);

    let _ = unsafe { sift_shutdown(app) };
}

#[test]
fn a_link_crosses_with_its_wrapper_and_its_real_destination() {
    let app = start(run_inline, ignored_root());
    let message = hostile_message(app);
    let document = open(app, message);
    let token = text(document.token);

    let mut rows = SiftRows::empty();
    assert_eq!(
        unsafe { sift_document_links(app, token.as_ptr(), token.len(), &raw mut rows) },
        SiftStatus::Ok
    );
    assert_eq!(rows.len(), document.links as usize);
    // SAFETY: the document is open.
    let links = unsafe { rows.as_slice() };

    let wrapped = links
        .iter()
        .find(|l| !l.wrapper.is_null())
        .expect("the wrapped link");
    assert_eq!(text(wrapped.target), "https://example.test/offer");
    assert!(text(wrapped.wrapper).contains("click.tracker.test"));

    // The falsifier: a wrapper carrying nothing recoverable stays unresolved. A Sift that
    // resolved wrappers by *fetching* them would resolve this one too.
    let opaque = links
        .iter()
        .find(|l| text(l.target).contains("/x/9f2c41"))
        .expect("the opaque wrapper");
    assert!(
        opaque.wrapper.is_null(),
        "it claims to have unwrapped nothing"
    );

    // A punycode label is marked rather than rendered: a user cannot compare two strings
    // they are only shown one of.
    let homograph = links
        .iter()
        .find(|l| text(l.target).contains("xn--"))
        .expect("the homograph host");
    assert!(text(homograph.displayed).contains("[80ak6aa92e]"));
    let _ = unsafe { sift_shutdown(app) };
}

/// D-39's state crosses as an identifier and its scheme, never as words (D-56), and an
/// opaque signature is never reported as encryption.
#[test]
fn a_sealed_message_crosses_as_its_state_and_scheme() {
    use sift_app::document::{Scheme, Sealed, Wrapper};
    let words = |scheme, wrapper| sealed_words(Some(Sealed { scheme, wrapper }));
    assert_eq!(sealed_words(None), (SIFT_SEALED_NONE, SIFT_SCHEME_UNKNOWN));
    assert_eq!(
        words(Scheme::Smime, Wrapper::Encrypted),
        (SIFT_SEALED_ENCRYPTED, SIFT_SCHEME_SMIME)
    );
    assert_eq!(
        words(Scheme::Smime, Wrapper::OpaqueSigned),
        (SIFT_SEALED_SIGNED, SIFT_SCHEME_SMIME)
    );
    assert_eq!(
        words(Scheme::OpenPgp, Wrapper::Encrypted),
        (SIFT_SEALED_ENCRYPTED, SIFT_SCHEME_OPENPGP)
    );
}

/// FR-42. Shown, reported as needing a mail handler, and never sent — nothing on this
/// boundary can be made to issue the request.
#[test]
fn the_unsubscribe_destination_crosses_and_says_it_needs_a_mail_handler() {
    let app = start(run_inline, ignored_root());
    let message = hostile_message(app);
    let document = open(app, message);
    assert_eq!(document.has_unsubscribe, 1);
    // A readable message says so, rather than leaving the field as the caller set it.
    assert_eq!(
        (document.sealed, document.scheme),
        (SIFT_SEALED_NONE, SIFT_SCHEME_UNKNOWN)
    );
    let token = text(document.token);

    let mut link = SiftLink {
        displayed: SiftStr::null(),
        target: SiftStr::null(),
        wrapper: SiftStr::null(),
        needs_a_mail_handler: 0,
    };
    assert_eq!(
        unsafe { sift_document_unsubscribe(app, token.as_ptr(), token.len(), &raw mut link) },
        SiftStatus::Ok
    );
    assert!(text(link.target).starts_with("mailto:"));
    assert_eq!(link.needs_a_mail_handler, 1);
    let _ = unsafe { sift_shutdown(app) };
}

/// FR-45: an invitation's event crosses with its times and its normalized words, an ordinary
/// message says it has none, and the call that would read one fails rather than answers.
#[test]
fn an_invitations_event_crosses_and_an_ordinary_message_has_none() {
    use sift_provider::adapter::{PartDescriptor, calendar};
    let app = start(run_inline, ignored_root());
    let message = ordinary_message(app);
    let read = |token: &str| {
        let mut event = core::mem::MaybeUninit::<SiftInvitation>::uninit();
        let status = unsafe {
            sift_document_invitation(app, token.as_ptr(), token.len(), event.as_mut_ptr())
        };
        // SAFETY: `Ok` is the entry point's promise that it wrote the record.
        (status == SiftStatus::Ok).then(|| unsafe { event.assume_init() })
    };
    let ordinary = open(app, message);
    assert_eq!(ordinary.has_invitation, 0);
    assert!(read(&text(ordinary.token)).is_none());

    let ics = b"BEGIN:VCALENDAR\nMETHOD:CANCEL\nBEGIN:VEVENT\nSUMMARY:Plan\x07ning\n\
        ORGANIZER;CN=Jane:mailto:jane@example.test\nRRULE:FREQ=WEEKLY\n\
        DTSTART:20260310T130000Z\nDTEND:20260310T140000Z\nEND:VEVENT\nEND:VCALENDAR\n";
    let part = PartDescriptor {
        id: "1".into(),
        media_type: "text/calendar".into(),
        filename: None,
        size: ics.len() as u64,
    };
    unsafe { layer(app) }
        .expect("a live layer")
        .session
        .lock()
        .expect("session")
        .app_mut()
        .cache_body(
            sift_foundation::identity::LocalId::from_u128(message.to_u128()),
            &sift_app::body_cache::Body {
                structure: vec![part],
                parts: Vec::new(),
                invitation: calendar::parse(ics),
            },
        )
        .expect("cached");
    let document = open(app, message);
    assert_eq!(document.has_invitation, 1);
    let event = read(&text(document.token)).expect("an event");
    assert_eq!(
        (event.kind, event.repeats),
        (SIFT_INVITATION_CANCELLATION, 1)
    );
    assert_eq!(text(event.title), "\u{2068}Planning\u{2069}");
    assert_eq!(text(event.organizer_name), "\u{2068}Jane\u{2069}");
    assert_eq!(
        text(event.organizer_address),
        "\u{2068}jane@example.test\u{2069}"
    );
    assert!(event.location.is_null());
    let hour = 3_600_000;
    assert_eq!(
        (event.start.form, event.start.millis),
        (SIFT_MOMENT_INSTANT, 1_773_100_800_000 + 13 * hour)
    );
    assert_eq!(event.end.millis - event.start.millis, hour);
    assert!(event.start.zone.is_null());
    let _ = unsafe { sift_shutdown(app) };
}

/// The rows borrow from the document, and closing it is what tells the shell to stop
/// reading them. A read after the close must fail rather than hand back a dangling slice.
#[test]
fn closing_a_document_takes_its_rows_with_it() {
    let app = start(run_inline, ignored_root());
    let message = hostile_message(app);
    let token = text(open(app, message).token);

    assert_eq!(
        unsafe { sift_close_document(app, token.as_ptr(), token.len()) },
        SiftStatus::Ok
    );
    let mut rows = SiftRows::empty();
    assert_eq!(
        unsafe { sift_document_withheld(app, token.as_ptr(), token.len(), &raw mut rows) },
        SiftStatus::Failed
    );
    let _ = unsafe { sift_shutdown(app) };
}

/// FR-10's three sources, and the one a type check never sees. The declared type is
/// `application/pdf`, the name renders `invoice.pdf`, and the extension the platform acts
/// on is `.exe`.
#[test]
fn an_attachment_crosses_with_the_warning_a_type_check_would_have_missed() {
    let app = start(run_inline, ignored_root());
    let message = hostile_message(app);

    let heard: &'static Heard = Box::leak(Box::default());
    let ticket = ask_attachments(app, message, heard);
    let listed = heard.answer(app, ticket);
    assert_eq!(listed.status, SiftStatus::Ok);
    assert_eq!(listed.attachments.len(), 1);
    let (media_type, file_name, display_name, warning) = &listed.attachments[0];

    assert_eq!(media_type, "application/pdf");
    assert_eq!(file_name, "invoicefdp.exe");
    assert!(
        !file_name.contains('\u{202E}'),
        "the override is gone from the name a save would use"
    );
    assert!(
        display_name.contains('\u{202E}'),
        "and is *kept* in the display name, which NFR-54 isolates rather than strips"
    );
    assert_ne!(warning & SIFT_WARN_EXTENSION, 0);
    assert_ne!(warning & SIFT_WARN_DISAGREES, 0);
    let _ = unsafe { sift_shutdown(app) };
}

/// Plan a save of `part` of `message` into `directory`, as the bar does once the person
/// chose one.
pub(super) fn plan_save(
    app: *mut SiftApp,
    message: SiftId,
    part: &str,
    directory: &str,
) -> (SiftStatus, SiftSavePlan<'static>) {
    let mut plan = SiftSavePlan {
        plan: 0,
        final_path: SiftStr::null(),
        renamed: 0,
        declared_size: 0,
    };
    let status = unsafe {
        sift_plan_attachment_save(
            app,
            message,
            part.as_ptr(),
            part.len(),
            directory.as_ptr(),
            directory.len(),
            &raw mut plan,
        )
    };
    (status, plan)
}

/// NFR-53: the exact final path is resolved and shown **before** the write, and the write
/// takes the plan rather than a path — so what is written is what was shown.
///
/// #262: the plan is read from the open document's structure and asks no provider, and
/// the write is **asked, not made** — the call returns a ticket, the fetch and the write
/// happen on the worker (a round trip on this thread, the shell's loop, would fail the
/// guard), and the answer arrives through the callback.
#[test]
fn planning_a_save_writes_nothing_and_naming_the_plan_is_what_writes() {
    let directory = scratch();
    let app = start(run_inline, ignored_root());
    let message = hostile_message(app);
    let part = "2";
    let path = directory.to_str().expect("utf-8");

    // Nothing open, so no structure in hand, and no provider is asked for one.
    assert_eq!(plan_save(app, message, part, path).0, SiftStatus::Failed);

    let _document = open(app, message);
    let (status, plan) = plan_save(app, message, part, path);
    assert_eq!(status, SiftStatus::Ok);
    let shown = text(plan.final_path);
    assert!(shown.ends_with("invoicefdp.exe"), "{shown}");
    assert_eq!(plan.renamed, 1, "the name was derived, and it says so");
    assert_eq!(
        std::fs::read_dir(&*directory).expect("readable").count(),
        0,
        "planning wrote a file"
    );

    let heard: &'static Heard = Box::leak(Box::default());
    let (status, ticket) = ask_save(app, plan.plan, heard);
    assert_eq!(status, SiftStatus::Ok);
    let saved = heard.answer(app, ticket);
    assert_eq!(saved.status, SiftStatus::Ok);
    let (written, warning) = saved.saved.expect("an outcome with Ok");
    assert_eq!(
        std::fs::read(std::path::Path::new(&shown))
            .expect("written")
            .get(..2),
        Some(b"MZ".as_slice()),
        "written to exactly the path that was shown"
    );
    assert!(written > 0);
    // The content is the fourth source, and it only exists once the bytes are here.
    assert_ne!(warning & SIFT_WARN_DECLARED, 0);

    // The plan is consumed: one plan writes one file, so a repeat cannot overwrite it.
    assert_eq!(ask_save(app, plan.plan, heard).0, SiftStatus::Failed);
    let _ = unsafe { sift_shutdown(app) };
}

/// FR-34's queue, across the boundary — and the sentence a person opens the runtime panel
/// to read: everything is `Pending`, so nothing has been sent.
#[test]
fn the_queue_shows_a_watched_accounts_triage_as_recorded_and_unsent() {
    let app = start(run_inline, ignored_root());
    let message = hostile_message(app);
    let _ = unsafe { sift_select(app, &raw const message, 1) };
    assert_eq!(do_action(app, "message.archive"), SiftStatus::Ok);

    let name = "mail";
    let mut rows = SiftRows::empty();
    assert_eq!(
        unsafe { sift_queue(app, name.as_ptr(), name.len(), &raw mut rows) },
        SiftStatus::Ok
    );
    assert_eq!(rows.len(), 1);
    // SAFETY: the table is held by the layer until the next call.
    let row = &unsafe { rows.as_slice() }[0];
    assert_eq!(text(row.intent), "archive");
    assert_eq!(
        text(row.state),
        "Pending",
        "an account that is only watched must show nothing as issued"
    );
    assert_eq!(row.message, message);
    let _ = unsafe { sift_shutdown(app) };
}

/// D-24's attribution is a tagging allocator, so the numbers do not add up to the process
/// total — and reporting them as though they did would paper over exactly the gap the
/// tagging exists to measure.
#[test]
fn memory_is_reported_per_subsystem_and_the_total_is_reported_beside_it() {
    let app = start(drop_it, ignored_root());
    let mut rows = SiftRows::empty();
    assert_eq!(unsafe { sift_memory(app, &raw mut rows) }, SiftStatus::Ok);
    // SAFETY: the table is held by the layer.
    let listed = unsafe { rows.as_slice() };
    assert_eq!(listed.len(), sift_subsystem::Subsystem::ALL.len() + 1);
    assert_eq!(text(listed[listed.len() - 1].name), "attributed");
    let _ = unsafe { sift_shutdown(app) };
}

/// FR-34's *every cache's statistics*, and D-133's window among them with its budget.
#[test]
fn every_declared_cache_is_reported_with_its_budget() {
    let app = start(drop_it, ignored_root());
    let mut rows = SiftRows::empty();
    assert_eq!(unsafe { sift_caches(app, &raw mut rows) }, SiftStatus::Ok);
    // SAFETY: the table is held by the layer.
    let listed = unsafe { rows.as_slice() };
    let shared = listed
        .iter()
        .find(|c| text(c.name) == "shared-images")
        .expect("declared with nothing in it");
    assert_eq!(shared.live_bytes, 0);
    assert_eq!(
        shared.budget_bytes,
        sift_foundation::limits::L48_SHARED_IMAGE_BYTES
    );
    let _ = unsafe { sift_shutdown(app) };
}

/// FR-9 and D-126: the raw view crosses as the message's own source, verbatim — the
/// script and the tracking address included, because it is inert text a shell draws
/// natively — with no document open, and a refusal empties what the layer held.
#[test]
fn the_raw_source_crosses_as_the_messages_own_text_by_message() {
    let app = start(run_inline, ignored_root());
    let message = hostile_message(app);

    let heard: &'static Heard = Box::leak(Box::default());
    let ticket = ask_source(app, message, heard);
    let answered = heard.answer(app, ticket);
    assert_eq!(answered.status, SiftStatus::Ok);
    let read = answered.source.expect("a source");
    assert!(read.contains("Message-ID: <"), "{read:?}");
    assert!(
        read.contains("<script>"),
        "the source is verbatim: {read:?}"
    );
    assert!(read.contains("https://tracker.test/"), "{read:?}");

    // A message nobody holds is refused, and with no source.
    let ticket = ask_source(app, SiftId::from_u128(7), heard);
    let refused = heard.answer(app, ticket);
    assert_eq!(refused.status, SiftStatus::Failed);
    assert!(refused.source.is_none(), "a refusal carried a source");
    let _ = unsafe { sift_shutdown(app) };
}

/// FR-9: the plain-text view crosses as the sanitized tree's text — the words a reader
/// sees, and none of the markup, script or addresses the sender wrote around them — and
/// goes with the document when it closes.
#[test]
fn the_plain_text_view_crosses_as_the_sanitized_text_of_an_open_document() {
    let app = start(run_inline, ignored_root());
    let message = hostile_message(app);
    let token = text(open(app, message).token);

    let mut plain = SiftStr::null();
    assert_eq!(
        unsafe { sift_document_text(app, token.as_ptr(), token.len(), &raw mut plain) },
        SiftStatus::Ok
    );
    let read = text(plain);
    assert!(!read.trim().is_empty(), "the view is empty: {read:?}");
    assert!(read.contains("Your statement is ready."), "{read:?}");
    // Inert: the markup is gone, not escaped, so there is nothing for a view to parse.
    for markup in ["<", "href", "http", "script"] {
        assert!(!read.contains(markup), "`{markup}` survived into {read:?}");
    }

    assert_eq!(
        unsafe { sift_close_document(app, token.as_ptr(), token.len()) },
        SiftStatus::Ok
    );
    assert_ne!(
        unsafe { sift_document_text(app, token.as_ptr(), token.len(), &raw mut plain) },
        SiftStatus::Ok,
        "a closed document's text must not be readable"
    );
    let _ = unsafe { sift_shutdown(app) };
}

/// FR-33 item 1: which stages ran, for a message that is open.
#[test]
fn the_debug_view_can_read_which_stages_ran_over_an_open_document() {
    let app = start(run_inline, ignored_root());
    let message = hostile_message(app);
    let token = text(open(app, message).token);

    let mut rows = SiftRows::empty();
    assert_eq!(
        unsafe { sift_document_stages(app, token.as_ptr(), token.len(), &raw mut rows) },
        SiftStatus::Ok
    );
    // SAFETY: the document is open.
    let stages: Vec<String> = unsafe { rows.as_slice() }
        .iter()
        .map(|s| text(*s))
        .collect();
    assert!(stages.contains(&"sanitize".to_owned()), "{stages:?}");
    assert!(stages.contains(&"filter".to_owned()), "{stages:?}");
    let _ = unsafe { sift_shutdown(app) };
}
