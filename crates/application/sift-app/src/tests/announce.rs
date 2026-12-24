//! FR-23's announcement rules, and FR-4's revocation question.

use super::*;
use sift_sync::ingest::Arrival;

#[test]
fn only_two_known_different_addresses_let_a_grant_be_revoked() {
    // FR-4 narrowed by D-89: a second mailbox of one provider is told apart from the same
    // one, and unknown on either side is still "might be the same", which withholds.
    assert!(!may_be_one_mailbox(
        Some("a@example.test"),
        Some("b@example.test")
    ));
    assert!(may_be_one_mailbox(
        Some("a@example.test"),
        Some("A@Example.TEST")
    ));
    assert!(may_be_one_mailbox(Some("a@example.test"), None));
    assert!(may_be_one_mailbox(None, Some("a@example.test")));
    assert!(may_be_one_mailbox(None, None));
}

/// FR-23's filters, over two shape accounts that each hold an inbox (folder 1) and an
/// archive (folder 2), with messages written as ingest would leave them.
struct Notices {
    app: App,
    one: AccountId,
    two: AccountId,
}

impl Notices {
    fn new() -> Self {
        let mut app = App::new();
        app.add_account("one", "rich").expect("one");
        app.add_account("two", "rich").expect("two");
        for name in ["one", "two"] {
            app.account(name)
                .expect("open")
                .store
                .store
                .execute(
                    "INSERT INTO folder (id, remote_id, special_use, display_name, watched)
                         VALUES (2, 'ARCHIVE', 'Archive', 'Archive', 1)",
                    [],
                )
                .expect("archive");
        }
        let one = app.account("one").expect("one").id;
        let two = app.account("two").expect("two").id;
        Self { app, one, two }
    }

    /// A message arrived in `folder`, carrying D-44 digest `digest` (all zero for none).
    fn arrived(&mut self, name: &str, n: u128, folder: i64, digest: u8) -> Arrival {
        let id = LocalId::from_u128(n);
        let received = u64::try_from(n).expect("small") * 100;
        let account = self.app.account(name).expect("open");
        insert_message(account, id, &format!("message {n}"), received).expect("insert");
        account
            .store
            .store
            .execute(
                "UPDATE message SET fallback_digest = ?2 WHERE id = ?1",
                rusqlite::params![id.to_bytes().to_vec(), vec![digest; 32]],
            )
            .expect("digest");
        Arrival {
            id,
            received_millis: received,
            folder,
        }
    }

    fn announce(
        &self,
        rule: &settings::FolderRule,
        name: &str,
        arrivals: &[Arrival],
        announced: &mut BTreeMap<(u32, Vec<u8>), AccountId>,
    ) -> Option<(usize, Option<LocalId>)> {
        let id = if name == "one" { self.one } else { self.two };
        self.app
            .announcement_under(rule, id, name, arrivals, announced)
            .map(|n| {
                assert_eq!(n.account, id);
                (n.delivered, n.newest.map(|r| r.id))
            })
    }
}

#[test]
fn the_default_rule_announces_the_inbox_and_not_a_watched_archive() {
    // #123: the count was summed across every watched folder, so an archive's arrival was
    // announced — and could be the one the banner named.
    let mut n = Notices::new();
    let inbox = n.arrived("one", 1, 1, 1);
    let archive = n.arrived("one", 2, 2, 2);
    let rule = n.app.notification_rule("one");
    assert_eq!(rule, settings::FolderRule::installation_default(true));

    let mut announced = BTreeMap::new();
    assert_eq!(
        n.announce(&rule, "one", &[inbox, archive], &mut announced),
        Some((1, Some(inbox.id))),
        "the archive's newer arrival was counted or named"
    );
    assert_eq!(
        n.announce(&rule, "one", &[archive], &mut announced),
        None,
        "an account whose only arrival its rule leaves out still has an entry"
    );
}

#[test]
fn a_rule_of_all_or_none_or_one_folder_is_what_is_announced() {
    let mut n = Notices::new();
    let inbox = n.arrived("one", 1, 1, 1);
    let archive = n.arrived("one", 2, 2, 2);
    let both = [inbox, archive];
    let rules = [
        (settings::FolderRule::All, Some((2, Some(archive.id)))),
        (settings::FolderRule::None, None),
        (
            settings::FolderRule::Only(vec![settings::FolderSelector::Folder(2)]),
            Some((1, Some(archive.id))),
        ),
    ];
    for (rule, expected) in rules {
        assert_eq!(
            n.announce(&rule, "one", &both, &mut BTreeMap::new()),
            expected,
            "{rule:?}"
        );
    }
}

#[test]
fn a_message_in_two_accounts_is_announced_once_in_one_fire() {
    // FR-23: across accounts, the same message is announced once, by D-44's digest.
    let mut n = Notices::new();
    let rule = settings::FolderRule::All;
    let first = n.arrived("one", 1, 1, 7);
    let same = n.arrived("two", 2, 1, 7);
    let other = n.arrived("two", 3, 1, 8);

    let mut announced = BTreeMap::new();
    assert_eq!(
        n.announce(&rule, "one", &[first], &mut announced),
        Some((1, Some(first.id)))
    );
    assert_eq!(
        n.announce(&rule, "two", &[same], &mut announced),
        None,
        "a duplicate of a message another account announced got a banner of its own"
    );
    assert_eq!(
        n.announce(&rule, "two", &[same, other], &mut announced),
        Some((1, Some(other.id))),
        "the duplicate was counted, or took the distinct message down with it"
    );
}

#[test]
fn what_is_not_a_duplicate_is_announced_by_both_accounts() {
    let mut n = Notices::new();
    let all = settings::FolderRule::All;

    // The all-zero digest an envelope-less row carries stands for no message.
    let mut announced = BTreeMap::new();
    let a = n.arrived("one", 1, 1, 0);
    let b = n.arrived("two", 2, 1, 0);
    assert!(n.announce(&all, "one", &[a], &mut announced).is_some());
    assert!(
        n.announce(&all, "two", &[b], &mut announced).is_some(),
        "two rows with no digest were taken for one message"
    );

    // Equal bytes under different rule versions are not comparable — D-104.
    let mut announced = BTreeMap::new();
    let c = n.arrived("one", 3, 1, 9);
    let d = n.arrived("two", 4, 1, 9);
    n.app
        .account("two")
        .expect("open")
        .store
        .store
        .execute(
            "UPDATE message SET digest_rule_version = 2 WHERE id = ?1",
            [d.id.to_bytes().to_vec()],
        )
        .expect("version");
    assert!(n.announce(&all, "one", &[c], &mut announced).is_some());
    assert!(
        n.announce(&all, "two", &[d], &mut announced).is_some(),
        "digests under different rule versions were compared"
    );

    // An account whose rule leaves the message out does not silence one whose rule
    // includes it.
    let mut announced = BTreeMap::new();
    let e = n.arrived("one", 5, 2, 11);
    let f = n.arrived("two", 6, 1, 11);
    let inbox = settings::FolderRule::installation_default(true);
    assert_eq!(n.announce(&inbox, "one", &[e], &mut announced), None);
    assert_eq!(
        n.announce(&inbox, "two", &[f], &mut announced),
        Some((1, Some(f.id))),
        "a message nobody announced was dropped as a duplicate"
    );
}

#[test]
fn a_rule_that_cannot_be_read_is_refused_rather_than_stored() {
    let mut app = App::new();
    app.add_account("one", "rich").expect("one");
    let refused = app
        .set_account_setting("one", settings::FOLDER_RULES, "Posteingang")
        .expect_err("accepted");
    assert!(refused.contains("Posteingang"), "{refused}");
}

#[test]
fn an_account_reads_its_recorded_rule_or_else_the_installation_default() {
    // Declared first so it drops last, after the container that holds its registry open.
    let scratch = Scratch(
        std::env::temp_dir().join(format!("sift-app-notification-rule-{}", std::process::id())),
    );
    let root = &scratch.0;
    let _ = std::fs::remove_dir_all(root);
    let mut n = Notices::new();
    // The accounts were opened in scratch mode, because `create_account` reaches the
    // platform credential store when a container is open. The container is attached
    // after, and each open account takes the identity the registry issued it, which is
    // all the setting reads under test key on.
    let mut container = container::Container::open(root, &Keys::default()).expect("container");
    for name in ["one", "two"] {
        let registered = container.register("rich", name).expect("register");
        n.app.accounts.get_mut(name).expect("open").id = registered.id;
    }
    let one = n.app.accounts["one"].id;
    let two = n.app.accounts["two"].id;
    container
        .set_account_setting(one, settings::FOLDER_RULES, "archive")
        .expect("one's rule");
    // Written past `App::set_account_setting`'s grammar check, as a value recorded by a
    // build that knew a token this one does not would be.
    container
        .set_account_setting(two, settings::FOLDER_RULES, "starred")
        .expect("two's rule");
    n.app.container = Some(container);

    let archive = settings::FolderRule::Only(vec![settings::FolderSelector::SpecialUse("Archive")]);
    assert_eq!(
        n.app.notification_rule("one"),
        archive,
        "the recorded rule was not read"
    );
    assert_eq!(
        n.app.notification_rule("two"),
        settings::FolderRule::installation_default(true),
        "unreadable text did not fall back to the installation default"
    );

    // D-101's default turned off is `none`, not `all` — for an account with unreadable
    // text and for one with none recorded — and an account's own rule still wins.
    n.app
        .set_setting("notify.new-mail-in-inbox", "false")
        .expect("default off");
    assert_eq!(
        n.app.notification_rule("two"),
        settings::FolderRule::None,
        "the default turned off was not `none`"
    );
    n.app
        .container
        .as_mut()
        .expect("container")
        .set_account_setting(two, settings::FOLDER_RULES, "")
        .expect("cleared");
    assert_eq!(n.app.notification_rule("two"), settings::FolderRule::None);
    assert_eq!(n.app.notification_rule("one"), archive);
}
