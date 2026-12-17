//! Opening a message body, and answering the body view's resource loads.
//!
//! # Why the broker outlives the render
//!
//! The pipeline's fifth stage binds every fetching position to a capability token and hands
//! back HTML addressed under it. The body view then *asks* for those resources, one at a
//! time, after the HTML has been handed over — so a broker created for the render and dropped
//! at the end of it would answer nothing, and every image in every message would fail.
//!
//! So the broker lives with the application, and a document's token is revoked when the view
//! navigates away from it. That is D-90's rule rather than a convenience: the view outlives
//! the messages it renders, so binding the token to the view would let one token serve two
//! messages and falsify the property D-28 rests on — that two messages share no address
//! space.

use sift_broker::broker::{Answer, Grant, Reason, Unavailable};
use sift_foundation::identity::LocalId;
use sift_foundation::limits::L36_RAW_SOURCE_BYTES;
use sift_mime::select::PartDescriptor;
/// D-39's state, as a shell's boundary reads it off a [`Document`].
pub use sift_mime::select::{Scheme, Sealed, Wrapper};

use crate::App;

mod fetch;
mod link;

pub(crate) use fetch::{BodyTarget, Fetched, fetch_body, fetch_source, fetches_on_demand};
pub use fetch::{Remote, ResourceStream, fetch_resource, index_body};
use fetch::{declares_verdict_read, source_too_large, stored_origin};
use link::{describe, unsubscribe_among};

/// A rendered message body, and everything a reader needs to draw its chrome.
///
/// The counts are here rather than in the document because the blocked-content chrome is
/// **native and never in the document**: a control inside the body is one a sender can
/// counterfeit, and a count a sender could write is not a count.
#[derive(Debug, Clone)]
pub struct Document {
    /// Post-sanitization HTML. A raw provider payload never reaches a shell.
    pub html: String,
    /// FR-9's plain-text view: the text a reader sees, read back from the **sanitized** tree
    /// with a line break wherever a block begins or ends.
    ///
    /// The same text D-81 indexes, so the view and the search agree on what the message says.
    /// For a `text/plain` part it is that part verbatim, because the pipeline escapes plain
    /// text into one `pre` block rather than parsing it. It is inert: a shell draws it as text
    /// and never hands it to the body view, so it carries no markup to interpret. Empty where
    /// the message is sealed.
    pub text: String,
    /// D-28's per-document capability token. Unguessable, and revoked at navigation.
    pub token: String,
    /// Every position in the document that would fetch something, refused or not.
    ///
    /// Carried beside the refusals rather than inferred from them, because "three images, all
    /// three withheld" and "three images, one withheld" are different sentences and only the
    /// pair distinguishes them. FR-33's debug view is a view of this.
    pub fetching_positions: usize,
    /// How many of those were refused. `withheld.len()`, kept because a count is what the
    /// chrome leads with and a shell should not have to compute one.
    pub blocked: usize,
    /// Each refusal, with the rule that caused it. The disclosure behind the count.
    pub withheld: Vec<Withheld>,
    /// Whether "always load from this sender" has anything to key a durable allowance on.
    ///
    /// True exactly where FR-28's stored results attest the sender (D-11's first or second
    /// priority). False otherwise — a null origin has nothing to key on, and an unauthenticated
    /// `From` domain has something forgeable. The control is **absent** rather than disabled in
    /// that case, because an allowance keyed on nothing would apply to everyone.
    pub may_always_allow: bool,
    /// FR-28's verdict is being read in the background (#269): the body opened from NFR-14's
    /// cache before its verdict was stored, so it was drawn under a null origin and a lookup
    /// is queued behind whoever has the account.
    ///
    /// A shell that wants to know what the verdict changes asks with
    /// [`crate::body::Kind::Verdict`]; the answer says whether the sender can now carry a
    /// durable allowance, and whether the body should be opened again because the verdict
    /// permits content this document withheld. Nothing else about the document changes.
    pub verifying: bool,
    /// Links, as the confirmation sheet must show them.
    pub links: Vec<Link>,
    /// FR-42's destination, where the message declares one.
    ///
    /// Surfaced under the same display rules as any other link, and **never requested**: the
    /// historical form is a message, which the no-send constraint forbids outright, and the
    /// modern form is an HTTP request carrying a per-recipient token — which is precisely what
    /// FR-29 treats as evidence that a resource is tracking the reader.
    pub unsubscribe: Option<Link>,
    /// Which stages ran. FR-33's debug view is a view of this.
    pub stages: Vec<String>,
    /// D-39's state: the message's content is sealed, and Sift cannot read it.
    ///
    /// Where this is present `html` holds nothing of the message, and the reader shows the
    /// state in its place — **in its own words**, because the state crosses the boundary as an
    /// identifier and a scheme (D-56). The raw source and the attachment list are unaffected:
    /// both are read by message, not through this document.
    pub sealed: Option<sift_mime::select::Sealed>,
}

/// Stage 2, or D-39's state where the message is sealed.
///
/// `fetch` reads one part's bytes. It is called for the body chosen, for the S/MIME part whose
/// wrapper must be told apart, or — only where a sealed part sits beside a body described with
/// no size — for that body and then the S/MIME part. Never for anything else.
///
/// A sealed message is handed to the pipeline as an empty plain-text body rather than refused,
/// so it still gets a document and a token: the reader's lifetime is the same for every
/// message, and nothing of the ciphertext is rendered as text, which D-39 rejects.
pub(crate) fn select_or_seal(
    parts: &[sift_mime::select::PartDescriptor],
    mut fetch: impl FnMut(&str) -> Result<Vec<u8>, String>,
) -> Result<(sift_pipeline::Selected, Option<sift_mime::select::Sealed>), String> {
    use sift_mime::select::{Scheme, Sealed, Wrapper};
    let empty = |reason: &str| sift_pipeline::Selected {
        html: None,
        text: Some(String::new()),
        reason: Some(reason.to_owned()),
    };
    let seal = |fetch: &mut dyn FnMut(&str) -> Result<Vec<u8>, String>,
                part: &sift_mime::select::PartDescriptor,
                scheme: Scheme| {
        let wrapper = match scheme {
            // Unread means encrypted — `pkcs7_wrapper`'s own rule for bytes it cannot place.
            // A part that cannot be fetched (L-13, a transport failure) is still the message's
            // sealed content, and D-39's state says more than "could not be displayed".
            Scheme::Smime => fetch(&part.id).map_or(Wrapper::Encrypted, |bytes| {
                sift_mime::select::pkcs7_wrapper(&bytes)
            }),
            Scheme::OpenPgp => Wrapper::Encrypted,
        };
        (empty("Sealed"), Some(Sealed { scheme, wrapper }))
    };
    let candidate = sift_mime::select::sealed_part(parts);
    // A body described with no size is one a provider offers whatever the message holds;
    // beside a sealed candidate, whether it is empty decides, and only reading it says.
    let unsized_body = parts.iter().any(|p| p.is_body() && p.size == 0);
    if let Some((part, scheme)) = candidate
        && !unsized_body
    {
        return Ok(seal(&mut fetch, part, scheme));
    }

    // Stage 2: HTML preferred, plain text as the fallback, and plain text where the HTML
    // exceeds L-1 — which rejects rather than truncating.
    let chosen =
        sift_mime::select::choose(parts).ok_or("this message carries no renderable part")?;
    let text = match fetch(&chosen.part) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(_) if candidate.is_some() => String::new(),
        Err(error) => return Err(error),
    };
    if let Some((part, scheme)) = candidate
        && sift_mime::select::is_blank(&text, chosen.is_html)
    {
        return Ok(seal(&mut fetch, part, scheme));
    }
    let armored = if chosen.is_html {
        sift_mime::select::is_armored_html(&text)
    } else {
        sift_mime::select::is_armored_message(&text)
    };
    if armored {
        return Ok((
            empty("Sealed"),
            Some(Sealed {
                scheme: Scheme::OpenPgp,
                wrapper: Wrapper::Encrypted,
            }),
        ));
    }
    Ok((
        sift_pipeline::Selected {
            html: chosen.is_html.then(|| text.clone()),
            text: (!chosen.is_html).then_some(text),
            reason: Some(format!("{:?}", chosen.reason)),
        },
        None,
    ))
}

/// One link in a body, as FR-30 requires it be shown.
#[derive(Debug, Clone)]
pub struct Link {
    /// The form a person reads: punycode-decoded and bidi-**stripped**.
    ///
    /// Stripped rather than isolated, which is the opposite of what NFR-54 does to a display
    /// name — and the difference is the whole defence. A display name is prose, where a
    /// right-to-left run is legitimate content. A URL is a structured identifier whose
    /// component order carries meaning, and a control that reverses it has no honest use.
    pub displayed: String,
    /// The address that will actually be opened. Never followed to find out where it goes,
    /// because following a wrapper *is* the tracking event FR-30 refuses to cause.
    pub target: String,
    /// The wrapper this was recovered from, kept available on request rather than discarded.
    /// A user who cannot see that a link was wrapped cannot judge who wrapped it.
    pub wrapper: Option<String>,
    /// A `mailto:`, which is shown and **reported as requiring a mail handler** rather than
    /// silently omitted — a user who cannot see it cannot know it existed.
    pub needs_a_mail_handler: bool,
}

/// One fetching position the broker refused, and the rule that refused it.
///
/// This is what the blocked-content disclosure lists. It is native chrome by construction: a
/// count a sender could write into the document is not a count, and a "load images" control
/// inside the body is one a sender can counterfeit.
#[derive(Debug, Clone)]
pub struct Withheld {
    /// Where it appeared — `img`/`src`, `link`/`href` — so the disclosure says what was lost
    /// rather than only how much.
    pub element: String,
    pub attribute: String,
    /// The address the sender wrote, shown under the same rules as a link: decoded, stripped,
    /// and never fetched from.
    pub displayed: String,
    /// Why, as the broker would answer a request for it now. With no window open or the
    /// engine shed it says *shed* rather than *rule* — a different sentence, and the true one.
    pub rule: String,
}

impl App {
    /// D-11's synthetic origin for a stored message, from FR-28's stored results.
    ///
    /// Null where no account holds the message or nothing was stored for it.
    #[must_use]
    pub fn origin_of_stored(&self, id: LocalId) -> sift_block::origin::Origin {
        self.owner_of_stored(id)
            .and_then(|owner| self.accounts.get(&owner))
            .map_or(sift_block::origin::Origin::Null, |account| {
                stored_origin(account, id)
            })
    }

    /// FR-8's *always allow* — the sender of the live document `token` names, recorded in the
    /// account that holds `message` and then granted.
    ///
    /// **Written through before it is granted.** The row in `sender_allowlist` is what the
    /// next launch reads back ([`App::restore_sender_allowances`]); granting first and failing
    /// to write would be an allowance that silently ends at the next restart, which is the
    /// defect #219 records. A refused write therefore grants nothing.
    ///
    /// Keyed on the origin the document rendered under, never a displayed sender, through the
    /// broker's own key derivation — so the stored key is the one the gate compares against.
    ///
    /// # Errors
    /// The token names no live document, its origin cannot carry a durable allowance, no
    /// account holds the message, or the store refused the write.
    pub fn allow_sender_durably(&mut self, message: LocalId, token: &str) -> Result<(), String> {
        let origin = self
            .resources
            .origin_of(token)
            .ok_or("the document is no longer open")?;
        let key = sift_broker::broker::Broker::durable_key(&origin)
            .ok_or("this sender is not attested, so there is nothing to allow")?;
        let owner = self
            .owner_of_stored(message)
            .ok_or("no account holds this message")?;
        let account = self
            .accounts
            .get(&owner)
            .ok_or("no account holds this message")?;
        let now = i64::try_from(self.clock.wall_millis()).unwrap_or(i64::MAX);
        account
            .store
            .store
            .execute(
                "INSERT INTO sender_allowlist (attested_origin, allowed_at_millis)
                 VALUES (?1, ?2) ON CONFLICT(attested_origin) DO NOTHING",
                rusqlite::params![key, now],
            )
            .map_err(|e| e.to_string())?;
        if self.resources.allow_origin(&owner, &origin) {
            Ok(())
        } else {
            Err("this sender is not attested, so there is nothing to allow".to_owned())
        }
    }

    /// Whether the open message's sender can carry FR-8's durable allowance.
    ///
    /// The action register's context bit for `read.allow-remote-content-for-sender`, asked of
    /// the same origin [`App::open_document`] renders under and the same predicate that sets
    /// [`Document::may_always_allow`] — so D-98's absent-not-disabled holds for the menu item
    /// exactly where it holds for the bar's button.
    #[must_use]
    pub fn open_sender_attested(&self) -> bool {
        self.open_message
            .is_some_and(|m| self.origin_of_stored(m).can_carry_a_durable_allowance())
    }

    /// Fetch a message's chosen part and run it through the seven stages.
    ///
    /// **Structure first, and then one part.** The structure costs a few kilobytes; a forty
    /// megabyte attachment beside it costs nothing until somebody asks for it, which is a
    /// claim about requests rather than about intentions.
    ///
    /// `dark` asks for the dark transform; `increased_contrast` is the system's
    /// increased-contrast preference as the shell read it, which raises the threshold the
    /// transform's contrast repair targets. It changes nothing where `dark` is false.
    ///
    /// **The body cache is asked first** (#258): a body it holds opens with no request at
    /// all. Otherwise the account's own adapter is asked, in the calling thread — the
    /// synchronous form the harness and the tests drive. A shell asks through
    /// [`App::request_body`] instead, which never reaches a provider on the shell's loop.
    ///
    /// # Errors
    /// No account holds the message, it has not been synced, it carries no renderable part,
    /// or a stage refused it. A refusal is a degradation to FR-9's raw view rather than a
    /// panic — the pipeline catches at every stage boundary.
    pub fn open_document(
        &mut self,
        id: LocalId,
        dark: bool,
        increased_contrast: bool,
    ) -> Result<Document, String> {
        if let Some(document) = self.open_cached(id, dark, increased_contrast, true) {
            return document;
        }
        let target = self.body_target(id)?;
        let account = self.account(&target.owner)?;
        let adapter = account
            .adapter
            .as_ref()
            .ok_or("this account has no provider behind it")?;
        let fetched = fetch_body(adapter.as_ref(), &target).map_err(|f| f.to_string())?;
        self.render_fetched(id, &target.owner, fetched, dark, increased_contrast)
    }

    /// Open a message from NFR-14's body cache, where it holds everything the open needs —
    /// `None` where it does not, and nothing was asked of anyone. **No adapter is lent and none
    /// is read** (#258): a hit renders under the hold from what the store keeps, and is the one
    /// open a lent account, a refused password or no network does not delay.
    ///
    /// An entry missing a part stage 2 now chooses is a miss: the fetch that follows asks for
    /// the structure and the part afresh, and keeps them.
    ///
    /// `authenticate` is for the synchronous open alone, which already runs off the shell's
    /// loop: where FR-28's verdict is still to be read and the account's adapter is free, it is
    /// asked for that and nothing else. A shell's request passes `false` — its hit asks nobody
    /// and opens at once under a null origin, and where the verdict is still to be read the
    /// document says it is [`Document::verifying`]: [`App::request_body`] queues the read
    /// behind whoever has the account (#269).
    pub(crate) fn open_cached(
        &mut self,
        id: LocalId,
        dark: bool,
        increased_contrast: bool,
        authenticate: bool,
    ) -> Option<Result<Document, String>> {
        let owner = self.owner_of_stored(id)?;
        let now = self.clock.wall_millis();
        let cached = self
            .accounts
            .get(&owner)
            .and_then(|a| crate::body_cache::get(&a.store.store, id, now));
        let selected = cached.and_then(|cached| {
            // Any part stage 2 asks for that the entry does not hold makes it a miss: a fallback
            // `select_or_seal` took because the cache lacked a part is not this message's body.
            let mut missed = false;
            let chosen = select_or_seal(&cached.structure, |part| {
                cached.part(part).map(<[u8]>::to_vec).ok_or_else(|| {
                    missed = true;
                    "not held".to_owned()
                })
            })
            .ok()?;
            (!missed).then_some((cached.structure, chosen))
        });
        self.count_lookup(selected.is_some());
        let (parts, (selected, sealed)) = selected?;
        let authentication = authenticate
            .then(|| self.cached_authentication(&owner, id))
            .flatten();
        let verifying = !authenticate && self.verdict_to_read(&owner, id);
        let rendered = self.render_fetched(
            id,
            &owner,
            Fetched {
                body: crate::body::Body {
                    parts,
                    selected,
                    sealed,
                },
                authentication,
                cached: true,
                kept: Vec::new(),
            },
            dark,
            increased_contrast,
        );
        Some(rendered.map(|mut document| {
            if verifying {
                document.verifying = true;
                self.unverified
                    .insert(document.token.clone(), document.blocked);
            }
            document
        }))
    }

    /// Whether FR-28's verdict for `id` is still to be read, and `owner` could be asked for it
    /// — it declares the per-message read, is connected or lent to a job that is, and is not
    /// refusing its credential (#269).
    ///
    /// **Asked of the declared capability, never of the provider.** An account whose verdict
    /// comes with the envelope, or that has none, is never asked: a cached open there is final,
    /// and nothing is queued. An account with no adapter yet is not reconnected for a verdict
    /// either: the next open of an uncached body, or the next sync, does that.
    pub(crate) fn verdict_to_read(&self, owner: &str, id: LocalId) -> bool {
        self.accounts.get(owner).is_some_and(|account| {
            declares_verdict_read(account)
                && (account.lent || account.adapter.is_some())
                && account.may_send(owner).is_ok()
                && !sift_sync::ingest::holds_authentication(&account.store.store, id)
                    .unwrap_or(true)
        })
    }

    /// What the verdict stored for `message` changes about its documents drawn unverified
    /// (#269) — each one's origin, in the broker, and whether it now withholds less.
    ///
    /// **A document drawn under a null origin is attested in place** once its verdict says the
    /// sender is attested, so the bar's *Always Load From This Sender* — which keys on the
    /// document's origin — works on the document on screen without opening it again. Opening
    /// it again is for the one case the reader cannot avoid: the verdict permits content the
    /// body view was already refused, which only a new document can load.
    pub(crate) fn reconsider(&mut self, message: LocalId) -> crate::body::Reconsidered {
        let origin = self.origin_of_stored(message);
        let may_always_allow = origin.can_carry_a_durable_allowance();
        let mut permits_more = false;
        if origin != sift_block::origin::Origin::Null {
            self.reconcile_filter_engine();
            self.resources_under_tier();
            let drawn: Vec<(String, usize)> = self
                .structures
                .iter()
                .filter(|(_, (m, _))| *m == message)
                .filter_map(|(token, _)| {
                    self.unverified
                        .get(token)
                        .map(|blocked| (token.clone(), *blocked))
                })
                .collect();
            let infrastructure = sift_block::origin::Infrastructure::default();
            for (token, blocked) in drawn {
                self.resources.attest(&token, origin.clone());
                let now = self
                    .resources
                    .withheld(&token, &self.filter, &infrastructure)
                    .map(|refusals| refusals.iter().filter(|r| r.is_some()).count());
                permits_more |= now.is_some_and(|now| now < blocked);
            }
        }
        crate::body::Reconsidered {
            may_always_allow,
            permits_more,
        }
    }

    /// FR-28's verdict for a cached body, where it is still to be read and the account's own
    /// adapter is free to be asked — `None` otherwise, which withholds nothing.
    fn cached_authentication(
        &self,
        owner: &str,
        id: LocalId,
    ) -> Option<sift_provider::adapter::AuthenticationReport> {
        let account = self.accounts.get(owner)?;
        let store = &account.store.store;
        if account.lent
            || !declares_verdict_read(account)
            || account.may_send(owner).is_err()
            || sift_sync::ingest::holds_authentication(store, id).unwrap_or(true)
        {
            return None;
        }
        let remote: String = store
            .query_row(
                "SELECT remote_id FROM message WHERE id = ?1",
                rusqlite::params![id.to_bytes().to_vec()],
                |r| r.get::<_, Option<String>>(0),
            )
            .ok()
            .flatten()?;
        account
            .adapter
            .as_ref()?
            .authentication(&sift_provider::adapter::RemoteMessageId(remote))
            .ok()
    }

    /// What a body fetch needs to ask its provider, read under the hold: the account, the
    /// message's remote identifier, and whether FR-28's verdict is still to be read.
    ///
    /// # Errors
    /// No account holds the message, the account may not send — a refused password — or the
    /// message has not been synced far enough to have a remote identifier.
    pub(crate) fn body_target(&mut self, id: LocalId) -> Result<BodyTarget, String> {
        // "The engine MUST be loaded before the first body renders." Where a window is open
        // at L0 this loads it if nothing has yet; anywhere else it stays absent and denies.
        self.reconcile_filter_engine();
        let owner = self
            .owner_of_stored(id)
            .ok_or("no account holds this message")?;
        let account = self.account(&owner)?;
        account.may_send(&owner)?;
        let store = &account.store.store;
        let remote: String = store
            .query_row(
                "SELECT remote_id FROM message WHERE id = ?1",
                rusqlite::params![id.to_bytes().to_vec()],
                |r| r.get::<_, Option<String>>(0),
            )
            .ok()
            .flatten()
            .ok_or("this message has no remote identifier yet — sync first")?;
        // FR-28, read at open where the envelope fetch did not carry it: **once**, for a
        // message with no stored row.
        let authentication = declares_verdict_read(account)
            && !sift_sync::ingest::holds_authentication(store, id).unwrap_or(true);
        Ok(BodyTarget {
            account: account.id,
            owner,
            remote: sift_provider::adapter::RemoteMessageId(remote),
            authentication,
        })
    }

    /// Render what a fetch — or the body cache — brought back, under the hold: stages 3 to
    /// 7, the index, the broker's token, and what a reader's chrome is drawn from.
    ///
    /// # Errors
    /// The account is gone, or a stage refused the body.
    pub(crate) fn render_fetched(
        &mut self,
        id: LocalId,
        owner: &str,
        fetched: Fetched,
        dark: bool,
        increased_contrast: bool,
    ) -> Result<Document, String> {
        self.reconcile_filter_engine();
        let owner = owner.to_owned();
        let Fetched {
            body,
            authentication,
            cached,
            kept,
        } = fetched;
        let account = self.account(&owner)?;

        // FR-28: an adapter that does not offer the read answers `Unasked`, and that answer
        // stores nothing. A read that found nothing is stored as a row attesting nothing, so it
        // is not asked again; a read that failed is stored as nothing, so the origin is null now
        // and the next open asks again. Neither withholds the message from the person who
        // asked to read it.
        if let Some(report) = authentication {
            let _ =
                sift_sync::ingest::store_opened_authentication(&account.store.store, id, &report);
        }

        // Bound before the context borrows it, because whether an allowance has anything to
        // key on is a property of the origin rather than of the render.
        //
        // **D-11's origin, from FR-28's stored results** — the same function the action
        // register asks through [`App::open_sender_attested`], so the menu item and the bar's
        // button cannot disagree about whether a sender is attested. Where nothing was stored
        // the origin is null and every resource is third-party under the strictest rules.
        let context_origin = stored_origin(account, id);
        let mut context = sift_pipeline::Context {
            origin: context_origin.clone(),
            blocker: Some(&self.filter),
            dark,
            // The UI shell: the system's increased-contrast preference raises the bar inside
            // the message too, not only around it.
            increased_contrast,
            broker: &mut self.resources,
        };
        let rendered =
            sift_pipeline::render(&body.selected, &mut context).map_err(|e| e.to_string())?;

        // D-81: body text and attachment filenames enter the index at first fetch, from the
        // sanitized tree — and again on a later fetch, which after an eviction is what puts a
        // body back. A write that fails does not withhold the message from the person who
        // asked to read it; the next open writes it again. FR-20's attachment presence is
        // recorded with it, from the structure: what the reader lists as attachments (#288).
        let names: Vec<&str> = body
            .parts
            .iter()
            .filter_map(|p| p.filename.as_deref())
            .collect();
        let has_attachments = body.parts.iter().any(|p| !p.is_body());
        if let Some(account) = self.accounts.get(&owner) {
            let _ = index_body(account, id, &rendered.text, &names, has_attachments);
        }
        // NFR-14: what a fetch brought back is kept, under the budget. A write that fails leaves
        // the message uncached — an FR-12 state, never a reason to withhold it. A body the
        // cache answered is already there.
        if !cached {
            let _ = self.cache_body(id, &body.parts, &kept);
        }

        // Nothing keys a durable allowance unless the origin is attested, so the control that
        // would set one is absent rather than present and ineffective.
        // **Asked of the origin, not re-derived here.** This used to spell the predicate out
        // as "not null", and when the boundary tightened to "attested" the two disagreed —
        // leaving the interface free to draw a button the boundary would refuse, which is the
        // defect class this whole change exists to remove. One predicate, one place.
        let may_always_allow = context_origin.can_carry_a_durable_allowance();

        let links: Vec<Link> = rendered
            .links
            .iter()
            // FR-30: the wrapper is recovered, then the bundled lists' own removal rules strip
            // the tracking parameters (#286), so what is shown is what will be opened.
            .map(|target| {
                Link::of(&sift_block::link::unwrap(
                    target,
                    sift_block::link::bundled_removals(),
                ))
            })
            .collect();

        // **The allowance is carried across the re-render.** Accepting withheld content
        // re-opens the message, which mints a new token and revokes the old one — so an
        // allowance held against the token died with the click that granted it, and the
        // button was a no-op with a passing test beside it. The decision is about the
        // message, so it is applied here, to whatever token this render just minted.
        // Opening a different message ends the previous allowance: show-once applies to the
        // message in front of the user, so navigating away is what "once" is bounded by.
        if self.allowed_once_message == Some(id) {
            self.resources.allow_once(rendered.token.as_str());
        } else {
            self.allowed_once_message = None;
        }

        // **What was withheld is asked of the broker**, after the allowance above is applied,
        // so the count is the answer the body view's requests will actually receive. It used
        // to be the authority's verdicts alone, which never consulted the allowance: with an
        // engine loaded that would have said "nothing withheld" over a message whose every
        // image the broker was refusing, and hidden the very control that would load them.
        //
        // A token that names no live document cannot happen here — it was minted a moment
        // ago — but were it to, every position is reported withheld rather than none.
        let infrastructure = sift_block::origin::Infrastructure::default();
        // FR-8's durable allowances are the account's: place the document in its account so
        // only the allowances granted there apply to it.
        self.resources.scope(rendered.token.as_str(), &owner);
        self.document_owners
            .insert(rendered.token.as_str().to_owned(), owner);
        // The structure the open fetched, held for as long as its document is live, so the
        // attachment list under it is read from here rather than asked for again (#258).
        self.structures
            .insert(rendered.token.as_str().to_owned(), (id, body.parts));
        self.resources_under_tier();
        let refusals = self
            .resources
            .withheld(rendered.token.as_str(), &self.filter, &infrastructure)
            .unwrap_or_else(|| vec![Some(Reason::Shed); rendered.positions.len()]);
        let authority_loaded = self.filter.is_loaded();
        // In step by construction: the pipeline binds one broker position per sanitized
        // position, in order.
        let withheld: Vec<Withheld> = rendered
            .positions
            .iter()
            .zip(refusals)
            .filter_map(|(position, refusal)| {
                let reason = refusal?;
                Some(Withheld {
                    element: position.element.clone(),
                    attribute: position.attribute.clone(),
                    displayed: sift_block::link::display_form(&position.original),
                    rule: describe(&reason, authority_loaded),
                })
            })
            .collect();

        Ok(Document {
            html: rendered.html,
            text: rendered.text,
            token: rendered.token.as_str().to_owned(),
            fetching_positions: rendered.positions.len(),
            blocked: withheld.len(),
            withheld,
            may_always_allow,
            verifying: false,
            unsubscribe: unsubscribe_among(&links),
            links,
            stages: rendered.stages.iter().map(|s| (*s).to_owned()).collect(),
            sealed: body.sealed,
        })
    }

    /// FR-9's raw view: the message's whole RFC 5322 source, fetched now because the person
    /// asked to see it — D-126's one whole-message fetch.
    ///
    /// **Bounded by L-36 twice and refused past it, never truncated.** The size the store
    /// already holds is checked before anything is asked for, where the provider stated one,
    /// and the transferred length after, because a sender controls both.
    ///
    /// **Not retained.** Nothing is written to the store, the blob cache or the index; the
    /// caller draws it and lets it go, so asking twice fetches twice.
    ///
    /// The answer is inert text: bytes that are not UTF-8 are replaced rather than refused,
    /// because a source is for reading, and a shell draws it in a native text view rather than
    /// handing it to the body view, so nothing in it is interpreted.
    ///
    /// # Errors
    /// No account holds the message, it has not been synced, its provider offers no
    /// whole-message form, the source is past L-36, or the fetch failed.
    pub fn raw_source(&mut self, id: LocalId) -> Result<String, String> {
        let target = self.source_target(id)?;
        let account = self.account(&target.owner)?;
        let adapter = account
            .adapter
            .as_ref()
            .ok_or("this account has no provider behind it")?;
        fetch_source(adapter.as_ref(), &target.remote).map_err(|f| f.to_string())
    }

    /// What [`App::raw_source`] asks its provider for, read under the hold — and the first of
    /// L-36's two checks, made before anything is asked.
    ///
    /// # Errors
    /// As [`App::raw_source`], short of the fetch.
    pub(crate) fn source_target(&mut self, id: LocalId) -> Result<BodyTarget, String> {
        let owner = self
            .owner_of_stored(id)
            .ok_or("no account holds this message")?;
        let account = self.account(&owner)?;
        account.may_send(&owner)?;
        let (remote, size): (Option<String>, i64) = account
            .store
            .store
            .query_row(
                "SELECT remote_id, size_bytes FROM message WHERE id = ?1",
                rusqlite::params![id.to_bytes().to_vec()],
                |r| Ok((r.get(0)?, r.get::<_, Option<i64>>(1)?.unwrap_or(0))),
            )
            .map_err(|_| "no account holds this message")?;
        let remote = remote.ok_or("this message has no remote identifier yet — sync first")?;
        // Before the request: a size the provider stated past the bound costs no transfer.
        // Zero is a size nobody stated, not an empty message, and the transfer decides.
        if u64::try_from(size).unwrap_or(0) > L36_RAW_SOURCE_BYTES {
            return Err(source_too_large());
        }
        Ok(BodyTarget {
            account: account.id,
            owner,
            remote: sift_provider::adapter::RemoteMessageId(remote),
            authentication: false,
        })
    }

    /// The structure an open document of `id` was rendered from, where one is live (#258).
    pub(crate) fn opened_structure(&self, id: LocalId) -> Option<&[PartDescriptor]> {
        self.structures
            .values()
            .find(|(message, _)| *message == id)
            .map(|(_, parts)| parts.as_slice())
    }

    /// Revoke a document's token.
    ///
    /// Called when the body view navigates away, **before** the next document exists — which
    /// is what keeps "two messages share no address space" true across a reused view.
    pub fn close_document(&mut self, token: &str) -> bool {
        // By text rather than by value: a shell holds the token as a string, and nothing
        // should be given a way to *construct* one — that is the part that stays unforgeable.
        self.document_owners.remove(token);
        self.structures.remove(token);
        self.unverified.remove(token);
        self.resources.revoke_named(token)
    }
}

#[cfg(test)]
mod tests;
