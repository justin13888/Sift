//! A body made into a document, in two halves: [`prepare`], which needs nothing of the
//! application's and takes as long as the sender made it take, and [`App::commit_rendered`],
//! which is the held step (D-92, D-122 as amended by #492).
//!
//! The first half leaves nothing behind when it is given up. The second is the only place a
//! document gets its token, and the only one that writes anything.

use super::*;

/// A body through every stage that needs only the body.
#[derive(Debug)]
pub(crate) struct Prepared {
    page: sift_pipeline::Prepared,
    /// Every link as the confirmation sheet shows it.
    links: Vec<Link>,
    /// Each position's address as the disclosure shows it, in the page's order.
    addresses: Vec<String>,
    invitation: Option<invitation::Summary>,
}

/// Stages 3, 6 and 7 over `body`, and the forms of its addresses a reader is shown.
/// **Nothing of the application is held**, and on the shell's loop a debug build fails here.
///
/// # Errors
/// A stage refused the body, or `cancelled` said nobody wants it.
pub(crate) fn prepare(
    body: &crate::body::Body,
    dark: bool,
    increased_contrast: bool,
    cancelled: &dyn Fn() -> bool,
) -> Result<Prepared, String> {
    sift_foundation::shell_loop::assert_off("rendering a message");
    let page = sift_pipeline::prepare(&body.selected, dark, increased_contrast, cancelled)
        .map_err(|e| e.to_string())?;
    Ok(Prepared {
        // FR-30: the wrapper is recovered, then the bundled lists' own removal rules strip the
        // tracking parameters (#286), so what is shown is what will be opened.
        links: page.links().iter().map(|target| shown(target)).collect(),
        addresses: page
            .positions()
            .iter()
            .map(|p| sift_block::link::display_form(&p.original))
            .collect(),
        invitation: body.invitation.as_ref().map(invitation::Summary::of),
        page,
    })
}

/// What NFR-14's cache holds of a message, as a fetch would have brought it — `None` where it
/// lacks a part stage 2 now chooses, which makes it a miss: a fallback `select_or_seal` took
/// for want of a part is not this message's body.
pub(crate) fn from_cache(cached: crate::body_cache::Body) -> Option<Fetched> {
    let mut missed = false;
    let (selected, sealed) = select_or_seal(&cached.structure, |part| {
        cached.part(part).map(<[u8]>::to_vec).ok_or_else(|| {
            missed = true;
            "not held".to_owned()
        })
    })
    .ok()?;
    (!missed).then_some(Fetched {
        body: crate::body::Body {
            parts: cached.structure,
            selected,
            sealed,
            invitation: cached.invitation,
        },
        headers: None,
        cached: true,
        kept: None,
    })
}

impl App {
    /// `id` is being opened: FR-8's *once* is over for any other message, **as soon as this one
    /// is asked for** rather than when it is drawn (#492). Going back before it was drawn would
    /// otherwise load the first message's images again with nobody asked.
    pub(crate) fn leave_allowed_once(&mut self, id: LocalId) {
        if self.allowed_once_message != Some(id) {
            self.allowed_once_message = None;
        }
    }

    /// Render what a fetch — or the body cache — brought back, both halves at once: for the
    /// synchronous open, whose caller has nothing to let go of between them.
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
        let prepared = prepare(&fetched.body, dark, increased_contrast, &|| false)?;
        self.commit_rendered(id, owner, fetched, prepared, dark, increased_contrast)
    }

    /// The held half: the verdict and the body stored, the index, the filter and the broker's
    /// token, and what a reader's chrome is drawn from.
    ///
    /// # Errors
    /// The account is gone.
    pub(crate) fn commit_rendered(
        &mut self,
        id: LocalId,
        owner: &str,
        fetched: Fetched,
        prepared: Prepared,
        dark: bool,
        increased_contrast: bool,
    ) -> Result<Document, String> {
        self.reconcile_filter_engine();
        let owner = owner.to_owned();
        let Fetched {
            body,
            headers,
            cached,
            kept,
        } = fetched;
        let Prepared {
            page,
            links,
            addresses,
            invitation,
        } = prepared;
        let account = self.account(&owner)?;

        // FR-28: an adapter that does not offer the read answers `Unasked`, and that answer
        // stores nothing. A read that found nothing is stored as a row attesting nothing, so it
        // is not asked again; a read that failed is stored as nothing, so the origin is null now
        // and the next open asks again. Neither withholds the message from the person who
        // asked to read it.
        if let Some(headers) = headers {
            let _ = sift_sync::ingest::store_opened_headers(&account.store.store, id, &headers);
        }
        let declared = declared_destination(account, id);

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
        let rendered = sift_pipeline::commit(page, &mut context);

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
        if !cached && let Some(parts) = kept {
            let _ = self.cache_body(
                id,
                &crate::body_cache::Body {
                    structure: body.parts.clone(),
                    parts,
                    invitation: body.invitation,
                },
            );
        }

        // Nothing keys a durable allowance unless the origin is attested, so the control that
        // would set one is absent rather than present and ineffective.
        // **Asked of the origin, not re-derived here.** This used to spell the predicate out
        // as "not null", and when the boundary tightened to "attested" the two disagreed —
        // leaving the interface free to draw a button the boundary would refuse, which is the
        // defect class this whole change exists to remove. One predicate, one place.
        let may_always_allow = context_origin.can_carry_a_durable_allowance();
        let unattested = !may_always_allow;

        // **The allowance is carried across the re-render.** Accepting withheld content
        // re-opens the message, which mints a new token and revokes the old one — so an
        // allowance held against the token died with the click that granted it, and the
        // button was a no-op with a passing test beside it. The decision is about the
        // message, so it is applied here, to whatever token this render just minted.
        // Opening a different message ends the previous allowance: show-once applies to the
        // message in front of the user, so navigating away is what "once" is bounded by.
        self.leave_allowed_once(id);
        if self.allowed_once_message == Some(id) {
            self.resources.allow_once(rendered.token.as_str());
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
        let awaits_engine = self.awaits_engine(&refusals);
        // In step by construction: the pipeline binds one broker position per sanitized
        // position, in order.
        let (mut withheld, mut allowed) = (Vec::new(), Vec::new());
        for (index, ((position, displayed), refusal)) in rendered
            .positions
            .iter()
            .zip(addresses)
            .zip(refusals)
            .enumerate()
        {
            let named = |rule: String| Withheld {
                element: position.element.clone(),
                attribute: position.attribute.clone(),
                displayed,
                rule,
            };
            match refusal {
                Some(reason) => withheld.push(named(describe(&reason, authority_loaded))),
                None => allowed.push((index, named(String::new()))),
            }
        }

        // Drawn before the engine was ready, and refused something for that alone: the reader
        // asks what the engine changes, exactly as it asks what a verdict does.
        if awaits_engine {
            self.unverified
                .insert(rendered.token.as_str().to_owned(), withheld.len());
        }

        Ok(Document {
            html: rendered.html,
            text: rendered.text,
            token: rendered.token.as_str().to_owned(),
            fetching_positions: rendered.positions.len(),
            blocked: withheld.len(),
            images_held: (!allowed.is_empty() && self.delays_images())
                .then_some(held::HELD_AT_MOST),
            withheld,
            allowed,
            may_always_allow,
            verifying: awaits_engine,
            unsubscribe: declared
                .and_then(|address| Unsubscribe::at(shown(&address), unattested))
                .or_else(|| unsubscribe_among(&links, unattested)),
            links,
            stages: rendered.stages.iter().map(|s| (*s).to_owned()).collect(),
            sealed: body.sealed,
            invitation,
        })
    }
}
