//! #341 — an account's tags as a tree, and a list scoped to one of them, across the boundary.

use super::*;

/// The identities of the last window delivered. Travels as the callback's context.
extern "C" fn keep_window(
    context: *mut c_void,
    _: SiftObservation,
    _: Generation,
    rows: SiftRows<'_, SiftMessageRow<'_>>,
) {
    // SAFETY: the context is a live `Vec` for the duration of the call that posted this
    // delivery, and the rows are live for the duration of the callback.
    let window = unsafe { &mut *context.cast::<Vec<u128>>() };
    *window = unsafe { rows.as_slice() }
        .iter()
        .map(|r| r.id.to_u128())
        .collect();
}

/// One account, `mail`, declaring `/` as its tag separator, holding message 41 tagged
/// `Work/Clients` and message 42 tagged `Work/Clients` and `receipts`.
fn tagged(app: *mut SiftApp) -> SiftId {
    let name = "mail";
    let mut id = SiftId::from_u128(0);
    assert_eq!(
        unsafe { sift_add_replayed_account(app, name.as_ptr(), name.len(), &raw mut id) },
        SiftStatus::Ok
    );
    let stored = |name: &str| {
        sift_foundation::normalize::for_display(name)
            .as_str()
            .to_owned()
    };
    let layer = unsafe { layer(app) }.expect("a layer");
    let mut session = layer.session.lock().expect("the session");
    let account = session.app_mut().account(name).expect("open");
    account.capabilities.tag_hierarchy = sift_provider::capability::TagHierarchy::Separated('/');
    account
        .store
        .store
        .execute(
            "INSERT INTO folder (id, remote_id, special_use, display_name, watched)
             VALUES (1, 'INBOX', 'Inbox', 'Inbox', 1)",
            [],
        )
        .expect("folder");
    for (message, at) in [(41, 100), (42, 200)] {
        let message = sift_foundation::identity::LocalId::from_u128(message);
        sift_app::insert_message(account, message, "tagged", at).expect("insert");
    }
    let store = &account.store.store;
    for (on, tag) in [
        (41u128, "Work/Clients"),
        (42, "Work/Clients"),
        (42, "receipts"),
    ] {
        store
            .execute(
                "INSERT OR IGNORE INTO tag (name) VALUES (?1)",
                [stored(tag)],
            )
            .expect("tag");
        store
            .execute(
                "INSERT INTO message_tag (message_id, tag_id)
                 SELECT ?1, id FROM tag WHERE name = ?2",
                (
                    sift_foundation::identity::LocalId::from_u128(on)
                        .to_bytes()
                        .to_vec(),
                    stored(tag),
                ),
            )
            .expect("message tag");
    }
    id
}

#[test]
fn an_accounts_tags_cross_as_a_tree_nested_by_its_declared_separator() {
    let app = start(drop_it, ignored_root());
    let id = tagged(app);
    let mut rows = SiftRows::<SiftTagNode<'static>>::empty();
    assert_eq!(
        unsafe { sift_account_tag_tree(app, id, &raw mut rows) },
        SiftStatus::Failed,
        "tags nobody has read yet were answered as none (D-152)"
    );
    refresh_counts(app);
    assert_eq!(
        unsafe { sift_account_tag_tree(app, id, &raw mut rows) },
        SiftStatus::Ok
    );
    let read: Vec<(String, String, u32, u8)> = unsafe { rows.as_slice() }
        .iter()
        .map(|n| {
            (
                unsafe { n.name.as_str() }.unwrap_or_default().to_owned(),
                unsafe { n.value.as_str() }.unwrap_or_default().to_owned(),
                n.depth,
                n.carried,
            )
        })
        .collect();
    let row = |name: &str, value: &str, depth, carried| {
        (
            format!("\u{2068}{name}\u{2069}"),
            value.to_owned(),
            depth,
            carried,
        )
    };
    assert_eq!(
        read,
        [
            row("receipts", "receipts", 0, 1),
            row("Work", "Work", 0, 0),
            row("Clients", "Work/Clients", 1, 1),
        ]
    );
    let mut none = SiftRows::<SiftTagNode<'static>>::empty();
    assert_ne!(
        unsafe { sift_account_tag_tree(app, SiftId::from_u128(7), &raw mut none) },
        SiftStatus::Ok,
        "an account nobody added has no tags"
    );
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}

#[test]
fn a_tags_observation_lists_what_carries_it_and_follows_a_removal() {
    let app = start(run_inline, ignored_root());
    let id = tagged(app);
    let observe = |tag: &str, window: &mut Vec<u128>| {
        let mut observation = SiftObservation::NONE;
        let status = unsafe {
            sift_observe_tag(
                app,
                id,
                tag.as_ptr(),
                tag.len(),
                50,
                keep_window,
                (&raw mut *window).cast::<c_void>(),
                &raw mut observation,
            )
        };
        settle(app);
        (status, observation)
    };

    let mut window = Vec::new();
    let (status, observation) = observe("Work/Clients", &mut window);
    assert_eq!(status, SiftStatus::Ok);
    assert_eq!(window, [42, 41], "newest first");
    // A tag's parent is a tag of its own, and no message carries this one.
    let mut parent = Vec::new();
    let (_, parent_observation) = observe("Work", &mut parent);
    assert!(parent.is_empty());

    // Removing the tag from one message takes it out of the list before any round trip.
    let selected = SiftId::from_u128(42);
    assert_eq!(
        unsafe { sift_select(app, &raw const selected, 1) },
        SiftStatus::Ok
    );
    let tag = "Work/Clients";
    let mut gesture = SiftGesture {
        mutated: 0,
        enqueued: 0,
        skipped: 0,
        optimistic: 0,
        running: 0,
        total: 0,
    };
    assert_eq!(
        unsafe {
            sift_invoke_action(
                app,
                "message.remove-tag".as_ptr(),
                "message.remove-tag".len(),
                tag.as_ptr(),
                tag.len(),
                0,
                &raw mut gesture,
            )
        },
        SiftStatus::Ok
    );
    settle(app);
    assert_eq!(window, [41]);

    for o in [observation, parent_observation] {
        assert_eq!(unsafe { sift_cancel_observation(app, o) }, SiftStatus::Ok);
    }
    // The unified anchor and an empty tag are refused: a tag is one account's.
    let mut nothing = Vec::new();
    let mut observation = SiftObservation::NONE;
    assert_ne!(
        unsafe {
            sift_observe_tag(
                app,
                SiftId::from_u128(0),
                tag.as_ptr(),
                tag.len(),
                50,
                keep_window,
                (&raw mut nothing).cast::<c_void>(),
                &raw mut observation,
            )
        },
        SiftStatus::Ok
    );
    assert_ne!(observe("", &mut nothing).0, SiftStatus::Ok);
    assert_eq!(unsafe { sift_shutdown(app) }, SiftStatus::Ok);
}
