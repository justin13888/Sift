//! Fetching: a body and a raw source from a provider, and the resources the body view asks for.

use super::*;

impl App {
    /// Answer one resource load from the body view.
    ///
    /// The address is validated against the **live** token. A fabricated one resolves to
    /// nothing, which is what makes D-28's addressing a boundary rather than a naming scheme.
    ///
    /// Answered under the authority the application holds: the bundled lists while a window
    /// is open at L0, and **absent** otherwise — no window, or a shed tier. D-10 makes an
    /// absent authority **deny** rather than fall through, so in that state every remote
    /// fetch is refused and the reader says so. A blocker that failed open would be worse
    /// than no blocker, because the product would claim a protection it was not providing.
    pub fn resolve_resource(&mut self, url: &str, transferred: Option<u64>) -> Answer {
        self.reconcile_filter_engine();
        self.resources_under_tier();
        let request = sift_broker::broker::Request {
            url: url.to_owned(),
            transferred_length: transferred,
        };
        self.resources.answer(
            &request,
            &self.filter,
            &sift_block::origin::Infrastructure::default(),
        )
    }

    /// Answer one resource load and, where the answer is the bytes, grant the fetch.
    ///
    /// **The same decision as [`App::resolve_resource`]**, taken under the same authority
    /// and tier. The grant is all that leaves: the fetch it permits is [`fetch_resource`]'s,
    /// and runs with nothing of the application's held — D-91 keeps blocking work off the
    /// thread the engine asked on, and #114 keeps the session off a network round trip.
    ///
    /// # Errors
    /// The blocked or unavailable answer the request gets instead.
    pub fn grant_resource(&mut self, url: &str) -> Result<Grant, Answer> {
        self.reconcile_filter_engine();
        self.resources_under_tier();
        let grant = self.resources.grant(
            &sift_broker::broker::Request {
                url: url.to_owned(),
                transferred_length: None,
            },
            &self.filter,
            &sift_block::origin::Infrastructure::default(),
        )?;
        self.delay_images(url);
        Ok(grant)
    }

    /// Put the broker under the tier last recorded, so a fetch and the count a reader is shown
    /// are both decided by the network the reader is actually on — and under each document's
    /// account pause, which server search also checks and the tier does not carry (D-95).
    pub(crate) fn resources_under_tier(&mut self) {
        self.resources.tier_permits_fetch = fetches_on_demand(self.network);
        self.resources.tier_permits_prefetch = self.network.prefetch();
        let paused: std::collections::BTreeSet<String> = self
            .document_owners
            .values()
            .filter(|owner| self.is_paused(owner))
            .cloned()
            .collect();
        self.hold_paused_documents(|owner| paused.contains(owner));
    }

    /// Hold every live document whose account `paused` names, release the rest, and forget
    /// the tokens the broker no longer holds.
    pub(crate) fn hold_paused_documents(&mut self, paused: impl Fn(&str) -> bool) {
        let resources = &mut self.resources;
        self.document_owners
            .retain(|token, owner| resources.hold(token, paused(owner)));
        let live = &self.document_owners;
        self.structures.retain(|token, _| live.contains_key(token));
        self.unverified.retain(|token, _| live.contains_key(token));
        self.forget_dead_releases();
    }
}

/// Whether a tier permits a fetch a person asked for — an allowed image in the message they
/// are reading.
///
/// **The on-demand rule `network-conditions.md` states for server-side search**, and for the
/// same reason: one bounded request a person asked for, which NFR-31 excludes from Minimal's
/// steady-state figure as it excludes opening a message. Not while paused, which stops
/// fetching; not behind a captive portal, whose one reattempt is the account's; not with no
/// path, where NFR-38 allows zero attempts. Prefetch is a different question and NFR-32
/// answers it separately.
pub(crate) const fn fetches_on_demand(tier: sift_net::tier::Tier) -> bool {
    tier.permits_server_search()
}

/// A fetch the broker granted, validated and on its way to the body view.
pub type ResourceStream = sift_broker::stream::Stream;

/// Where a message's body is asked for: its account, by label and by identity, its remote
/// identifier, and whether what an open needs of its headers — FR-28's verdict and FR-42's
/// destination — is to be read with it.
#[derive(Debug, Clone)]
pub(crate) struct BodyTarget {
    pub(crate) account: sift_foundation::identity::AccountId,
    pub(crate) owner: String,
    pub(crate) remote: sift_provider::adapter::RemoteMessageId,
    pub(crate) headers: bool,
}

/// What a body fetch brought back, before it is rendered.
pub(crate) struct Fetched {
    pub(crate) body: crate::body::Body,
    /// What the headers said, where they were asked for and answered.
    pub(crate) headers: Option<sift_provider::adapter::OpenedHeaders>,
    /// Whether the body cache answered rather than a provider.
    pub(crate) cached: bool,
    /// The parts the open chose, with their bytes — what NFR-14's cache keeps. `None` keeps
    /// nothing: the cache answered, or the invitation's read failed in a way the next open may
    /// not repeat, and a body kept without it would hide the event for as long as it was held.
    pub(crate) kept: Option<Vec<(String, Vec<u8>)>>,
}

/// L-36's refusal, in the reader's terms.
pub(super) fn source_too_large() -> String {
    format!(
        "this message's source is larger than the {} MB the raw view shows",
        L36_RAW_SOURCE_BYTES / (1024 * 1024)
    )
}

/// The provider half of an open: the structure, then the chosen part — with FR-45's event
/// where there is one, and FR-28's verdict where `target` says it is still to be read.
/// **Nothing of the application is held**: this is the round trip D-122 keeps off the hold,
/// made with an adapter the caller has lent or has in hand.
///
/// # Errors
/// The provider failed — throttled, which is its own answer, or otherwise — or the message
/// carries no renderable part.
pub(crate) fn fetch_body(
    adapter: &dyn sift_provider::erased::ErasedAdapter,
    target: &BodyTarget,
) -> Result<Fetched, crate::body::Failure> {
    use crate::body::Failure;
    let parts = adapter
        .structure(&target.remote)
        .map_err(|e| Failure::of(&e))?;
    fetch_body_of(adapter, target, parts)
}

/// [`fetch_body`] once the message's structure has been answered.
///
/// # Errors
/// As [`fetch_body`].
pub(crate) fn fetch_body_of(
    adapter: &dyn sift_provider::erased::ErasedAdapter,
    target: &BodyTarget,
    parts: Vec<sift_mime::select::PartDescriptor>,
) -> Result<Fetched, crate::body::Failure> {
    use crate::body::Failure;
    // The part fetch's own failure is a sentence to `select_or_seal`, which has its own
    // fallbacks; a throttle among them is remembered so the answer can say so.
    let mut throttled = None;
    let mut kept = Vec::new();
    let chosen = select_or_seal(&parts, |part| {
        let bytes = adapter.fetch_part(&target.remote, part).map_err(|e| {
            if let Failure::Throttled { .. } = Failure::of(&e) {
                throttled = Some(Failure::of(&e));
            }
            e.to_string()
        })?;
        kept.push((part.to_owned(), bytes.clone()));
        Ok(bytes)
    });
    let (selected, sealed) = match chosen {
        Ok(chosen) => chosen,
        Err(why) => return Err(throttled.unwrap_or(Failure::Failed(why))),
    };
    // A sealed message's parts are not read for an event: Sift says it cannot read it.
    let event = match sealed {
        Some(_) => Ok(None),
        None => invitation::read(adapter, &target.remote, &parts),
    };
    let keep = !matches!(&event, Err(e) if invitation::passing(e.failure));
    let invitation = match event {
        Ok(None) if nothing_but_an_event(&parts, sealed) => {
            return Err(Failure::Failed(NOTHING_TO_RENDER.to_owned()));
        }
        Err(e) if nothing_but_an_event(&parts, sealed) => return Err(Failure::of(&e)),
        // A failed read withholds nothing: the body is the message.
        event => event.ok().flatten(),
    };
    let headers = if target.headers {
        adapter.opened_headers(&target.remote).ok()
    } else {
        None
    };
    Ok(Fetched {
        body: crate::body::Body {
            parts,
            selected,
            sealed,
            invitation,
        },
        headers,
        cached: false,
        kept: keep.then_some(kept),
    })
}

/// The provider half of FR-9's raw view, with L-36's second check — the transferred length,
/// whatever the adapter checked, because the bound is this layer's to keep.
///
/// # Errors
/// The provider failed or offers no whole-message form, or the source is past L-36.
pub(crate) fn fetch_source(
    adapter: &dyn sift_provider::erased::ErasedAdapter,
    remote: &sift_provider::adapter::RemoteMessageId,
) -> Result<String, crate::body::Failure> {
    let source = adapter
        .fetch_source(remote)
        .map_err(|e| crate::body::Failure::of(&e))?;
    source_text(source)
}

/// What a provider answered [`fetch_source`] with, as the raw view shows it.
///
/// # Errors
/// The provider offers no whole-message form, or the source is past L-36.
pub(crate) fn source_text(source: Option<Vec<u8>>) -> Result<String, crate::body::Failure> {
    use crate::body::Failure;
    let bytes = source.ok_or_else(|| {
        Failure::Failed("this account's provider offers no message source to show".to_owned())
    })?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > L36_RAW_SOURCE_BYTES {
        return Err(Failure::Failed(source_too_large()));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Fetch what a grant allows, and validate it before a byte is handed over.
///
/// **Blocking**, and called with nothing held: the slot wait, the connection, and the header
/// all happen here, so the caller runs it off the engine's thread and outside the session.
/// The deadline starts once D-134's delay, where there is one, is over — which it waits for
/// here too.
///
/// `route` is [`App::image_route`]'s, taken with the grant and read once the waiting is over:
/// directly, or through the proxy the person has set by then and no other way (D-135).
///
/// # Errors
/// The blocked or unavailable answer the request gets instead of the bytes.
pub fn fetch_resource(grant: Grant, route: ImageRoute) -> Result<ResourceStream, Answer> {
    sift_broker::stream::open(grant, &mut Web(route), sift_broker::stream::LOAD_DEADLINE)
}

/// The broker's outward edge, over the one transport Sift has — D-59's trait, implemented at
/// the layer that may reach the network.
///
/// **What leaves is the address and nothing that identifies the reader**: no cookie, no
/// referrer, no header naming Sift or its version. The user agent is the generic token some
/// image hosts refuse to answer without, and the same for every installation.
#[derive(Debug)]
struct Web(ImageRoute);

impl sift_broker::stream::Fetch for Web {
    type Source = Remote;

    fn open(&mut self, url: &str) -> Result<Remote, Unavailable> {
        let streamed = self.0.ask(url)?;
        // Only the resource itself. A redirect names an address no check above has seen, and
        // following it would be a fetch the broker never decided.
        if streamed.head().status != 200 {
            return Err(Unavailable::NotFetchable);
        }
        let declared = streamed
            .head()
            .get("content-length")
            .and_then(|v| v.trim().parse().ok());
        Ok(Remote { streamed, declared })
    }
}

/// One remote resource's body, as the transport reads it.
#[derive(Debug)]
pub struct Remote {
    streamed: sift_http::Streamed,
    declared: Option<u64>,
}

impl sift_broker::stream::Source for Remote {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, Unavailable> {
        std::io::Read::read(&mut self.streamed, buf).map_err(|_| Unavailable::NotFetchable)
    }

    fn declared_length(&self) -> Option<u64> {
        self.declared
    }
}

/// The headers a remote fetch carries beyond the transport's own framing (`host`,
/// `accept-encoding: identity`, `connection`), and nothing else (#286).
///
/// The same for every installation and every reader: no `accept-language`, which would name
/// the reader's locale; no client hints; no cookie; no referrer; nothing naming Sift.
pub(super) fn remote_headers() -> [(String, String); 2] {
    [
        (
            "accept".to_owned(),
            "image/png,image/gif,image/jpeg,image/webp".to_owned(),
        ),
        ("user-agent".to_owned(), "Mozilla/5.0".to_owned()),
    ]
}

/// The host and request target an allowed resource is fetched from: [`remote_target`] of the
/// address with the bundled lists' tracking parameters removed (#286).
///
/// The broker decided on the address the sender wrote; this only takes away what that
/// decision allowed, so a rule that matched on a parameter has already refused the fetch.
pub(super) fn fetched_target(url: &str) -> Option<(String, String)> {
    remote_target(&sift_block::link::strip_parameters(
        url,
        sift_block::link::bundled_removals(),
    ))
}

/// The host and request target a position's address is fetched from, or `None` where it is
/// not one Sift will fetch.
///
/// **HTTPS only, on its own port.** A plain `http:` address is fetched over TLS at the same
/// host and path — the upgrade a browser's HTTPS-only mode makes — because a cleartext fetch
/// would disclose the reader to every network between them and the sender, and fails rather
/// than falling back. An explicit port other than the scheme's own, credentials in the
/// address, an address literal, and a local name are refused: each reaches something on the
/// reader's own network rather than a sender's image host.
///
/// The target is written into a request line, so every byte of it is either printable ASCII
/// or percent-encoded, and a control character refuses the whole address rather than being
/// encoded into one the server will decode.
pub(super) fn remote_target(url: &str) -> Option<(String, String)> {
    let (scheme, rest) = url.split_once("://")?;
    let default_port = match scheme.to_ascii_lowercase().as_str() {
        "https" => "443",
        "http" => "80",
        _ => return None,
    };
    let rest = rest.split('#').next().unwrap_or("");
    let split = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(split);
    if authority.contains('@') || authority.starts_with('[') {
        return None;
    }
    let host = match authority.split_once(':') {
        Some((host, port)) if port == default_port || port.is_empty() => host,
        Some(_) => return None,
        None => authority,
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let local = host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host.ends_with(".internal");
    let literal = host.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    let well_formed = !host.is_empty()
        && host.contains('.')
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    if local || literal || !well_formed {
        return None;
    }

    let mut target = String::with_capacity(path.len() + 1);
    if !path.starts_with('/') {
        target.push('/');
    }
    for b in path.bytes() {
        match b {
            0x00..=0x1f | 0x7f => return None,
            b' ' | 0x80..=0xff | b'"' | b'<' | b'>' | b'\\' | b'^' | b'`' | b'{' | b'|' | b'}' => {
                target.push_str(&format!("%{b:02X}"))
            }
            _ => target.push(char::from(b)),
        }
    }
    Some((host, target))
}

/// Whether `account` declares FR-28's per-message read — asked of the adapter it holds where
/// it holds one, because that is the declaration the read would go to, and of the capabilities
/// it was opened with while a job has the adapter out.
pub(super) fn declares_verdict_read(account: &crate::OpenAccount) -> bool {
    account
        .adapter
        .as_ref()
        .map_or(&account.capabilities, |adapter| adapter.capabilities())
        .reads_verdict_per_message()
}

/// D-11's priority order over one message's stored FR-28 row.
///
/// - **Priority 1:** a passing signature's domain, as stored.
/// - **Priority 2:** the sender-policy check passed **and** aligned with the `From` domain.
///   FR-28 stores the policy and alignment outcomes but not the envelope sender's domain, and
///   alignment is what says the `From` domain stands for it; a pass that did not align
///   attests a domain this row cannot name, so it attests nothing here.
/// - **Priority 3 is not taken**, as `sender-origin.md` records: an unauthenticated `From`
///   domain cannot carry FR-8's allowance nor open D-37, so its only effect would be to make a
///   forgeable domain first-party to the content blocker. A row that attests nothing, like no
///   row at all, is null — the strictest answer.
///
/// No row, an unreadable one, or a domain that is blank is null.
pub(super) fn stored_origin(
    account: &crate::OpenAccount,
    id: LocalId,
) -> sift_block::origin::Origin {
    use sift_block::origin::{Authentication, Origin};
    let row = account.store.store.query_row(
        "SELECT a.signing_domain, a.sender_policy_pass, a.alignment_pass, m.sender
         FROM authentication_result a JOIN message m ON m.id = a.message_id
         WHERE a.message_id = ?1",
        rusqlite::params![id.to_bytes().to_vec()],
        |r| {
            Ok((
                r.get::<_, Option<String>>(0)?,
                r.get::<_, Option<i64>>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, String>(3)?,
            ))
        },
    );
    let Ok((signing, policy, aligned, sender)) = row else {
        return Origin::Null;
    };
    let domain = |d: &str| {
        let d = d.trim().trim_end_matches('.').to_ascii_lowercase();
        (!d.is_empty()).then_some(d)
    };
    let aligned_policy = policy == Some(1) && aligned == Some(1);
    let envelope_domain = aligned_policy
        .then(|| sift_provider::rfc5322::address_of(&sender))
        .flatten()
        .and_then(|address| address.split_once('@').and_then(|(_, d)| domain(d)));
    Origin::derive(&Authentication {
        signing_domain: signing.as_deref().and_then(domain),
        sender_policy_passed: envelope_domain.is_some(),
        envelope_domain,
        from_domain: None,
    })
}

/// Write a message's body text and attachment filenames into its index entry — D-81's
/// first-fetch half.
///
/// Into the entry the message row already has: envelope fields arrived with the row at ingest,
/// and this adds what only a fetch can supply. Written in the index's normalization form, the
/// same one NFR-54 applies, so the text the index holds is the text it tokenized. Nothing is
/// written where the entry already holds exactly this, so reopening a message costs no write.
///
/// `has_attachments` is what the fetched structure says, and is recorded on the message row so
/// FR-20's `has:attachment` answers for an opened message on every account — including one
/// whose envelope does not say (#288).
///
/// Public for one caller outside this crate: the scale corpus, which stands for the share of a
/// mailbox that has been opened by writing its bodies through this same function, so NFR-5's
/// benchmark searches an index this crate wrote rather than one a generator imitated (#296).
///
/// # Errors
/// The store refused.
pub fn index_body(
    account: &crate::OpenAccount,
    id: LocalId,
    text: &str,
    attachments: &[&str],
    has_attachments: bool,
) -> Result<usize, String> {
    let body = sift_foundation::normalize::for_index(text);
    let names = sift_foundation::normalize::for_index(&attachments.join("\n"));
    let store = &account.store.store;
    let key = id.to_bytes().to_vec();
    let presence = store
        .execute(
            "UPDATE message SET has_attachments = ?2 WHERE id = ?1 AND has_attachments IS NOT ?2",
            rusqlite::params![key, has_attachments],
        )
        .map_err(|e| e.to_string())?;
    // Through the store, which also carries it into a rebuild under way (#339).
    let text =
        sift_store::text::write_body(store, &key, &body, &names).map_err(|e| e.to_string())?;
    Ok(presence + text)
}
