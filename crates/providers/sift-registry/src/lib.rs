//! D-12's seam: the one place above the adapters where a provider is named.
//!
//! # Why this crate exists at all
//!
//! "Add a Gmail account" is a thing a person clicks, so *something* has to know that Gmail
//! exists. D-12 says that something may not be the application, the presentation layer or
//! the ABI, and `cargo xtask invariants` enforces it by banning the name outright in those
//! three layers.
//!
//! Until now the only place left was a **shell**, which is why `sift-harness` held the
//! assembled application: it is the one layer the rule does not reach. That was survivable
//! while the harness was the only shell. It stops being survivable the moment the macOS
//! shell needs the same application, because that shell is Swift and cannot construct a Rust
//! adapter — so the knowledge cannot live there either.
//!
//! The answer is to put it **below** everything that is banned from having it rather than
//! above. The providers layer is not covered by the rule, for the obvious reason that it is
//! where the adapters are. So the register lives here, the layers above resolve an opaque
//! [`ProviderKind`] through it, and nothing above the adapters ever matches on provider
//! identity.
//!
//! # What this is not
//!
//! It is **not** an adapter, and `cargo xtask arch` treats it accordingly: the isolation rule
//! that adapters may not see each other iterates the adapters themselves, and none of them
//! depends on this crate. The property that rule protects — *"an adapter's fitness is tested
//! by whether it compiles against the capability crate alone"* — is untouched.
//!
//! It also holds **no policy**. It answers "what can be added" and "build me one of those";
//! it decides nothing about when to sync, what to fetch, or how a failure is handled. Those
//! are the capability model's, and they are asked of the account after it exists.

pub mod corpus;

use sift_provider::erased::ErasedAdapter;
use sift_provider::oauth::OAuthProfile;

/// An adapter over a real socket, or the reason one could not be reached.
///
/// Never a credential problem: establishing the transport does not authenticate.
pub type Connected = Result<Box<dyn ErasedAdapter>, String>;

/// How an account authenticates.
///
/// The set is deliberately small: it is the shape of the *setup flow*, not a provider
/// taxonomy. Two providers needing the same flow are the same value here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Authentication {
    /// D-88's authorization-code flow with PKCE, returning through D-36's registered scheme.
    OAuth,
    /// A password the user supplies, held in the credential store like any other secret.
    Password,
}

/// A provider kind, as it is persisted and as it crosses the boundary.
///
/// A short stable string rather than an integer, because it is written into the account
/// registry on disk and a renumbering would silently repoint an account at another
/// provider. It is opaque above this crate: nothing may branch on its value, and the only
/// legitimate uses are to persist it, to display the descriptor it resolves to, and to hand
/// it back here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProviderKind(&'static str);

impl ProviderKind {
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        self.0
    }
}

impl core::fmt::Display for ProviderKind {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.0)
    }
}

/// What a shell needs to offer a provider in the add-account flow.
///
/// `display_key` is a **state identifier, not a name**. D-56 and D-68 keep Sift's own prose
/// out of every layer below the shell, and a provider's display name is Sift's prose: it is
/// the shell that renders and translates it.
pub struct Descriptor {
    pub kind: ProviderKind,
    pub display_key: &'static str,
    pub authentication: Authentication,
    /// Whether the flow must offer manual configuration — FR-3's first-class path.
    pub needs_manual_configuration: bool,
    /// The authorization endpoints, where this kind uses OAuth.
    profile: Option<fn() -> OAuthProfile>,
    /// Where a live adapter connects, and with what.
    live: Live,
    /// Build one over the recorded corpus instead — D-65.
    replay: fn() -> Box<dyn ErasedAdapter>,
}

/// Where a live adapter of one kind connects, and what it presents there.
///
/// Two shapes, matching [`Authentication`]: a provider with a fixed API host reached with a
/// bearer token, or a server the person names themselves and reaches with a user name and a
/// password. A kind is one or the other, so asking a kind for the wrong one is refused here
/// rather than guessed at.
#[derive(Clone, Copy)]
enum Live {
    /// A fixed API host and a bearer token.
    Bearer {
        api_host: &'static str,
        connect: fn(&str, &str) -> Connected,
    },
    /// A server address the person typed in, a user name and a password.
    Server {
        /// Read what the person typed as an address, and write it out in the one form an
        /// account records.
        address: fn(&str) -> Result<String, String>,
        connect: fn(&str, &str, &str) -> Connected,
    },
}

impl core::fmt::Debug for Descriptor {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Descriptor")
            .field("kind", &self.kind)
            .field("authentication", &self.authentication)
            .finish_non_exhaustive()
    }
}

impl Descriptor {
    /// The authorization profile, where this kind authorizes.
    #[must_use]
    pub fn profile(&self) -> Option<OAuthProfile> {
        self.profile.map(|f| f())
    }

    /// Reach the provider over the network, with a bearer token.
    ///
    /// # Errors
    /// The transport could not be established — a name that does not resolve, a TLS
    /// handshake that failed — or this kind is reached with a password rather than a token.
    /// Never a credential problem: this does not authenticate.
    pub fn connect(&self, access_token: &str) -> Connected {
        match self.live {
            Live::Bearer { api_host, connect } => connect(api_host, access_token),
            Live::Server { .. } => Err(format!(
                "{} is reached at a server address with a password, not with a token",
                self.kind
            )),
        }
    }

    /// The address an account of this kind records for what the person typed — FR-1's server
    /// address, normalised once so the same server is the same text.
    ///
    /// # Errors
    /// The text is not an address this kind can reach — for every kind that takes one, an
    /// HTTPS address with a host and at most a port — or this kind has a fixed host and
    /// takes no address at all.
    pub fn server_address(&self, typed: &str) -> Result<String, String> {
        match self.live {
            Live::Server { address, .. } => address(typed),
            Live::Bearer { .. } => Err(format!("{} takes no server address", self.kind)),
        }
    }

    /// Reach a server the person named, as `username` with `password`.
    ///
    /// `server` is what [`Self::server_address`] wrote out. **The transport may dial an address
    /// on the person's own machine or network**, because they typed this host themselves; no
    /// host a message names is ever reached through here. Nothing is sent until the adapter's
    /// first operation, so this neither authenticates nor touches the network.
    ///
    /// # Errors
    /// The address is not one this kind can reach, the platform's trust store cannot be
    /// consulted, or this kind is reached with a token rather than a password.
    pub fn connect_to_server(&self, server: &str, username: &str, password: &str) -> Connected {
        match self.live {
            Live::Server { connect, .. } => connect(server, username, password),
            Live::Bearer { .. } => Err(format!(
                "{} is reached with a token, not with a password",
                self.kind
            )),
        }
    }

    /// Reach the recorded corpus instead of a socket — D-65.
    ///
    /// `docs/build/verification.md` puts the fixture harness in P0 **before the adapters it
    /// tests**, because it is what makes a provider's behaviour assertable "against servers
    /// nobody has": a cursor outside the retained history window, a throttle, a message that
    /// vanishes between the delta and the fetch.
    #[must_use]
    pub fn replayed(&self) -> Box<dyn ErasedAdapter> {
        (self.replay)()
    }
}

/// Everything a user can add.
///
/// Three of the four adapters D-12 names; generic IMAP is not yet buildable and is absent
/// rather than listed-and-broken, which is the same rule the capability model applies to
/// affordances.
///
/// **Order is not meaning.** Nothing may treat a position here as a provider. The one place
/// order is read is an account the container recorded before a second kind existed, which can
/// only have been the first — and that is resolved by [`by_persisted`], here, rather than by a
/// caller indexing the slice.
pub static KINDS: &[Descriptor] = &[
    Descriptor {
        kind: ProviderKind("gmail"),
        display_key: "provider.gmail",
        authentication: Authentication::OAuth,
        needs_manual_configuration: false,
        profile: Some(sift_gmail::oauth::profile),
        live: Live::Bearer {
            api_host: sift_gmail::oauth::API_HOST,
            connect: connect_gmail,
        },
        replay: replay_gmail,
    },
    Descriptor {
        kind: ProviderKind("graph"),
        display_key: "provider.graph",
        authentication: Authentication::OAuth,
        needs_manual_configuration: false,
        profile: Some(sift_graph::oauth::profile),
        live: Live::Bearer {
            api_host: sift_graph::oauth::API_HOST,
            connect: connect_graph,
        },
        replay: replay_graph,
    },
    // FR-1's JMAP account: a server the person names, so no fixed host and no OAuth client. It
    // is last so the kinds before it keep their positions, which the legacy rule reads.
    Descriptor {
        kind: ProviderKind("jmap"),
        display_key: "provider.jmap",
        authentication: Authentication::Password,
        // The address is the person's to type: it is the only way a self-hosted server is
        // found, so the manual path is the flow rather than an alternative to it.
        needs_manual_configuration: true,
        profile: None,
        live: Live::Server {
            address: jmap_address,
            connect: connect_jmap,
        },
        replay: replay_jmap,
    },
];

/// The kind the container recorded for every real account before the kind itself was
/// recorded.
///
/// Until a second provider existed an account was persisted as *a provider*, not as which one,
/// and the only one there was is the first descriptor. A container written then is still
/// opened now, so the value is resolved rather than refused — refusing would turn every
/// existing account into one that cannot be reached, for a fact nobody lost.
pub const LEGACY_PROVIDER_KIND: &str = "provider";

fn connect_gmail(host: &str, access_token: &str) -> Connected {
    let api = sift_http::Https::to(host)?;
    Ok(Box::new(sift_gmail::Gmail::new(api, access_token)))
}

/// Unrecorded: boxed behind the adapter, nothing can read what the replay asked for, and a
/// record kept anyway grows with every request for the life of the account (#89).
fn replay_gmail() -> Box<dyn ErasedAdapter> {
    Box::new(sift_gmail::Gmail::new(
        corpus::gmail().unrecorded(),
        "a-fixture-token",
    ))
}

fn connect_graph(host: &str, access_token: &str) -> Connected {
    let api = sift_http::Https::to(host)?;
    Ok(Box::new(sift_graph::Graph::new(api, access_token)))
}

/// Unrecorded, for the reason [`replay_gmail`] gives.
fn replay_graph() -> Box<dyn ErasedAdapter> {
    Box::new(sift_graph::Graph::new(
        corpus::graph().unrecorded(),
        "a-fixture-token",
    ))
}

fn jmap_address(typed: &str) -> Result<String, String> {
    sift_jmap::Origin::parse(typed)
        .map(|origin| origin.to_string())
        .map_err(str::to_owned)
}

/// The origin is parsed again from what the account recorded, and it is the one place the
/// password may go: the transport is bound to it, and the adapter refuses anything that would
/// send the credential elsewhere.
fn connect_jmap(server: &str, username: &str, password: &str) -> Connected {
    let origin = sift_jmap::Origin::parse(server).map_err(str::to_owned)?;
    let api = sift_http::Https::to_named_server(&origin.host, origin.port)?;
    Ok(Box::new(sift_jmap::Jmap::new(
        api, origin, username, password,
    )))
}

/// Unrecorded, for the reason [`replay_gmail`] gives, and keyed on each request's body so a
/// recorded answer reaches only the request it was recorded for.
fn replay_jmap() -> Box<dyn ErasedAdapter> {
    jmap_over(corpus::jmap())
}

/// [`replay_gmail`] with one message carrying a user label until the delta (#312).
fn replay_gmail_tagged() -> Box<dyn ErasedAdapter> {
    Box::new(sift_gmail::Gmail::new(
        corpus::gmail_tagged().unrecorded(),
        "a-fixture-token",
    ))
}

/// [`replay_gmail`] answering every label change with 404 (#316).
fn replay_gmail_refusing() -> Box<dyn ErasedAdapter> {
    Box::new(sift_gmail::Gmail::new(
        corpus::gmail_refusing().unrecorded(),
        "a-fixture-token",
    ))
}

/// [`replay_gmail`] after the archived `m5` was deleted on the server (#130).
fn replay_gmail_vanished() -> Box<dyn ErasedAdapter> {
    Box::new(sift_gmail::Gmail::new(
        corpus::gmail_vanished().unrecorded(),
        "a-fixture-token",
    ))
}

/// [`replay_jmap`] whose server refuses the archive as `forbidden` (#316).
fn replay_jmap_refusing() -> Box<dyn ErasedAdapter> {
    jmap_over(corpus::jmap_refusing())
}

/// [`replay_jmap`] over the mailbox list with no `archive` and no `junk` role.
fn replay_jmap_without_roles() -> Box<dyn ErasedAdapter> {
    jmap_over(corpus::jmap_without_roles())
}

fn jmap_over(replay: sift_provider::transport::Replay) -> Box<dyn ErasedAdapter> {
    let origin = sift_jmap::Origin::parse("https://mail.example.test")
        .unwrap_or_else(|_| unreachable!("a fixed, valid origin"));
    Box::new(sift_jmap::Jmap::new(
        sift_jmap::wire::Keyed(replay.unrecorded()),
        origin,
        "someone@example.test",
        "a-fixture-password",
    ))
}

/// What builds an adapter over a recorded corpus.
type Replayer = fn() -> Box<dyn ErasedAdapter>;

/// Recorded corpora that are not a kind's own: an account of a registered kind in a shape no
/// single recording has, which a shell selects by this name in place of a kind's.
///
/// Each declares what its kind's live adapter would, because it *is* that adapter: only the
/// exchanges differ.
static VARIANTS: &[(&str, Replayer)] = &[
    ("jmap-without-roles", replay_jmap_without_roles),
    ("gmail-tagged", replay_gmail_tagged),
    ("gmail-refusing", replay_gmail_refusing),
    ("archived-hit-deleted", replay_gmail_vanished),
    ("jmap-refusing", replay_jmap_refusing),
    ("gmail-bulk", || replay_gmail_bulk(false)),
    ("gmail-bulk-throttled", || replay_gmail_bulk(true)),
    ("jmap-bulk", || replay_jmap_bulk(false)),
    ("jmap-bulk-throttled", || replay_jmap_bulk(true)),
];

/// An inbox of [`corpus::BULK`] messages on each alpha provider, for FR-17's bulk triage at a
/// size that takes several batches (#317); `throttled` answers the second write with a throttle.
fn replay_gmail_bulk(throttled: bool) -> Box<dyn ErasedAdapter> {
    Box::new(sift_gmail::Gmail::new(
        corpus::gmail_bulk(throttled).unrecorded(),
        "a-fixture-token",
    ))
}

/// [`replay_gmail_bulk`]'s JMAP form, over a server answering from what each call asks.
fn replay_jmap_bulk(throttled: bool) -> Box<dyn ErasedAdapter> {
    let origin = sift_jmap::Origin::parse("https://mail.example.test")
        .unwrap_or_else(|_| unreachable!("a fixed, valid origin"));
    Box::new(sift_jmap::Jmap::new(
        corpus::JmapBulk::new(throttled),
        origin,
        "someone@example.test",
        "a-fixture-password",
    ))
}

/// Every name [`replayed`] resolves: each kind's own corpus, then the variants.
pub fn corpora() -> impl Iterator<Item = &'static str> {
    KINDS
        .iter()
        .map(|d| d.kind.as_str())
        .chain(VARIANTS.iter().map(|(name, _)| *name))
}

/// An adapter over the recorded corpus `name` names — a kind's own, or a variant — D-65.
///
/// Returns `None` for a name this build has no corpus for.
#[must_use]
pub fn replayed(name: &str) -> Option<Box<dyn ErasedAdapter>> {
    by_id(name).map(Descriptor::replayed).or_else(|| {
        VARIANTS
            .iter()
            .find(|(variant, _)| *variant == name)
            .map(|(_, build)| build())
    })
}

/// Resolve a persisted kind.
///
/// Returns `None` for a kind this build does not have, which is what an account added by a
/// newer build and opened by an older one looks like. That is an account in a condition, not
/// a panic.
#[must_use]
pub fn by_id(id: &str) -> Option<&'static Descriptor> {
    KINDS.iter().find(|d| d.kind.0 == id)
}

/// Resolve the kind an account row records, including the one written before kinds were.
///
/// See [`LEGACY_PROVIDER_KIND`]. Every other value resolves exactly as [`by_id`] does.
#[must_use]
pub fn by_persisted(id: &str) -> Option<&'static Descriptor> {
    if id == LEGACY_PROVIDER_KIND {
        return KINDS.first();
    }
    by_id(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kind_resolves_to_itself() {
        for d in KINDS {
            assert_eq!(by_id(d.kind.as_str()).map(|r| r.kind), Some(d.kind));
        }
    }

    #[test]
    fn a_kind_this_build_does_not_have_is_none_rather_than_a_panic() {
        // An account added by a newer build and opened by an older one. D-32 refuses rather
        // than guesses everywhere else in the design; this is the same posture.
        assert!(by_id("a-provider-from-the-future").is_none());
        assert!(by_id("").is_none());
    }

    #[test]
    fn every_kind_that_authorizes_asks_for_nothing_that_can_send() {
        // D-88, checked at the register rather than only at the adapter, because this is the
        // list a user is offered and the scope set is permanent once consented to.
        for d in KINDS {
            if let Some(profile) = d.profile() {
                assert!(
                    !profile.authorizes_sending(),
                    "{} requests a scope that authorizes sending",
                    d.kind
                );
            }
        }
    }

    #[test]
    fn an_oauth_kind_has_a_profile_and_a_password_kind_does_not() {
        for d in KINDS {
            match d.authentication {
                Authentication::OAuth => assert!(d.profile().is_some(), "{}", d.kind),
                Authentication::Password => assert!(d.profile().is_none(), "{}", d.kind),
            }
        }
    }

    #[test]
    fn a_replayed_account_declares_what_the_live_one_would() {
        // The corpus exists to test the adapter, so it must not be a different adapter. If
        // these diverged, every fixture-driven assertion would be about a shape no real
        // account has.
        let d = by_id("gmail").expect("gmail is registered");
        let replayed = d.replayed();
        assert_eq!(replayed.capabilities(), &sift_gmail::capabilities());
        let d = by_id("graph").expect("graph is registered");
        assert_eq!(d.replayed().capabilities(), &sift_graph::capabilities());
        let d = by_id("jmap").expect("jmap is registered");
        assert_eq!(d.replayed().capabilities(), &sift_jmap::capabilities());
    }

    #[test]
    fn a_replayed_server_answers_session_discovery() {
        // FR-1's add flow discovers the session before saving an account; the replayed server
        // has to answer it for a replayed add to succeed.
        let jmap = by_id("jmap").expect("jmap is registered").replayed();
        assert_eq!(
            jmap.mailbox_address(),
            Ok(None),
            "the recorded session's user name is not an address"
        );
    }

    #[test]
    fn a_password_kind_takes_a_server_and_a_token_kind_does_not() {
        // FR-1: JMAP is added by server address, user name and password, with no OAuth client.
        let jmap = by_id("jmap").expect("jmap is registered");
        assert_eq!(jmap.authentication, Authentication::Password);
        assert!(jmap.profile().is_none());
        assert!(jmap.needs_manual_configuration);
        for d in KINDS {
            match d.authentication {
                Authentication::Password => {
                    assert!(d.server_address("mail.example.test").is_ok(), "{}", d.kind);
                    assert!(d.connect("a-token").is_err(), "{}", d.kind);
                }
                Authentication::OAuth => {
                    assert!(d.server_address("mail.example.test").is_err(), "{}", d.kind);
                    assert!(
                        d.connect_to_server("https://mail.example.test", "u", "p")
                            .is_err(),
                        "{}",
                        d.kind
                    );
                }
            }
        }
    }

    #[test]
    fn a_server_address_is_https_and_is_recorded_in_one_form() {
        // D-30 and the issue's settled decision: HTTPS only, and a plain `http` address is
        // refused rather than upgraded behind the person's back.
        let jmap = by_id("jmap").expect("jmap is registered");
        assert_eq!(
            jmap.server_address(" Mail.Example.Test/ "),
            Ok("https://mail.example.test".to_owned())
        );
        assert_eq!(
            jmap.server_address("https://mail.example.test:8443"),
            Ok("https://mail.example.test:8443".to_owned())
        );
        for refused in [
            "http://mail.example.test",
            "https://someone@mail.example.test",
            "https://mail.example.test/jmap",
            "",
        ] {
            assert!(jmap.server_address(refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn connecting_to_a_named_server_sends_nothing() {
        // Building the adapter neither authenticates nor dials: the first operation does, on
        // the worker, so adding the account never waits on the network.
        let jmap = by_id("jmap").expect("jmap is registered");
        let adapter = jmap
            .connect_to_server("https://192.168.1.10:8443", "someone", "a-password")
            .expect("built");
        assert_eq!(adapter.capabilities(), &sift_jmap::capabilities());
        assert_eq!(adapter.wire_bytes(), (0, 0));
    }

    #[test]
    fn two_kinds_authorize_against_their_own_endpoints() {
        // The token endpoint is what a refresh is sent to. Two kinds sharing one would send
        // one provider's refresh token to the other.
        let gmail = by_id("gmail")
            .and_then(Descriptor::profile)
            .expect("profile");
        let graph = by_id("graph")
            .and_then(Descriptor::profile)
            .expect("profile");
        assert_ne!(gmail.token, graph.token);
        assert_ne!(gmail.authorize, graph.authorize);
    }

    #[test]
    fn every_kind_is_distinct_and_so_is_every_display_key() {
        for (i, a) in KINDS.iter().enumerate() {
            for b in &KINDS[i + 1..] {
                assert_ne!(a.kind, b.kind);
                assert_ne!(a.display_key, b.display_key);
            }
        }
    }

    #[test]
    fn an_account_recorded_before_kinds_were_resolves_to_the_first() {
        assert_eq!(
            by_persisted(LEGACY_PROVIDER_KIND).map(|d| d.kind),
            KINDS.first().map(|d| d.kind)
        );
        assert!(
            by_id(LEGACY_PROVIDER_KIND).is_none(),
            "not a kind of its own"
        );
        assert_eq!(
            by_persisted("graph").map(|d| d.kind.as_str()),
            Some("graph")
        );
        assert!(by_persisted("a-provider-from-the-future").is_none());
    }

    #[test]
    fn every_corpus_name_resolves_and_a_variant_declares_its_kind() {
        for name in corpora() {
            assert!(replayed(name).is_some(), "{name}");
        }
        assert!(replayed("a-corpus-from-the-future").is_none());
        let variant = replayed("jmap-without-roles").expect("a variant");
        assert_eq!(variant.capabilities(), &sift_jmap::capabilities());
    }

    #[test]
    fn a_replayed_jmap_account_walks_its_inbox_and_writes() {
        use sift_provider::adapter::{
            MutationOutcome, Operation, RemoteMessageId, SpecialUse, WireMutation,
        };
        let adapter = replayed("jmap").expect("jmap");
        let folders = adapter.enumerate_folders().expect("folders");
        let role = |use_: SpecialUse| folders.iter().find(|f| f.special_use == Some(use_));
        for use_ in [
            SpecialUse::Inbox,
            SpecialUse::Archive,
            SpecialUse::Trash,
            SpecialUse::Spam,
        ] {
            assert!(role(use_).is_some(), "{use_:?}");
        }
        let inbox = role(SpecialUse::Inbox).expect("an inbox").id.clone();
        let walk = adapter.delta(&inbox, None).expect("the walk");
        assert_eq!(walk.changes.len(), 3);
        let delta = adapter.delta(&inbox, Some(&walk.next)).expect("the delta");
        assert!(!delta.changes.is_empty());
        let quiet = adapter.delta(&inbox, Some(&delta.next)).expect("quiet");
        assert!(quiet.changes.is_empty());
        let archive = WireMutation {
            message: RemoteMessageId("uaaaaaf".into()),
            intent_id: 1,
            operation: Operation::Archive,
        };
        assert_eq!(
            adapter.apply(&[archive]).expect("a set"),
            [MutationOutcome::Applied]
        );
    }

    #[test]
    fn the_jmap_variant_has_no_archive_and_no_junk_role() {
        use sift_provider::adapter::SpecialUse;
        let adapter = replayed("jmap-without-roles").expect("the variant");
        let folders = adapter.enumerate_folders().expect("folders");
        let uses: Vec<_> = folders.iter().filter_map(|f| f.special_use).collect();
        assert!(uses.contains(&SpecialUse::Inbox), "{uses:?}");
        assert!(uses.contains(&SpecialUse::Trash), "{uses:?}");
        assert!(!uses.contains(&SpecialUse::Archive), "{uses:?}");
        assert!(!uses.contains(&SpecialUse::Spam), "{uses:?}");
        // The folders themselves are still there, by name.
        assert_eq!(folders.len(), 7);
        // #330: and the account declares that it has nowhere to archive to.
        assert!(!adapter.capabilities().offers_archive());
    }

    #[test]
    fn a_replayed_graph_account_walks_its_folders_and_its_inbox() {
        // The recorded corpus is what a shell with no network is handed, so it has to answer
        // the whole of what adding an account asks, in the order it asks it.
        use sift_provider::adapter::{RemoteFolderId, SpecialUse};
        let adapter = by_id("graph").expect("graph").replayed();
        let folders = adapter.enumerate_folders().expect("folders");
        let inbox = folders
            .iter()
            .find(|f| f.special_use == Some(SpecialUse::Inbox))
            .expect("an inbox");
        assert_eq!(inbox.id, RemoteFolderId("AAMk-inbox".into()));
        let first = adapter.delta(&inbox.id, None).expect("page one");
        assert!(first.more);
        let second = adapter
            .delta(&inbox.id, Some(&first.next))
            .expect("page two");
        assert!(!second.more);
        let quiet = adapter.delta(&inbox.id, Some(&second.next)).expect("live");
        assert!(quiet.changes.is_empty());
    }
}
