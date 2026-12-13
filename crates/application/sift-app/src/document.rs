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
        // asked to read it; the next open writes it again.
        let names: Vec<&str> = body
            .parts
            .iter()
            .filter_map(|p| p.filename.as_deref())
            .collect();
        if let Some(account) = self.accounts.get(&owner) {
            let _ = index_body(account, id, &rendered.text, &names);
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
            // No removal rules are bundled, so nothing is stripped and the wrapper recovery is
            // the only transformation. The answer is honest about what it did rather than
            // claiming a cleaning it did not perform.
            .map(|target| Link::of(&sift_block::link::unwrap(target, &[])))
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
        self.resources.grant(
            &sift_broker::broker::Request {
                url: url.to_owned(),
                transferred_length: None,
            },
            &self.filter,
            &sift_block::origin::Infrastructure::default(),
        )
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
pub type ResourceStream = sift_broker::stream::Stream<Remote>;

/// Fetch what a grant allows, and validate it before a byte is handed over.
///
/// **Blocking**, and called with nothing held: the slot wait, the connection, and the header
/// all happen here, so the caller runs it off the engine's thread and outside the session.
/// The deadline starts now, which is the moment the grant is carried away from the broker.
///
/// # Errors
/// The blocked or unavailable answer the request gets instead of the bytes.
/// Where a message's body is asked for: its account, by label and by identity, its remote
/// identifier, and whether FR-28's verdict is to be read with it.
#[derive(Debug, Clone)]
pub(crate) struct BodyTarget {
    pub(crate) account: sift_foundation::identity::AccountId,
    pub(crate) owner: String,
    pub(crate) remote: sift_provider::adapter::RemoteMessageId,
    pub(crate) authentication: bool,
}

/// What a body fetch brought back, before it is rendered.
pub(crate) struct Fetched {
    pub(crate) body: crate::body::Body,
    /// FR-28's verdict, where it was asked for and answered.
    pub(crate) authentication: Option<sift_provider::adapter::AuthenticationReport>,
    /// Whether the body cache answered rather than a provider.
    pub(crate) cached: bool,
    /// The parts the provider was asked for, with their bytes — what NFR-14's cache keeps.
    pub(crate) kept: Vec<(String, Vec<u8>)>,
}

/// L-36's refusal, in the reader's terms.
fn source_too_large() -> String {
    format!(
        "this message's source is larger than the {} MB the raw view shows",
        L36_RAW_SOURCE_BYTES / (1024 * 1024)
    )
}

/// The provider half of an open: the structure, then the chosen part — and FR-28's verdict
/// where `target` says it is still to be read. **Nothing of the application is held**: this
/// is the round trip D-122 keeps off the hold, made with an adapter the caller has lent or
/// has in hand.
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
    let authentication = if target.authentication {
        adapter.authentication(&target.remote).ok()
    } else {
        None
    };
    Ok(Fetched {
        body: crate::body::Body {
            parts,
            selected,
            sealed,
        },
        authentication,
        cached: false,
        kept,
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
    use crate::body::Failure;
    let bytes = adapter
        .fetch_source(remote)
        .map_err(|e| Failure::of(&e))?
        .ok_or_else(|| {
            Failure::Failed("this account's provider offers no message source to show".to_owned())
        })?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > L36_RAW_SOURCE_BYTES {
        return Err(Failure::Failed(source_too_large()));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

pub fn fetch_resource(grant: Grant) -> Result<ResourceStream, Answer> {
    sift_broker::stream::open(
        grant,
        &mut Web,
        std::time::Instant::now() + sift_broker::stream::LOAD_DEADLINE,
    )
}

/// The broker's outward edge, over the one transport Sift has — D-59's trait, implemented at
/// the layer that may reach the network.
///
/// **What leaves is the address and nothing that identifies the reader**: no cookie, no
/// referrer, no header naming Sift or its version. The user agent is the generic token some
/// image hosts refuse to answer without, and the same for every installation.
#[derive(Debug, Clone, Copy)]
struct Web;

impl sift_broker::stream::Fetch for Web {
    type Source = Remote;

    fn open(&mut self, url: &str) -> Result<Remote, Unavailable> {
        let (host, target) = remote_target(url).ok_or(Unavailable::NotFetchable)?;
        let mut https = sift_http::Https::to(&host).map_err(|_| Unavailable::NotFetchable)?;
        let streamed = https
            .get_streaming(
                &target,
                &[
                    (
                        "accept".to_owned(),
                        "image/png,image/gif,image/jpeg,image/webp".to_owned(),
                    ),
                    ("user-agent".to_owned(), "Mozilla/5.0".to_owned()),
                ],
            )
            .map_err(|_| Unavailable::NotFetchable)?;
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
fn remote_target(url: &str) -> Option<(String, String)> {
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
/// Whether `account` declares FR-28's per-message read — asked of the adapter it holds where
/// it holds one, because that is the declaration the read would go to, and of the capabilities
/// it was opened with while a job has the adapter out.
fn declares_verdict_read(account: &crate::OpenAccount) -> bool {
    account
        .adapter
        .as_ref()
        .map_or(&account.capabilities, |adapter| adapter.capabilities())
        .reads_verdict_per_message()
}

fn stored_origin(account: &crate::OpenAccount, id: LocalId) -> sift_block::origin::Origin {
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
/// # Errors
/// The store refused.
pub(crate) fn index_body(
    account: &crate::OpenAccount,
    id: LocalId,
    text: &str,
    attachments: &[&str],
) -> Result<usize, String> {
    let body = sift_foundation::normalize::for_index(text);
    let names = sift_foundation::normalize::for_index(&attachments.join("\n"));
    account
        .store
        .store
        .execute(
            "UPDATE message_text SET body = ?2, attachments = ?3
             WHERE rowid = (SELECT docid FROM message_text_key WHERE message_id = ?1)
               AND (body IS NOT ?2 OR attachments IS NOT ?3)",
            rusqlite::params![id.to_bytes().to_vec(), body, names],
        )
        .map_err(|e| e.to_string())
}

impl Link {
    /// The presentation-facing form of a destination the block layer resolved.
    fn of(destination: &sift_block::link::Destination) -> Self {
        Self {
            displayed: destination.display.clone(),
            target: destination.resolved.clone(),
            wrapper: destination.wrapper.clone(),
            needs_a_mail_handler: destination.needs_a_mail_handler,
        }
    }
}

/// Name a refusal in the words that are true of it.
///
/// The shed is not "blocked by a rule" — no rule ran. Saying so is the difference between a
/// user believing a filter list caught something and knowing that Sift withheld it because it
/// had nothing to decide with.
///
/// **With the authority absent, a sender refusal is reported as the shed**, because that is
/// the answer that stays true after the user acts: allowing the sender would still fetch
/// nothing, and a reason that invites a click which cannot help is the complaint FR-8's
/// button was built to answer.
///
/// **Every sentence is in the reader's terms** (failure-model: a notice names its cause in
/// the user's terms). The layer verdicts, the heuristic evidence, and the limits-register
/// identifier belong to FR-33's debug view, not here: a reader cannot act on
/// "authority and backstop agreed: Block", and a `Debug` dump of findings is not a cause.
fn describe(reason: &Reason, authority_loaded: bool) -> String {
    match reason {
        Reason::Shed => SHED.to_owned(),
        Reason::NotAllowedBySender if !authority_loaded => SHED.to_owned(),
        Reason::NotAllowedBySender => "remote content is blocked until you allow it".to_owned(),
        Reason::Rule(_) => "a filter list identifies this address as a tracker".to_owned(),
        Reason::Heuristic(findings) => {
            let signs: Vec<&str> = findings.iter().map(|f| f.reason.name()).collect();
            if signs.is_empty() {
                "it looks like a tracker".to_owned()
            } else {
                format!("it looks like a tracker: {}", signs.join(", "))
            }
        }
        Reason::NetworkPolicy => "the current network policy allows no fetches".to_owned(),
        Reason::Paused => "syncing is paused for this account, so nothing is fetched".to_owned(),
        Reason::Bounds(bound) if bound.starts_with("L-11") || bound.starts_with("L-12") => {
            "the image's dimensions are larger than Sift will decode".to_owned()
        }
        Reason::Bounds(_) => "the image is larger than Sift will load".to_owned(),
        Reason::Validation(_) => "it is not an image format Sift will display".to_owned(),
    }
}

/// FR-33's reason when D-10's authority is absent.
const SHED: &str = "no filter list is loaded, so nothing is fetched";

/// FR-42 — the unsubscribe destination a message declares, recovered from what is renderable.
///
/// **The header form is the authoritative one and is not available here yet**: `List-Unsubscribe`
/// is a header, and the envelope Sift stores does not carry it. Until it does, this recovers the
/// in-body form, which is what most senders provide anyway and is the one a person actually
/// clicks. When the header arrives it takes precedence and this becomes the fallback.
///
/// Matching is on the address rather than on link text because link text is the sender's, and a
/// sender who wants a click will label anything "unsubscribe".
fn unsubscribe_among(links: &[Link]) -> Option<Link> {
    links
        .iter()
        .find(|l| {
            let target = l.target.to_ascii_lowercase();
            target.contains("unsubscribe")
                || target.contains("optout")
                || target.contains("opt-out")
                || (l.needs_a_mail_handler && target.contains("unsub"))
        })
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use sift_block::heuristic::{Finding, Reason as Sign};

    /// No reader-facing reason may leak a layer verdict, a limits identifier, or `Debug`
    /// output — the failure model's "names its cause in the user's terms".
    fn in_the_readers_terms(text: &str) {
        for leak in ["authority", "backstop", "L-1", "{", "(", "Finding", "Block"] {
            assert!(!text.contains(leak), "{leak:?} leaked into {text:?}");
        }
    }

    /// C1's defect: the tier said "fetch" and nothing asked whether the account was paused.
    /// `is_paused` reads the container, which a test cannot open without the platform's
    /// credential store, so the pause is handed to the hold directly — the mapping from token
    /// to account, the refusal, and the pruning are what this proves.
    #[test]
    fn a_paused_accounts_document_fetches_nothing_and_says_why() {
        use sift_broker::broker::Request;
        let mut app = App::new();
        app.set_window_present(true);
        app.add_replayed_account("mail").expect("added");
        app.sync("mail", 5).expect("sync");
        let listed = crate::list_messages(app.account("mail").expect("open")).expect("list");
        let id = listed
            .iter()
            .map(|(m, _)| *m)
            .find(|m| {
                app.open_document(*m, false, false)
                    .is_ok_and(|d| d.fetching_positions > 0)
            })
            .expect("the corpus has a message with remote content");
        app.allow_remote_content_once(id);
        let document = app.open_document(id, false, false).expect("opened");
        let infrastructure = sift_block::origin::Infrastructure::default();
        let request = |i: usize| Request {
            url: format!(
                "{}://{}/{i}",
                sift_foundation::identifiers::INTERNAL_SCHEME,
                document.token
            ),
            transferred_length: None,
        };
        let allowed = (0..document.fetching_positions)
            .find(|&i| {
                app.resources
                    .grant(&request(i), &app.filter, &infrastructure)
                    .is_ok()
            })
            .expect("consent was given and something is allowed");
        assert_eq!(
            app.document_owners.len(),
            app.resources.live_documents(),
            "one owner per live document, and no more"
        );

        app.hold_paused_documents(|owner| owner == "mail");
        assert_eq!(
            app.resources
                .grant(&request(allowed), &app.filter, &infrastructure)
                .unwrap_err(),
            Answer::Blocked(Reason::Paused)
        );
        assert!(
            app.resources
                .withheld(&document.token, &app.filter, &infrastructure)
                .expect("live")
                .iter()
                .all(Option::is_some),
            "the reader's count must say every position is withheld while paused"
        );

        app.hold_paused_documents(|_| false);
        assert!(
            app.resources
                .grant(&request(allowed), &app.filter, &infrastructure)
                .is_ok()
        );

        assert!(app.close_document(&document.token));
        assert!(!app.document_owners.contains_key(&document.token));
        app.resources.shed();
        app.resources_under_tier();
        assert!(app.document_owners.is_empty(), "a shed's tokens were kept");
    }

    /// A synced message from the recorded corpus.
    fn a_synced_message(app: &mut App) -> LocalId {
        app.add_replayed_account("mail").expect("added");
        app.sync("mail", 5).expect("sync");
        let listed = crate::list_messages(app.account("mail").expect("open")).expect("list");
        listed.first().expect("the corpus has a message").0
    }

    /// FR-9 and D-126: the raw view is the provider's own source, verbatim — headers, markup
    /// and script included, because it is inert text and a source with parts taken out would
    /// not be the source — and asking again fetches again rather than reading a kept copy.
    #[test]
    fn the_raw_source_is_the_messages_whole_source_verbatim() {
        let mut app = App::new();
        let id = a_synced_message(&mut app);
        let source = app.raw_source(id).expect("fetched");
        assert!(source.contains("Message-ID: <"), "{source}");
        assert!(source.contains("From: Fixture Sender"), "{source}");
        assert!(source.contains("Content-Type: text/html"), "{source}");
        assert!(source.contains("<p>"), "the markup is the source: {source}");
        assert_eq!(app.raw_source(id).expect("fetched again"), source);
        // Nothing of it was kept for the body: opening the message still renders the part.
        assert!(app.open_document(id, false, false).is_ok());
    }

    /// L-36, before the request: a size the provider stated past the bound is refused in the
    /// reader's terms, and the message stays readable otherwise.
    #[test]
    fn a_raw_source_the_store_says_is_past_l36_is_refused_without_a_fetch() {
        let mut app = App::new();
        let id = a_synced_message(&mut app);
        let past = i64::try_from(sift_foundation::limits::L36_RAW_SOURCE_BYTES).unwrap() + 1;
        app.account("mail")
            .expect("open")
            .store
            .store
            .execute(
                "UPDATE message SET size_bytes = ?1 WHERE id = ?2",
                rusqlite::params![past, id.to_bytes().to_vec()],
            )
            .expect("stored");
        let refused = app.raw_source(id).expect_err("past the bound");
        assert!(refused.contains("8 MB"), "{refused}");
        in_the_readers_terms(&refused);
        assert!(app.open_document(id, false, false).is_ok());
    }

    #[test]
    fn a_message_no_account_holds_has_no_raw_source() {
        let mut app = App::new();
        let _ = a_synced_message(&mut app);
        assert!(app.raw_source(LocalId::from_u128(7)).is_err());
    }

    /// #198: the origin a document renders under is derived from FR-28's stored row, and
    /// only an attested one offers FR-8's durable control — on the document and on the
    /// action register's context bit alike.
    #[test]
    fn a_stored_authentication_result_attests_the_sender() {
        use sift_block::origin::{Confidence, Origin};
        let mut app = App::new();
        app.add_replayed_account("mail").expect("added");
        app.sync("mail", 5).expect("sync");
        let listed = crate::list_messages(app.account("mail").expect("open")).expect("list");
        let id = listed
            .iter()
            .map(|(m, _)| *m)
            .find(|m| app.open_document(*m, false, false).is_ok())
            .expect("the corpus has a message that opens");
        let record = |app: &mut App, signing: Option<&str>, policy: i64, aligned: i64| {
            app.account("mail")
                .expect("open")
                .store
                .store
                .execute(
                    "INSERT OR REPLACE INTO authentication_result
                         (message_id, signing_domain, sender_policy_pass, alignment_pass)
                     VALUES (?1, ?2, ?3, ?4)",
                    rusqlite::params![id.to_bytes().to_vec(), signing, policy, aligned],
                )
                .expect("recorded");
        };
        app.open_message = Some(id);

        // Nothing stored: null, and neither control is offered.
        assert_eq!(app.origin_of_stored(id), Origin::Null);
        assert!(
            !app.open_document(id, false, false)
                .unwrap()
                .may_always_allow
        );
        assert!(!app.open_sender_attested());

        // A sender-policy pass that did not align names no domain this row can hold.
        record(&mut app, None, 1, 0);
        assert_eq!(app.origin_of_stored(id), Origin::Null);
        assert!(!app.open_sender_attested());

        // An aligned pass attests the `From` domain, by policy.
        record(&mut app, None, 1, 1);
        assert!(matches!(
            app.origin_of_stored(id),
            Origin::Synthetic {
                confidence: Confidence::AttestedByPolicy,
                ..
            }
        ));
        assert!(app.open_sender_attested());

        // A passing signature attests its own domain, and the control is offered.
        record(&mut app, Some(" Signer.TEST. "), 0, 0);
        assert_eq!(
            app.origin_of_stored(id),
            Origin::Synthetic {
                domain: "signer.test".to_owned(),
                confidence: Confidence::Attested,
            }
        );
        let document = app.open_document(id, false, false).expect("opened");
        assert!(document.may_always_allow);
        assert!(app.open_sender_attested());
        // The broker keys the durable allowance on the same origin the document rendered under.
        let origin = app.resources.origin_of(&document.token).expect("live");
        assert!(app.resources.allow_origin("mail", &origin));

        // Closing the message closes the menu item with it.
        app.open_message = None;
        assert!(!app.open_sender_attested());
    }

    /// An adapter that offers FR-28's per-message read, around the recorded one, and counts
    /// how often it was asked.
    struct Offering {
        inner: crate::Live,
        /// What it declares: the wrapped adapter's, unless a test declares otherwise.
        capabilities: sift_provider::capability::Capabilities,
        report: Result<sift_provider::adapter::AuthenticationReport, ()>,
        asked: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    impl sift_provider::adapter::Adapter for Offering {
        type Error = sift_provider::erased::ProviderError;

        fn capabilities(&self) -> &sift_provider::capability::Capabilities {
            &self.capabilities
        }
        fn enumerate_folders(
            &self,
        ) -> Result<Vec<sift_provider::adapter::RemoteFolder>, Self::Error> {
            self.inner.enumerate_folders()
        }
        fn delta(
            &self,
            folder: &sift_provider::adapter::RemoteFolderId,
            cursor: Option<&sift_provider::adapter::Cursor>,
        ) -> Result<sift_provider::adapter::Delta, Self::Error> {
            self.inner.delta(folder, cursor)
        }
        fn fetch_envelopes(
            &self,
            ids: &[sift_provider::adapter::RemoteMessageId],
        ) -> Result<Vec<sift_provider::adapter::Envelope>, Self::Error> {
            self.inner.fetch_envelopes(ids)
        }
        fn structure(
            &self,
            id: &sift_provider::adapter::RemoteMessageId,
        ) -> Result<Vec<PartDescriptor>, Self::Error> {
            self.inner.structure(id)
        }
        fn fetch_part(
            &self,
            id: &sift_provider::adapter::RemoteMessageId,
            part: &str,
        ) -> Result<Vec<u8>, Self::Error> {
            self.inner.fetch_part(id, part)
        }
        fn authentication(
            &self,
            _: &sift_provider::adapter::RemoteMessageId,
        ) -> Result<sift_provider::adapter::AuthenticationReport, Self::Error> {
            self.asked
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.report
                .clone()
                .map_err(|()| sift_provider::erased::ProviderError {
                    failure: sift_provider::adapter::Failure::Transient,
                    reason: sift_provider::adapter::Reason::Unreachable,
                    detail: "unreachable".to_owned(),
                })
        }
        fn apply(
            &self,
            batch: &[sift_provider::adapter::WireMutation],
        ) -> Result<Vec<sift_provider::adapter::MutationOutcome>, Self::Error> {
            self.inner.apply(batch)
        }
        fn watch(
            &self,
            folders: &[sift_provider::adapter::RemoteFolderId],
        ) -> Result<(), Self::Error> {
            self.inner.watch(folders)
        }
        fn search(
            &self,
            terms: &[sift_provider::adapter::SearchTerm],
            limit: usize,
        ) -> Result<Vec<sift_provider::adapter::RemoteMessageId>, Self::Error> {
            self.inner.search(terms, limit)
        }
        fn classify(&self, error: &Self::Error) -> sift_provider::adapter::Failure {
            error.failure
        }
    }

    /// A message that opens, its account's adapter replaced by one offering `report`, and no
    /// FR-28 row stored for it — so what the open path stores is what the read said.
    fn offering(
        report: Result<sift_provider::adapter::AuthenticationReport, ()>,
    ) -> (App, LocalId, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        let mut app = App::new();
        let id = a_synced_message(&mut app);
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let account = app.account("mail").expect("open");
        let inner = account.adapter.take().expect("a synced account has one");
        // It offers the read, so it declares it.
        let mut capabilities = inner.capabilities().clone();
        capabilities.authentication_verdict =
            sift_provider::capability::AuthenticationVerdict::PerMessage;
        account.capabilities = capabilities.clone();
        account.adapter = Some(Box::new(Offering {
            capabilities,
            inner,
            report,
            asked: asked.clone(),
        }));
        account
            .store
            .store
            .execute("DELETE FROM authentication_result", [])
            .expect("cleared");
        (app, id, asked)
    }

    fn asked(counter: &std::sync::atomic::AtomicUsize) -> usize {
        counter.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// #225: on an adapter that offers the per-message read, the open path asks it once for a
    /// message with no stored verdict, stores what it said, and renders under it.
    #[test]
    fn the_open_path_reads_the_verdict_once_where_the_adapter_offers_it() {
        use sift_block::origin::{Confidence, Origin};
        let (mut app, id, counter) =
            offering(Ok(sift_provider::adapter::AuthenticationReport::Reported(
                Some(sift_provider::authres::Verdict {
                    signing_domain: Some("signer.test".into()),
                    sender_policy_pass: Some(false),
                    alignment_pass: Some(false),
                }),
            )));
        let document = app.open_document(id, false, false).expect("opened");
        assert_eq!(asked(&counter), 1);
        assert!(
            document.may_always_allow,
            "the read verdict was not rendered under"
        );
        assert_eq!(
            app.origin_of_stored(id),
            Origin::Synthetic {
                domain: "signer.test".to_owned(),
                confidence: Confidence::Attested,
            }
        );
        // Held now, so a second open asks nothing.
        app.open_document(id, false, false).expect("opened again");
        assert_eq!(asked(&counter), 1);
    }

    /// A read that found nothing is stored as a row attesting nothing — null, and not asked
    /// again; one that failed stores nothing, so the open still succeeds and the next one asks.
    #[test]
    fn a_read_that_found_nothing_is_held_and_one_that_failed_is_asked_again() {
        let (mut app, id, counter) = offering(Ok(
            sift_provider::adapter::AuthenticationReport::Reported(None),
        ));
        app.open_document(id, false, false).expect("opened");
        app.open_document(id, false, false).expect("opened again");
        assert_eq!(asked(&counter), 1);
        assert_eq!(app.origin_of_stored(id), sift_block::origin::Origin::Null);

        let (mut app, id, counter) = offering(Err(()));
        let document = app
            .open_document(id, false, false)
            .expect("a failed read withholds nothing");
        assert!(!document.may_always_allow);
        app.open_document(id, false, false).expect("opened again");
        assert_eq!(asked(&counter), 2);
    }

    /// An adapter that does not offer the read keeps the trait's default, which answers
    /// `Unasked`; the open path still asks it, and stores nothing for that answer — so the
    /// message's origin stays null and nothing marks it as read.
    ///
    /// Through the recorded adapter itself, unwrapped, because it does not override the read:
    /// what is exercised is the default method, not a stand-in answering as it would.
    #[test]
    fn an_adapter_that_does_not_offer_the_read_stores_nothing_at_open() {
        let mut app = App::new();
        let id = a_synced_message(&mut app);
        let account = app.account("mail").expect("open");
        account
            .store
            .store
            .execute("DELETE FROM authentication_result", [])
            .expect("cleared");
        let remote: String = account
            .store
            .store
            .query_row(
                "SELECT remote_id FROM message WHERE id = ?1",
                rusqlite::params![id.to_bytes().to_vec()],
                |r| r.get(0),
            )
            .expect("synced");
        let adapter = account.adapter.as_ref().expect("a synced account has one");
        assert_eq!(
            adapter
                .authentication(&sift_provider::adapter::RemoteMessageId(remote))
                .expect("the default does not fail"),
            sift_provider::adapter::AuthenticationReport::Unasked
        );

        app.open_document(id, false, false).expect("opened");
        app.open_document(id, false, false).expect("opened again");
        let account = app.account("mail").expect("open");
        assert!(!sift_sync::ingest::holds_authentication(&account.store.store, id).unwrap());
        assert_eq!(app.origin_of_stored(id), sift_block::origin::Origin::Null);
    }

    fn described(id: &str, media_type: &str, filename: Option<&str>) -> PartDescriptor {
        PartDescriptor {
            id: id.into(),
            media_type: media_type.into(),
            filename: filename.map(Into::into),
            size: 10,
        }
    }

    use sift_mime::select::{PartDescriptor, Scheme, Sealed, Wrapper};

    /// D-39: the state, with its scheme, rather than a blank body — and nothing of the sealed
    /// content handed to the pipeline as text.
    #[test]
    fn a_sealed_message_selects_an_empty_body_and_names_its_scheme_and_wrapper() {
        let enveloped = [
            0x30, 0x80, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x03,
        ];
        let mut signed = enveloped;
        signed[12] = 0x02;
        let p7m = [described("0", "application/pkcs7-mime", Some("smime.p7m"))];
        for (bytes, wrapper) in [
            (enveloped, Wrapper::Encrypted),
            (signed, Wrapper::OpaqueSigned),
        ] {
            let mut asked = Vec::new();
            let (selected, sealed) = select_or_seal(&p7m, |part| {
                asked.push(part.to_owned());
                Ok(bytes.to_vec())
            })
            .expect("selected");
            assert_eq!(
                sealed,
                Some(Sealed {
                    scheme: Scheme::Smime,
                    wrapper
                })
            );
            assert_eq!(asked, ["0"], "only the S/MIME part is read");
            assert_eq!(selected.text.as_deref(), Some(""));
            assert!(selected.html.is_none());
        }

        // PGP/MIME is encrypted by its type alone, and nothing is fetched to say so.
        let pgp = [
            described("1", "application/pgp-encrypted", None),
            described("2", "application/octet-stream", Some("encrypted.asc")),
        ];
        let (selected, sealed) =
            select_or_seal(&pgp, |_| panic!("nothing should be fetched")).expect("selected");
        assert_eq!(
            sealed,
            Some(Sealed {
                scheme: Scheme::OpenPgp,
                wrapper: Wrapper::Encrypted
            })
        );
        assert_eq!(selected.text.as_deref(), Some(""));
    }

    /// An S/MIME part that cannot be fetched — past L-13, or a transport failure — is still
    /// the message's sealed content, and reads as encrypted rather than "could not be shown".
    #[test]
    fn an_smime_part_that_cannot_be_fetched_is_reported_encrypted() {
        let p7m = [described("0", "application/pkcs7-mime", Some("smime.p7m"))];
        let (_, sealed) =
            select_or_seal(&p7m, |_| Err("the part exceeds L-13".into())).expect("selected");
        assert_eq!(
            sealed,
            Some(Sealed {
                scheme: Scheme::Smime,
                wrapper: Wrapper::Encrypted
            })
        );
    }

    /// A readable body with an attached signed document renders; the attachment never seals
    /// the message it is attached to.
    #[test]
    fn a_readable_body_beside_a_p7m_attachment_renders() {
        let parts = [
            described("0", "text/plain", None),
            described("1", "text/html", None),
            described("2", "application/pkcs7-mime", Some("contract.pdf.p7m")),
        ];
        let mut asked = Vec::new();
        let (selected, sealed) = select_or_seal(&parts, |part| {
            asked.push(part.to_owned());
            Ok(b"<p>Signed contract attached.</p>".to_vec())
        })
        .expect("selected");
        assert_eq!(sealed, None);
        assert_eq!(asked, ["1"], "only the body is read");
        assert_eq!(
            selected.html.as_deref(),
            Some("<p>Signed contract attached.</p>")
        );
    }

    /// A provider that describes an HTML and a plain body whatever the message holds, with no
    /// size: the sealed attachment decides only where the body read is blank.
    #[test]
    fn a_body_described_without_a_size_is_read_to_decide() {
        let unsized_body = |id: &str, media_type: &str| PartDescriptor {
            size: 0,
            ..described(id, media_type, None)
        };
        let enveloped = vec![
            0x30, 0x80, 0x06, 0x09, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x03,
        ];
        let parts = [
            unsized_body("html", "text/html"),
            unsized_body("text", "text/plain"),
            described("a", "application/pkcs7-mime", Some("smime.p7m")),
        ];
        let mut asked = Vec::new();
        let (_, sealed) = select_or_seal(&parts, |part| {
            asked.push(part.to_owned());
            Ok(match part {
                "html" => b"<html><head></head><body></body></html>".to_vec(),
                _ => enveloped.clone(),
            })
        })
        .expect("selected");
        assert_eq!(asked, ["html", "a"]);
        assert_eq!(
            sealed,
            Some(Sealed {
                scheme: Scheme::Smime,
                wrapper: Wrapper::Encrypted
            })
        );

        // The same structure with a body in it is a readable message with an attachment.
        let (selected, sealed) =
            select_or_seal(
                &parts,
                |_| Ok(b"<p>See the attached contract.</p>".to_vec()),
            )
            .expect("selected");
        assert_eq!(sealed, None);
        assert!(selected.html.is_some());

        // PGP/MIME as such a provider lists it: two attachments beside an empty body.
        let pgp = [
            unsized_body("html", "text/html"),
            unsized_body("text", "text/plain"),
            described("1", "application/pgp-encrypted", Some("PGPMIME version")),
            described("2", "application/octet-stream", Some("encrypted.asc")),
        ];
        let (_, sealed) = select_or_seal(&pgp, |_| Ok(Vec::new())).expect("selected");
        assert_eq!(sealed.map(|s| s.scheme), Some(Scheme::OpenPgp));
    }

    /// Stage 2 prefers HTML, so an inline OpenPGP message a provider rendered as HTML is
    /// checked through its markup.
    #[test]
    fn an_armored_body_chosen_as_html_is_sealed() {
        let parts = [
            described("0", "text/plain", None),
            described("1", "text/html", None),
        ];
        let (selected, sealed) = select_or_seal(&parts, |_| {
            Ok(
                b"<html><body><div>-----BEGIN PGP MESSAGE-----<br><br>hQEMA<br>\
                 -----END PGP MESSAGE-----</div></body></html>"
                    .to_vec(),
            )
        })
        .expect("selected");
        assert_eq!(sealed.map(|s| s.scheme), Some(Scheme::OpenPgp));
        assert!(selected.html.is_none(), "ciphertext rendered as HTML");
    }

    #[test]
    fn an_armored_plain_body_is_sealed_and_a_clear_signed_one_renders() {
        let plain = [described("0", "text/plain", None)];
        let (selected, sealed) = select_or_seal(&plain, |_| {
            Ok(b"-----BEGIN PGP MESSAGE-----\n\nhQEMA\n-----END PGP MESSAGE-----\n".to_vec())
        })
        .expect("selected");
        assert_eq!(sealed.map(|s| s.scheme), Some(Scheme::OpenPgp));
        assert_eq!(
            selected.text.as_deref(),
            Some(""),
            "ciphertext rendered as text"
        );

        // multipart/signed: the body renders as it always did, and nothing is sealed.
        let signed = [
            described("0", "text/plain", None),
            described("1", "application/pkcs7-signature", Some("smime.p7s")),
        ];
        let (selected, sealed) =
            select_or_seal(&signed, |_| Ok(b"hello".to_vec())).expect("selected");
        assert_eq!(sealed, None);
        assert_eq!(selected.text.as_deref(), Some("hello"));
    }

    #[test]
    fn a_pause_refusal_says_so() {
        let text = describe(&Reason::Paused, true);
        assert_eq!(
            text,
            "syncing is paused for this account, so nothing is fetched"
        );
        in_the_readers_terms(&text);
    }

    #[test]
    fn a_validation_refusal_and_a_raster_bound_are_in_the_readers_terms() {
        for reason in [
            Reason::Validation("not a raster format the broker passes through"),
            Reason::Bounds("L-12 rasterized pixels"),
        ] {
            in_the_readers_terms(&describe(&reason, true));
        }
        assert_eq!(
            describe(&Reason::Bounds("L-12 rasterized pixels"), true),
            describe(&Reason::Bounds("L-11 decoded pixels"), true),
            "the two pixel bounds are one sentence to a reader"
        );
    }

    #[test]
    fn a_remote_address_is_fetched_over_tls_at_its_own_host_and_path() {
        assert_eq!(
            remote_target("https://cdn.example.test/a/b.png?x=1#frag"),
            Some(("cdn.example.test".to_owned(), "/a/b.png?x=1".to_owned()))
        );
        // Upgraded, never fetched in the clear.
        assert_eq!(
            remote_target("http://CDN.example.test:80?q"),
            Some(("cdn.example.test".to_owned(), "/?q".to_owned()))
        );
        assert_eq!(
            remote_target("https://cdn.example.test/a b/é"),
            Some(("cdn.example.test".to_owned(), "/a%20b/%C3%A9".to_owned()))
        );
    }

    #[test]
    fn an_address_that_reaches_the_readers_own_network_is_not_fetched() {
        for url in [
            "https://localhost/x.png",
            "https://printer.local/x.png",
            "https://192.168.1.1/x.png",
            "https://[::1]/x.png",
            "https://user:pass@cdn.example.test/x.png",
            "https://cdn.example.test:8443/x.png",
            "http://cdn.example.test:443/x.png",
            "ftp://cdn.example.test/x.png",
            "file:///etc/passwd",
            "https:///x.png",
            "https://intranet/x.png",
        ] {
            assert_eq!(remote_target(url), None, "{url}");
        }
    }

    #[test]
    fn a_control_character_refuses_the_address_rather_than_reaching_the_request_line() {
        // The target is written into `GET <target> HTTP/1.1`, so a line break in it would be
        // a second header the sender wrote.
        assert_eq!(
            remote_target("https://cdn.example.test/x.png\r\nx-injected: 1"),
            None
        );
    }

    #[test]
    fn an_allowed_image_is_fetched_on_demand_in_every_tier_that_permits_a_fetch() {
        use sift_net::tier::Tier;
        for tier in [Tier::Unrestricted, Tier::Conservative, Tier::Minimal] {
            assert!(fetches_on_demand(tier), "{tier:?}");
        }
        for tier in [Tier::OfflinePortal, Tier::OfflineNoPath, Tier::Paused] {
            assert!(!fetches_on_demand(tier), "{tier:?}");
        }
    }

    #[test]
    fn the_broker_follows_the_recorded_tier_and_never_prefetches_outside_unrestricted() {
        use sift_net::tier::Tier;
        let mut app = App::new();
        assert!(
            !app.resources.may_prefetch(),
            "the unknown state prefetched"
        );
        assert!(app.resources.tier_permits_fetch);
        app.set_network_tier(Tier::Paused);
        assert!(!app.resources.tier_permits_fetch, "a pause still fetched");
        app.set_network_tier(Tier::Unrestricted);
        assert!(app.resources.may_prefetch());
    }

    #[test]
    fn a_rule_refusal_names_a_filter_list_not_the_layer_verdict() {
        let text = describe(
            &Reason::Rule("authority and backstop agreed: Block".to_owned()),
            true,
        );
        assert_eq!(text, "a filter list identifies this address as a tracker");
        in_the_readers_terms(&text);
    }

    #[test]
    fn a_heuristic_refusal_names_each_sign_in_words() {
        let findings = vec![
            Finding {
                reason: Sign::PixelDimensions,
                evidence: "1x1".to_owned(),
            },
            Finding {
                reason: Sign::HiddenByStyle,
                evidence: "display:none".to_owned(),
            },
        ];
        let text = describe(&Reason::Heuristic(findings), true);
        assert_eq!(
            text,
            "it looks like a tracker: tracking-pixel dimensions, hidden by style"
        );
        in_the_readers_terms(&text);
        assert_eq!(
            describe(&Reason::Heuristic(Vec::new()), true),
            "it looks like a tracker"
        );
    }

    #[test]
    fn a_network_policy_refusal_says_so() {
        let text = describe(&Reason::NetworkPolicy, true);
        assert_eq!(text, "the current network policy allows no fetches");
        in_the_readers_terms(&text);
    }

    #[test]
    fn a_bound_refusal_names_the_size_not_the_register_entry() {
        let pixels = describe(&Reason::Bounds("L-11 decoded pixels"), true);
        assert_eq!(
            pixels,
            "the image's dimensions are larger than Sift will decode"
        );
        in_the_readers_terms(&pixels);
        let bytes = describe(&Reason::Bounds("L-10 image bytes"), true);
        assert_eq!(bytes, "the image is larger than Sift will load");
        in_the_readers_terms(&bytes);
    }

    /// The verdict [`offering`] answers with: a passing signature by `signer.test`.
    fn signed() -> sift_provider::adapter::AuthenticationReport {
        sift_provider::adapter::AuthenticationReport::Reported(Some(
            sift_provider::authres::Verdict {
                signing_domain: Some("signer.test".into()),
                sender_policy_pass: Some(false),
                alignment_pass: Some(false),
            },
        ))
    }

    fn signer() -> sift_block::origin::Origin {
        sift_block::origin::Origin::Synthetic {
            domain: "signer.test".to_owned(),
            confidence: sift_block::origin::Confidence::Attested,
        }
    }

    /// [`offering`]'s message with a body in NFR-14's cache carrying one remote image and no
    /// verdict stored — the state a prefetch before #269, or an ingest that did not ask, left —
    /// with the filter engine loaded so the image is withheld by the sender rule alone.
    fn cached_unverified() -> (App, LocalId, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
        let (mut app, id, counter) = offering(Ok(signed()));
        app.set_window_present(true);
        app.set_network_tier(sift_net::tier::Tier::Unrestricted);
        let html = br#"<p>Hello</p><img src="https://images.elsewhere.test/photo.png" width="600" height="400" alt="a photo">"#;
        let structure = vec![PartDescriptor {
            id: "1".to_owned(),
            media_type: "text/html".to_owned(),
            filename: None,
            size: html.len() as u64,
        }];
        let now = app.clock.wall_millis();
        let store = &app.account("mail").expect("open").store.store;
        crate::body_cache::put(
            store,
            id,
            &structure,
            &[("1".to_owned(), html.to_vec())],
            now,
        )
        .expect("cached");
        (app, id, counter)
    }

    fn document_request(ticket: u64, message: LocalId) -> crate::body::Request {
        crate::body::Request {
            ticket,
            message,
            kind: crate::body::Kind::Document {
                dark: false,
                increased_contrast: false,
            },
        }
    }

    fn verdict_reads(app: &App, message: LocalId) -> Vec<u64> {
        app.bodies
            .pending()
            .filter(|r| r.kind == crate::body::Kind::Verdict && r.message == message)
            .map(|r| r.ticket)
            .collect()
    }

    fn drawn(app: &mut App) -> Document {
        let mut answered = app.take_answered();
        assert_eq!(answered.len(), 1, "{answered:?}");
        match answered.remove(0).result {
            Ok(crate::body::Answer::Document(document)) => *document,
            other => panic!("not a document: {other:?}"),
        }
    }

    /// #269 — a cache hit with no verdict stored is drawn at once, under null, with nothing
    /// asked of anyone; **exactly one** read is queued however often it is opened, and the
    /// reader's request to hear the answer takes that read over rather than adding one.
    #[test]
    fn a_cached_open_without_a_verdict_queues_exactly_one_read() {
        use crate::body::{Kind, Request, UNASKED};
        let (mut app, id, counter) = cached_unverified();

        assert!(
            app.request_body(document_request(1, id)),
            "no read was queued"
        );
        let first = drawn(&mut app);
        assert!(first.verifying && !first.may_always_allow, "{first:?}");
        assert_eq!(first.blocked, 1);
        assert_eq!(asked(&counter), 0, "a cache hit asked the provider");
        assert_eq!(verdict_reads(&app, id), vec![UNASKED]);

        // Opened again — a toggle re-renders — and still one read.
        assert!(app.request_body(document_request(2, id)));
        assert!(drawn(&mut app).verifying);
        assert_eq!(verdict_reads(&app, id), vec![UNASKED]);

        // The reader asks to hear it: its ticket takes the read over.
        assert!(app.request_body(Request {
            ticket: 3,
            message: id,
            kind: Kind::Verdict,
        }));
        assert_eq!(verdict_reads(&app, id), vec![3]);

        assert_eq!(App::serve_bodies_held(&mut app, None), 1);
        assert_eq!(asked(&counter), 1, "the read was made other than once");
        assert!(!app.bodies_pending());
        assert_eq!(
            app.origin_of_stored(id),
            signer(),
            "the read was not stored"
        );
    }

    /// #269 — the reader is told what the verdict changes. With no allowance for the sender,
    /// *always allow* becomes available and the body stays as it is; the document on screen is
    /// judged by the verdict, so the bar's button acts on it. With one, the verdict permits the
    /// withheld image, and the reader is told to open the body again — which is then verified.
    #[test]
    fn the_reader_is_told_what_the_verdict_changes() {
        use crate::body::{Answer, Kind, Reconsidered, Request};
        for allowed in [false, true] {
            let (mut app, id, counter) = cached_unverified();
            if allowed {
                assert!(app.resources.allow_origin("mail", &signer()));
            }
            assert!(app.request_body(document_request(1, id)));
            let first = drawn(&mut app);
            assert!(app.request_body(Request {
                ticket: 2,
                message: id,
                kind: Kind::Verdict,
            }));
            App::serve_bodies_held(&mut app, None);
            let answered = app.take_answered();
            assert_eq!(answered.len(), 1, "{answered:?}");
            assert_eq!(answered[0].ticket, 2);
            let Ok(Answer::Reconsidered(reconsidered)) = answered[0].result else {
                panic!("{:?}", answered[0].result);
            };
            assert_eq!(
                reconsidered,
                Reconsidered {
                    may_always_allow: true,
                    permits_more: allowed,
                }
            );
            assert_eq!(app.resources.origin_of(&first.token), Some(signer()));
            assert!(app.allow_sender_durably(id, &first.token).is_ok());

            // Opened again — the reload a reader makes where content became permitted — it is
            // drawn under the verdict, and nothing more is read.
            assert!(!app.request_body(document_request(3, id)));
            let again = drawn(&mut app);
            assert!(!again.verifying && again.may_always_allow);
            assert_eq!(again.blocked, 0, "allowed: {allowed}");
            assert_eq!(asked(&counter), 1);
        }
    }

    /// #269 — an account that does not declare the per-message read is never asked for one:
    /// its cached open is final — not verifying, nothing queued, nothing lent — whether its
    /// adapter is in hand or out with a job, and a reader's request is answered at once.
    #[test]
    fn an_adapter_without_the_per_message_read_queues_nothing() {
        use crate::body::{Answer, Kind, Reconsidered, Request};
        use sift_provider::capability::AuthenticationVerdict;
        for declared in [
            AuthenticationVerdict::WithEnvelope,
            AuthenticationVerdict::None,
        ] {
            let (mut app, id, counter) = cached_unverified();
            let account = app.account("mail").expect("open");
            let inner = account.adapter.take().expect("connected");
            let mut capabilities = inner.capabilities().clone();
            capabilities.authentication_verdict = declared;
            account.capabilities = capabilities.clone();
            account.adapter = Some(Box::new(Offering {
                inner,
                capabilities,
                report: Ok(signed()),
                asked: counter.clone(),
            }));

            assert!(!app.request_body(document_request(1, id)), "{declared:?}");
            let opened = drawn(&mut app);
            assert!(!opened.verifying, "{declared:?}");
            assert!(verdict_reads(&app, id).is_empty());
            assert!(!app.request_body(Request {
                ticket: 2,
                message: id,
                kind: Kind::Verdict,
            }));
            assert!(matches!(
                app.take_answered()[0].result,
                Ok(Answer::Reconsidered(Reconsidered {
                    may_always_allow: false,
                    permits_more: false,
                }))
            ));

            // And with the adapter out with a job, as a sync leaves it.
            let account = app.account("mail").expect("open");
            account.lent = true;
            let adapter = account.adapter.take();
            assert!(!app.request_body(document_request(3, id)), "{declared:?}");
            assert!(!drawn(&mut app).verifying);
            assert!(!app.bodies_pending());
            let account = app.account("mail").expect("open");
            account.adapter = adapter;
            account.lent = false;

            assert_eq!(asked(&counter), 0, "{declared:?} was asked");
        }
    }

    /// #269 — where the verdict is stored, a cache hit queues no read and a reader's request is
    /// answered at once from it; and a read nobody asked to hear is answered to nobody.
    #[test]
    fn no_read_is_queued_where_the_verdict_is_stored() {
        use crate::body::{Answer, Kind, Reconsidered, Request, UNASKED};
        let (mut app, id, counter) = cached_unverified();
        let store = &app.account("mail").expect("open").store.store;
        sift_sync::ingest::store_opened_authentication(store, id, &signed()).expect("stored");

        assert!(
            !app.request_body(document_request(1, id)),
            "a read was queued"
        );
        let opened = drawn(&mut app);
        assert!(!opened.verifying && opened.may_always_allow);
        assert!(!app.request_body(Request {
            ticket: 2,
            message: id,
            kind: Kind::Verdict,
        }));
        assert!(matches!(
            app.take_answered()[0].result,
            Ok(Answer::Reconsidered(Reconsidered {
                may_always_allow: true,
                permits_more: false,
            }))
        ));
        assert!(!app.bodies_pending());
        assert_eq!(asked(&counter), 0);

        // And unasked: the cached open's own read, served with no reader waiting, stores the
        // verdict and answers a ticket no reader holds.
        let (mut app, id, counter) = cached_unverified();
        assert!(app.request_body(document_request(1, id)));
        drop(drawn(&mut app));
        App::serve_bodies_held(&mut app, None);
        let answered = app.take_answered();
        assert_eq!(answered.len(), 1);
        assert_eq!(answered[0].ticket, UNASKED);
        assert_eq!(asked(&counter), 1);
        assert_eq!(app.origin_of_stored(id), signer());
    }
}
