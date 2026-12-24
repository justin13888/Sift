use super::*;

fn entry(message: u128, bytes: u64, opened: u64) -> Entry {
    Entry {
        message,
        bytes,
        last_used_millis: opened,
        retired: false,
        has_queued_intent: false,
        is_open_in_a_reader: false,
    }
}

fn body(text: &str) -> Body {
    Body {
        structure: vec![
            PartDescriptor {
                id: "1".to_owned(),
                media_type: "text/html".to_owned(),
                filename: None,
                size: text.len() as u64,
            },
            PartDescriptor {
                id: "2".to_owned(),
                media_type: "application/pdf".to_owned(),
                filename: Some("minutes.pdf".to_owned()),
                size: 40 << 20,
            },
        ],
        parts: vec![("1".to_owned(), text.as_bytes().to_vec())],
        invitation: Some(Invitation {
            kind: Kind::Update,
            title: Some("Planning".to_owned()),
            location: None,
            organizer: Organizer {
                name: Some("Jane".to_owned()),
                address: Some("jane@example.test".to_owned()),
            },
            start: Some(Moment::Instant(-1)),
            end: Some(Moment::Local {
                millis: 1_773_100_800_000,
                zone: Some("Nowhere".to_owned()),
            }),
            repeats: true,
        }),
    }
}

#[test]
fn an_entry_reads_back_as_it_was_written() {
    let b = body("<p>hello</p>");
    let decoded = decode(
        &encode_structure(&b.structure),
        &encode_parts(&b.parts, b.invitation.as_ref()),
    );
    assert_eq!(decoded, Some(b));

    // Every form a time takes, and an event that says almost nothing.
    let spare = Invitation {
        kind: Kind::Cancellation,
        title: None,
        location: Some(String::new()),
        organizer: Organizer::default(),
        start: Some(Moment::Day(86_400_000)),
        end: None,
        repeats: false,
    };
    let floating = Invitation {
        kind: Kind::Request,
        start: Some(Moment::Local {
            millis: 0,
            zone: None,
        }),
        ..spare.clone()
    };
    for invitation in [None, Some(spare), Some(floating)] {
        let b = Body {
            invitation,
            ..body("")
        };
        let parts = encode_parts(&b.parts, b.invitation.as_ref());
        assert_eq!(decode(&encode_structure(&b.structure), &parts), Some(b));
    }
}

/// An entry kept before FR-45 still opens offline, unless its structure says there is an
/// invitation in it to read.
#[test]
fn an_entry_from_before_invitations_is_kept_unless_it_lists_a_calendar_part() {
    let mut b = body("<p>hello</p>");
    b.invitation = None;
    let mut parts = encode_parts(&b.parts, None);
    assert_eq!(
        parts.pop(),
        Some(0),
        "the invitation is the last thing written"
    );
    parts[0] = 1;
    assert_eq!(
        decode(&encode_structure(&b.structure), &parts),
        Some(b.clone())
    );

    b.structure.push(PartDescriptor {
        id: "3".to_owned(),
        media_type: "text/calendar".to_owned(),
        filename: None,
        size: 900,
    });
    assert_eq!(decode(&encode_structure(&b.structure), &parts), None);
}

#[test]
fn a_damaged_entry_is_a_miss_and_never_a_panic() {
    let b = body("<p>hello</p>");
    let structure = encode_structure(&b.structure);
    let parts = encode_parts(&b.parts, b.invitation.as_ref());
    for cut in 0..structure.len() {
        assert_eq!(decode(&structure[..cut], &parts), None, "cut at {cut}");
    }
    for cut in 0..parts.len() {
        assert_eq!(decode(&structure, &parts[..cut]), None, "cut at {cut}");
    }
    // A count claiming more items than there are bytes is refused before any allocation.
    let mut lying = vec![FORMAT];
    lying.extend_from_slice(&u64::MAX.to_le_bytes());
    assert_eq!(decode(&lying, &parts), None);
    assert_eq!(
        decode(&structure, &[PARTS_FORMAT + 1]),
        None,
        "another format"
    );
}

/// NFR-14: over budget, a pass ends at or under the budget — at the low-water mark — with
/// nothing spared.
#[test]
fn the_budget_is_honoured() {
    let entries: Vec<Entry> = (1..=20).map(|i| entry(i, 100, i as u64)).collect();
    let pass = plan(&entries, 1_000, 0);
    let left: u64 = 2_000 - pass.freed_bytes;
    assert!(left <= 900, "left {left} bytes against a 1000 budget");
    assert_eq!(pass.over_budget_by, 0);
    // And under budget nothing at all is taken.
    assert!(plan(&entries, 2_000, 0).evicted.is_empty());
}

/// D-102: retired entries go first, even ahead of ones opened longer ago.
#[test]
fn retired_entries_are_evicted_first() {
    let mut entries: Vec<Entry> = (1..=10).map(|i| entry(i, 100, i as u64)).collect();
    entries[9].retired = true;
    entries[8].retired = true;
    let pass = plan(&entries, 900, 0);
    assert_eq!(&pass.evicted[..2], &[9, 10], "{pass:?}");
}

/// Then least recently opened, in that order.
#[test]
fn the_rest_go_least_recently_opened_first() {
    let entries = [entry(1, 100, 30), entry(2, 100, 10), entry(3, 100, 20)];
    let pass = plan(&entries, 150, 0);
    assert_eq!(pass.evicted, vec![2, 3], "{pass:?}");
}

/// The open message and a message with a queued intent are never evicted, and the
/// overshoot they cause is a number.
#[test]
fn open_and_queued_messages_are_spared() {
    let mut open = entry(1, 500, 0);
    open.is_open_in_a_reader = true;
    let mut queued = entry(2, 500, 1);
    queued.has_queued_intent = true;
    queued.retired = true;
    let entries = [open, queued, entry(3, 500, 99)];
    let pass = plan(&entries, 600, 0);
    assert_eq!(pass.evicted, vec![3]);
    assert_eq!(pass.over_budget_by, 400);
    // Age spares them too.
    assert_eq!(plan(&entries, u64::MAX, 1_000).evicted, vec![3]);
}

/// "Whichever binds first": far under the byte budget, the age cutoff still evicts.
#[test]
fn age_binds_on_its_own() {
    let entries = [entry(1, 10, 5), entry(2, 10, 5_000)];
    assert_eq!(plan(&entries, u64::MAX, 1_000).evicted, vec![1]);
}

/// D-73: a prefetched entry nobody opened goes before anything somebody did, and ages from
/// when it was stored rather than from a last use it never had.
#[test]
fn an_unopened_prefetch_goes_first_and_ages_from_its_store() {
    let opened = (entry(1, 100, 100), 100);
    let prefetched = (entry(2, 100, 0), 200);
    let pass = plan_aged(&[opened.clone(), prefetched.clone()], 150, 0);
    assert_eq!(pass.evicted, vec![2], "{pass:?}");
    let pass = plan_aged(&[opened, prefetched], u64::MAX, 150);
    assert_eq!(pass.evicted, vec![1], "{pass:?}");
}

// ── Through the application ──────────────────────────────────────────────────────────

/// Every message the recorded corpus holds that opens, after a sync.
fn opened(app: &mut App) -> Vec<LocalId> {
    app.add_replayed_account("mail").expect("added");
    app.sync("mail", 5).expect("sync");
    let listed = crate::list_messages(app.account("mail").expect("open")).expect("list");
    listed
        .iter()
        .map(|(m, _)| *m)
        .filter(|m| app.open_document(*m, false, false).is_ok())
        .collect()
}

fn store(app: &mut App) -> &Connection {
    &app.account("mail").expect("open").store.store
}

fn cached(app: &mut App) -> Vec<LocalId> {
    let mut stmt = store(app)
        .prepare("SELECT message_id FROM body_cache ORDER BY message_id")
        .expect("prepare");
    stmt.query_map([], |r| r.get::<_, Vec<u8>>(0))
        .expect("query")
        .map(|k| LocalId::from_bytes(k.expect("row").try_into().expect("16 bytes")))
        .collect()
}

/// Claim `bytes` for one entry, so a test can put the cache over a real budget without
/// writing gigabytes.
fn weigh(app: &mut App, message: LocalId, bytes: u64, opened: u64) {
    store(app)
        .execute(
            "UPDATE body_cache SET bytes = ?2, opened_millis = ?3 WHERE message_id = ?1",
            rusqlite::params![message.to_bytes().to_vec(), millis(bytes), millis(opened)],
        )
        .expect("weighed");
}

#[test]
fn an_open_is_kept_and_the_next_open_asks_the_provider_nothing() {
    let mut app = App::new();
    let ids = opened(&mut app);
    let id = *ids.first().expect("the corpus has a message that opens");
    assert_eq!(cached(&mut app), {
        let mut all = ids.clone();
        all.sort();
        all
    });
    let first = app.open_document(id, false, false).expect("opened").html;

    // With no provider behind the account at all, the cached body still opens: FR-12.
    app.account("mail").expect("open").adapter = None;
    let again = app
        .open_document(id, false, false)
        .expect("served from the cache");
    assert_eq!(again.html.len(), first.len());

    let report = app.body_cache_report();
    assert_eq!(report.name, NAME);
    assert_eq!(report.entries, ids.len() as u64);
    assert!(report.live_bytes > 0, "the live size is reported");
    assert!(report.is_bounded() && report.within_budget());
    assert!(
        report.hits >= 2 && report.misses >= ids.len() as u64,
        "{report:?}"
    );
}

#[test]
fn a_message_held_only_in_archive_or_trash_is_retired_and_goes_first() {
    let mut app = App::new();
    let ids = opened(&mut app);
    assert!(ids.len() >= 2, "the corpus has two messages that open");
    let (archived, kept) = (ids[0], ids[1]);
    let s = store(&mut app);
    s.execute(
        "INSERT INTO folder (remote_id, special_use, display_name) VALUES ('arc', ?1, 'A')",
        [sift_sync::ingest::special_use_name(SpecialUse::Archive)],
    )
    .expect("folder");
    s.execute(
        "DELETE FROM message_location WHERE message_id = ?1",
        [archived.to_bytes().to_vec()],
    )
    .expect("moved out");
    s.execute(
        "INSERT INTO message_location (message_id, folder_id)
             SELECT ?1, id FROM folder WHERE remote_id = 'arc'",
        [archived.to_bytes().to_vec()],
    )
    .expect("moved in");

    // Archived most recently opened, so least-recently-used alone would keep it. Two
    // gigabytes apiece against the default two: over budget, and one must go.
    // Inside the age budget throughout, so only bytes bind.
    let gib = 1 << 30;
    let now = app.clock.wall_millis();
    for id in &ids {
        weigh(&mut app, *id, 0, now);
    }
    weigh(&mut app, archived, gib, now);
    weigh(&mut app, kept, gib + 1, now - 1);

    let tended = app.tend_body_cache();
    assert_eq!(tended.evicted, 1, "{tended:?}");
    let left = cached(&mut app);
    assert!(!left.contains(&archived), "the retired entry was kept");
    assert!(left.contains(&kept));
    let retired: i64 = store(&mut app)
        .query_row(
            "SELECT count(*) FROM body_cache WHERE retired = 1",
            [],
            |r| r.get(0),
        )
        .expect("count");
    assert_eq!(retired, 0, "only the archived message was retired");
    assert_eq!(app.body_cache_report().evictions, 1);
}

#[test]
fn the_open_message_survives_a_pass_that_takes_everything_else() {
    let mut app = App::new();
    let ids = opened(&mut app);
    let open = *ids.last().expect("a message");
    app.open_message = Some(open);
    let now = app.clock.wall_millis();
    // Every entry over the age cutoff: all of them expire, but the one in the reader.
    for id in &ids {
        weigh(&mut app, *id, 10, now.saturating_sub(365 * DAY_MILLIS));
    }
    let tended = app.tend_body_cache();
    assert_eq!(tended.evicted, ids.len() - 1, "{tended:?}");
    assert_eq!(cached(&mut app), vec![open]);
    // Evicted is "not cached", and the next open fetches it again.
    app.open_message = None;
    let other = ids[0];
    if other != open {
        app.open_document(other, false, false).expect("refetched");
        assert!(cached(&mut app).contains(&other));
    }
}
