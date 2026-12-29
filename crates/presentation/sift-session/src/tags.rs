//! FR-37's tags, by name, as a shell offers them to choose from (#312).
//!
//! A shell that asks a person to type the tag to remove has a typo settle as success: a name
//! the message does not carry is a removal with nothing to do. So the tags a selection
//! carries, and the ones its account already uses, are read here, where both the store and
//! the overlay are in scope, and a shell offers those.
//!
//! **Through the overlay**, like every row a shell draws (D-51). A tag the person just removed
//! is not offered for removal again while the removal is still on its way, and one they just
//! added is.

use std::collections::BTreeSet;

use sift_app::OpenAccount;
use sift_app::rows::{same_tag, tag_value};
use sift_foundation::identity::LocalId;
use sift_mutations::intent::Intent;
use sift_provider::capability::TagHierarchy;

use crate::Session;

impl Session {
    /// Every tag a message in the selection carries, by name, once each, in
    /// [`ordered`]'s order.
    ///
    /// The union rather than the intersection: removing a tag from a selection where only some
    /// messages carry it is a removal from those, and a no-op on the rest. A message no account
    /// holds contributes nothing.
    ///
    /// # Errors
    /// A store could not be read.
    pub fn selection_tags(&self) -> Result<Vec<Tag>, String> {
        let mut names = Vec::new();
        for &message in &self.app().selection {
            let Some(owner) = self
                .app()
                .owner_of(message)
                .cloned()
                .or_else(|| self.app().owner_of_stored(message))
            else {
                continue;
            };
            let Some((_, account)) = self.app().accounts().find(|(name, _)| **name == owner) else {
                continue;
            };
            names.extend(carried(account, message)?);
        }
        Ok(ordered(names))
    }

    /// Every tag the named account's messages carry, by name, once each, in [`ordered`]'s
    /// order: what *Add Tag…* offers before a person types a new one. A shell offers it as last
    /// read, by [`Tag::carried_in`], because this asks about every tag the account has and is
    /// never made on a shell's loop (D-152).
    ///
    /// A tag no stored message carries is not offered. The store keeps a tag's name after its
    /// last message loses it, and offering it would present a tag the provider may no longer
    /// have. A tag a pending intent is adding is offered, so a new one is there to choose for
    /// the next message before the provider has confirmed it.
    ///
    /// # Errors
    /// There is no such account, or its store could not be read.
    pub fn account_tags(&self, account: &str) -> Result<Vec<Tag>, String> {
        sift_foundation::shell_loop::assert_off("the account tags' store read");
        let (_, open) = self
            .app()
            .accounts()
            .find(|(name, _)| *name == account)
            .ok_or_else(|| format!("no account `{account}`"))?;
        let mut stmt = open
            .store
            .store
            .prepare(
                "SELECT t.name FROM tag t
                 WHERE EXISTS (SELECT 1 FROM message_tag mt WHERE mt.tag_id = t.id)",
            )
            .map_err(|e| e.to_string())?;
        let mut names = stmt
            .query_map([], |r| {
                r.get::<_, String>(0).map(|n| tag_value(&n).to_owned())
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        // Each name once, because one gesture queues the same one for every message it changes.
        let adding: BTreeSet<&str> = open
            .queue
            .entries()
            .iter()
            .filter(|e| e.state.contributes_overlay())
            .filter_map(|e| match &e.intent {
                Intent::AddTag { name } => Some(name.as_str()),
                _ => None,
            })
            .collect();
        for name in adding {
            add(open, &mut names, name);
        }
        Ok(ordered(names))
    }

    /// [`Self::account_tags`], as the tree a sidebar draws (#341): walked depth first, each
    /// tag followed by the tags nested beneath it, siblings in [`ordered`]'s order.
    ///
    /// **Nested by the separator the account's adapter declares**, never by one assumed here:
    /// an account whose tags are a flat set lists every tag at the top, whatever its name
    /// holds. A tag nested beneath a name no message carries brings that name with it, as a
    /// row that is there for the shape of the tree, so `Work/Clients` alone is still drawn
    /// beneath `Work`.
    ///
    /// # Errors
    /// There is no such account, or its store could not be read.
    pub fn account_tag_tree(&self, account: &str) -> Result<Vec<TagNode>, String> {
        let hierarchy = self
            .app()
            .accounts()
            .find(|(name, _)| *name == account)
            .map(|(_, open)| open.capabilities.tag_hierarchy)
            .ok_or_else(|| format!("no account `{account}`"))?;
        let mut root = Branch::default();
        for tag in self.account_tags(account)? {
            let mut at = &mut root;
            for segment in hierarchy.path(&tag.value) {
                let index = match at.children.iter().position(|(s, _)| s == segment) {
                    Some(index) => index,
                    None => {
                        at.children.push((segment.to_owned(), Branch::default()));
                        at.children.len() - 1
                    }
                };
                at = &mut at.children[index].1;
            }
            at.carried = true;
        }
        let separator = match hierarchy {
            TagHierarchy::Separated(c) => c.to_string(),
            TagHierarchy::Flat => String::new(),
        };
        let mut out = Vec::new();
        root.walk("", &separator, 0, &mut out);
        Ok(out)
    }
}

/// One level of the tag tree being built: the segments beneath it, and whether a message
/// carries the tag the path to it names.
#[derive(Default)]
struct Branch {
    children: Vec<(String, Branch)>,
    carried: bool,
}

impl Branch {
    fn walk(mut self, prefix: &str, separator: &str, depth: u32, out: &mut Vec<TagNode>) {
        self.children.sort_by(|(a, _), (b, _)| {
            a.to_lowercase()
                .cmp(&b.to_lowercase())
                .then_with(|| a.cmp(b))
        });
        for (segment, branch) in self.children {
            let value = if depth == 0 {
                segment.clone()
            } else {
                format!("{prefix}{separator}{segment}")
            };
            out.push(TagNode {
                name: sift_foundation::normalize::for_display(&segment)
                    .as_str()
                    .to_owned(),
                value: value.clone(),
                depth,
                carried: branch.carried,
            });
            branch.walk(&value, separator, depth + 1, out);
        }
    }
}

/// One row of an account's tag tree (#341).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagNode {
    /// The row's own segment of the name, as native chrome may draw it: normalized and
    /// isolated under NFR-54, like [`Tag::name`].
    pub name: String,
    /// The whole name, as a gesture and a tag's observation take it. Never drawn.
    pub value: String,
    /// How deep it sits: zero at the top. The parent is the nearest row before it one level up.
    pub depth: u32,
    /// Whether a message carries this tag. A row that is not carried is there only because a
    /// tag nested beneath it is, and holds no messages of its own.
    pub carried: bool,
}

/// One message's tags: what the store last heard from the provider, with the pending tag
/// intents applied over it in issue order.
fn carried(account: &OpenAccount, message: LocalId) -> Result<Vec<String>, String> {
    let mut stmt = account
        .store
        .store
        .prepare(
            "SELECT t.name FROM message_tag mt JOIN tag t ON t.id = mt.tag_id
             WHERE mt.message_id = ?1",
        )
        .map_err(|e| e.to_string())?;
    let mut names = stmt
        .query_map([message.to_bytes().to_vec()], |r| {
            r.get::<_, String>(0).map(|n| tag_value(&n).to_owned())
        })
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    for intent in account.queue.overlay().for_message(message) {
        match intent {
            Intent::AddTag { name } => add(account, &mut names, name),
            Intent::RemoveTag { name } => names.retain(|n| !is_one_tag(account, n, name)),
            _ => {}
        }
    }
    Ok(names)
}

/// Whether `a` and `b` are known to name one tag on `account`. Where it is not known they are
/// offered as two, because the person can tell which they mean.
fn is_one_tag(account: &OpenAccount, a: &str, b: &str) -> bool {
    same_tag(account, a, b) == Some(true)
}

/// Offer `name` too, unless a name already offered is the same tag. The one from the store
/// stands, being the provider's.
fn add(account: &OpenAccount, names: &mut Vec<String>, name: &str) {
    if !names.iter().any(|n| is_one_tag(account, n, name)) {
        names.push(name.to_owned());
    }
}

/// One tag a shell offers: what it shows, and what it hands back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag {
    /// The name as native chrome may draw it, normalized and isolated under NFR-54. A tag name
    /// is attacker-controlled: whoever can label a message chooses it.
    pub name: String,
    /// The name an `add-tag` or `remove-tag` gesture takes. Never drawn: it is the normalized
    /// name without the isolation, which would otherwise become part of a tag created from it.
    pub value: String,
}

impl Tag {
    /// The tags of an account's tree that a message carries, as [`Session::account_tags`] lists
    /// them. The tree is those tags nested, so the two are read once and cannot disagree.
    #[must_use]
    pub fn carried_in(tree: &[TagNode]) -> Vec<Self> {
        ordered(
            tree.iter()
                .filter(|node| node.carried)
                .map(|node| node.value.clone())
                .collect(),
        )
    }
}

/// Case-insensitive by value, then by the exact value so two spellings keep a stable order,
/// each exact value once, with the name each is drawn by.
fn ordered(mut values: Vec<String>) -> Vec<Tag> {
    values.sort_by(|a, b| {
        a.to_lowercase()
            .cmp(&b.to_lowercase())
            .then_with(|| a.cmp(b))
    });
    values.dedup();
    values
        .into_iter()
        .map(|value| Tag {
            name: sift_foundation::normalize::for_display(&value)
                .as_str()
                .to_owned(),
            value,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use sift_app::App;
    use sift_foundation::identity::LocalId;

    use super::Tag;
    use crate::Session;

    /// What a gesture would be handed, in the order a shell offers them.
    fn values(tags: Result<Vec<Tag>, String>) -> Vec<String> {
        tags.expect("tags").into_iter().map(|t| t.value).collect()
    }

    /// The name a tag is stored under, as ingest writes it: isolated for display.
    fn stored(name: &str) -> String {
        sift_foundation::normalize::for_display(name)
            .as_str()
            .to_owned()
    }

    /// One account, `a`, holding two messages: the first tagged `receipts` and `Travel`, the
    /// second `travel` and `Travel`, with a tag `orphan` no message carries.
    fn tagged() -> (Session, LocalId, LocalId) {
        let mut s = Session::new(App::new());
        s.app_mut().add_account("a", "rich").expect("account");
        let account = s.app_mut().account("a").expect("open");
        let first = LocalId::from_u128(1);
        let second = LocalId::from_u128(2);
        sift_app::insert_message(account, first, "first", 100).expect("insert");
        sift_app::insert_message(account, second, "second", 200).expect("insert");
        for name in ["receipts", "Travel", "travel", "orphan"] {
            account
                .store
                .store
                .execute("INSERT INTO tag (name) VALUES (?1)", [stored(name)])
                .expect("tag");
        }
        for (message, name) in [
            (first, "receipts"),
            (first, "Travel"),
            (second, "travel"),
            (second, "Travel"),
        ] {
            account
                .store
                .store
                .execute(
                    "INSERT INTO message_tag (message_id, tag_id)
                     SELECT ?1, id FROM tag WHERE name = ?2",
                    rusqlite::params![message.to_bytes().to_vec(), stored(name)],
                )
                .expect("message tag");
        }
        (s, first, second)
    }

    #[test]
    fn a_selection_offers_the_union_of_its_messages_tags_once_each() {
        let (mut s, first, second) = tagged();
        s.app_mut().selection = vec![first, second];
        assert_eq!(values(s.selection_tags()), ["receipts", "Travel", "travel"]);
        s.app_mut().selection = vec![second];
        assert_eq!(values(s.selection_tags()), ["Travel", "travel"]);
        s.app_mut().selection = Vec::new();
        assert!(values(s.selection_tags()).is_empty());
    }

    #[test]
    fn a_pending_removal_takes_the_tag_off_and_a_pending_addition_puts_one_on() {
        // D-51: the person's own gesture is what the offer reflects, before any round trip.
        let (mut s, first, _) = tagged();
        s.app_mut().selection = vec![first];
        s.invoke("message.remove-tag", Some("receipts"), false, 1)
            .expect("remove");
        s.invoke("message.add-tag", Some("Invoices"), false, 2)
            .expect("add");
        assert_eq!(values(s.selection_tags()), ["Invoices", "Travel"]);
        // The account offers the pending addition to add elsewhere. It still offers
        // `receipts`, which the store holds until the provider reports the removal.
        assert_eq!(
            values(s.account_tags("a")),
            ["Invoices", "receipts", "Travel", "travel"]
        );
    }

    #[test]
    fn a_pending_tag_in_another_case_is_the_tag_already_there_where_the_account_says_so() {
        // #476: offered as two, one of them would be a tag the server does not have.
        use sift_provider::capability::TagIdentity;
        for (identity, offered) in [
            (TagIdentity::CaseInsensitive, &["receipts", "Travel"][..]),
            (TagIdentity::Exact, &["Receipts", "receipts", "Travel"]),
        ] {
            let (mut s, first, _) = tagged();
            s.app_mut().selection = vec![first];
            let account = s.app_mut().account("a").expect("open");
            account.capabilities.tag_identity = identity;
            let name = "Receipts".to_owned();
            account
                .queue
                .enqueue(1, first, super::Intent::AddTag { name }, 1);
            assert_eq!(values(s.selection_tags()), offered);
            let of_account = values(s.account_tags("a"));
            assert_eq!(
                of_account.contains(&"Receipts".to_owned()),
                offered.len() == 3
            );

            let name = "RECEIPTS".to_owned();
            let account = s.app_mut().account("a").expect("open");
            account
                .queue
                .enqueue(2, first, super::Intent::RemoveTag { name }, 2);
            let left = values(s.selection_tags());
            assert_eq!(left.len(), if offered.len() == 3 { 3 } else { 1 });
        }
    }

    /// Give `message` each of `names`, as ingest would.
    fn tag(s: &mut Session, message: LocalId, names: &[&str]) {
        let account = s.app_mut().account("a").expect("open");
        for name in names {
            account
                .store
                .store
                .execute("INSERT INTO tag (name) VALUES (?1)", [stored(name)])
                .expect("tag");
            account
                .store
                .store
                .execute(
                    "INSERT INTO message_tag (message_id, tag_id)
                     SELECT ?1, id FROM tag WHERE name = ?2",
                    rusqlite::params![message.to_bytes().to_vec(), stored(name)],
                )
                .expect("message tag");
        }
    }

    #[test]
    fn the_tag_tree_nests_by_the_declared_separator_and_draws_missing_parents() {
        // #341. The fixture's account declares `/`: `Clients/Acme` sits beneath `Clients`,
        // which no message carries and is drawn for the shape of the tree. `Work.old` is one
        // tag, because `.` is not what this account nests by.
        let (mut s, first, _) = tagged();
        tag(&mut s, first, &["Clients/Acme", "Clients/beta", "Work.old"]);
        let tree: Vec<(String, u32, bool)> = s
            .account_tag_tree("a")
            .expect("tree")
            .into_iter()
            .map(|n| (n.value, n.depth, n.carried))
            .collect();
        let row = |v: &str, d, c| (v.to_owned(), d, c);
        assert_eq!(
            tree,
            [
                row("Clients", 0, false),
                row("Clients/Acme", 1, true),
                row("Clients/beta", 1, true),
                row("receipts", 0, true),
                row("Travel", 0, true),
                row("travel", 0, true),
                row("Work.old", 0, true),
            ]
        );
        // The drawn name is the row's own segment, isolated.
        let names: Vec<String> = s
            .account_tag_tree("a")
            .expect("tree")
            .into_iter()
            .map(|n| n.name)
            .collect();
        assert_eq!(names[1], stored("Acme"));
        assert!(s.account_tag_tree("nobody").is_err());

        // An account that declares no nesting draws every tag at the top, whole.
        s.app_mut()
            .account("a")
            .expect("open")
            .capabilities
            .tag_hierarchy = sift_provider::capability::TagHierarchy::Flat;
        let flat: Vec<(String, u32)> = s
            .account_tag_tree("a")
            .expect("tree")
            .into_iter()
            .map(|n| (n.value, n.depth))
            .collect();
        assert_eq!(flat[0], ("Clients/Acme".to_owned(), 0));
        assert!(flat.iter().all(|(_, depth)| *depth == 0));
        assert_eq!(flat.len(), 6);
    }

    #[test]
    fn a_rows_parent_is_the_nearest_row_before_it_one_level_up() {
        // #341. The macOS sidebar rebuilds the tree from depth alone (`tags(_:in:)`): it
        // takes a row's parent to be the nearest row before it one level up, and selects a
        // row by its whole value. Rebuild it that way here and every row must land beneath
        // the tag its value nests it in, at most one level below the row before it.
        let (mut s, first, _) = tagged();
        tag(
            &mut s,
            first,
            &["A/B/C", "A/D", "E/F/G", "/lead", "A/B/C/H"],
        );
        let tree = s.account_tag_tree("a").expect("tree");
        let mut path: Vec<&crate::TagNode> = Vec::new();
        for node in &tree {
            let depth = usize::try_from(node.depth).expect("depth");
            assert!(depth <= path.len(), "{} skips a level", node.value);
            path.truncate(depth);
            match path.last() {
                Some(parent) => assert_eq!(
                    node.value.rsplit_once('/').map(|(head, _)| head),
                    Some(parent.value.as_str()),
                    "{} drawn beneath {}",
                    node.value,
                    parent.value
                ),
                None => assert!(!node.value.contains('/') || node.value.starts_with('/')),
            }
            path.push(node);
        }
        let values: Vec<&str> = tree.iter().map(|n| n.value.as_str()).collect();
        for whole in ["A/B/C", "A/D", "E/F/G", "/lead", "A/B/C/H"] {
            assert!(
                values.contains(&whole),
                "{whole} is selectable by its value"
            );
        }
    }

    #[test]
    fn an_account_offers_only_the_tags_a_message_carries() {
        let (s, _, _) = tagged();
        assert_eq!(
            values(s.account_tags("a")),
            ["receipts", "Travel", "travel"]
        );
        assert!(s.account_tags("nobody").is_err());
    }

    #[test]
    fn the_tags_offered_are_the_trees_whether_or_not_it_nests() {
        // D-152: a shell is offered what the sidebar's tree was last read as, so the tree must
        // hold every tag, and none that is there only for its shape.
        let (mut s, first, _) = tagged();
        tag(
            &mut s,
            first,
            &["A/B/C", "a", "A.x", "/lead", "end/", "x//y"],
        );
        for hierarchy in [
            sift_provider::capability::TagHierarchy::Separated('/'),
            sift_provider::capability::TagHierarchy::Flat,
        ] {
            let open = s.app_mut().account("a").expect("open");
            open.capabilities.tag_hierarchy = hierarchy;
            let tree = s.account_tag_tree("a").expect("tree");
            assert_eq!(Tag::carried_in(&tree), s.account_tags("a").expect("tags"));
        }
    }
}
