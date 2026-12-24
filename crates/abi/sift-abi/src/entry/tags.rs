use super::*;

/// One tag a shell offers to choose from (#312).
#[derive(Debug)]
#[repr(C)]
pub struct SiftTag<'a> {
    /// What to draw: normalized and isolated under NFR-54, like every name that crosses here.
    /// Whoever can label a message chooses it.
    pub name: SiftStr<'a>,
    /// What to hand [`sift_invoke_action`] as `message.add-tag`'s or `message.remove-tag`'s
    /// parameter. **Never drawn.** It is the same name without the isolation, which would
    /// otherwise become part of a tag created from it.
    pub value: SiftStr<'a>,
}

/// FR-37 — every tag a message in the selection carries, once each (#312).
///
/// What *Remove Tag…* offers, so a person chooses a tag the selection has rather than typing
/// one: a typed name nothing carries is a removal that settles as success and changes
/// nothing. Read through the overlay (D-51), so a removal still on its way is not offered
/// again and a pending addition is. Ordered by value without regard to case.
///
/// The rows are borrowed like every other row array here. Their text lives in the layer until
/// the next call to this or to [`sift_account_tags`] replaces it.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_selection_tags(
    app: *mut SiftApp,
    out: *mut SiftRows<'static, SiftTag<'static>>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let layer = layer(app).ok_or(())?;
            let tags = {
                let session = layer.session.lock().map_err(|_| ())?;
                session.selection_tags().map_err(|_| ())?
            };
            lend(layer, tags)
        })
    }
}

/// FR-37 — every tag one account's messages carry, once each (#312).
///
/// What *Add Tag…* offers before a person types a new name. A tag a pending addition is
/// applying is included; one no stored message carries is not. Ordered and borrowed as
/// [`sift_selection_tags`]'s rows are. An account this installation does not hold is an error.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_account_tags(
    app: *mut SiftApp,
    account: SiftId,
    out: *mut SiftRows<'static, SiftTag<'static>>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let layer = layer(app).ok_or(())?;
            let tags = {
                let session = layer.session.lock().map_err(|_| ())?;
                let name = session
                    .app()
                    .accounts()
                    .find(|(_, a)| a.id.as_u128() == account.to_u128())
                    .map(|(name, _)| name.clone())
                    .ok_or(())?;
                session.account_tags(&name).map_err(|_| ())?
            };
            lend(layer, tags)
        })
    }
}

/// One row of an account's tag tree, as a sidebar draws it (#341).
#[derive(Debug)]
#[repr(C)]
pub struct SiftTagNode<'a> {
    /// The row's own part of the name, below its parent's: normalized and isolated under
    /// NFR-54, like [`SiftTag`]'s `name`.
    pub name: SiftStr<'a>,
    /// The whole name, as [`sift_observe_tag`] and a tag gesture take it. **Never drawn.**
    pub value: SiftStr<'a>,
    /// How deep it sits: zero at the top. Its parent is the nearest row before it one level
    /// up.
    pub depth: u32,
    /// Nonzero where a message carries this tag. Zero where the row is there only because a
    /// tag nested beneath it is: it holds no messages of its own, and is not somewhere to go.
    pub carried: u8,
}

/// FR-37's tags of one account, as a tree — #341.
///
/// [`sift_account_tags`]'s tags, walked depth first: each followed by the tags nested beneath
/// it, siblings ordered by name without regard to case. **Nested by the separator the
/// account's adapter declares**, and listed flat where it declares none, so a shell assumes
/// no separator of its own. A tag nested beneath a name no message carries brings a row for
/// that name, with `carried` zero.
///
/// The rows are borrowed like every other row array here. Their text lives in the layer until
/// the next call to this replaces it. An account this installation does not hold is an error.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_account_tag_tree(
    app: *mut SiftApp,
    account: SiftId,
    out: *mut SiftRows<'static, SiftTagNode<'static>>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let layer = layer(app).ok_or(())?;
            let nodes = {
                let session = layer.session.lock().map_err(|_| ())?;
                let name = session
                    .app()
                    .accounts()
                    .find(|(_, a)| a.id.as_u128() == account.to_u128())
                    .map(|(name, _)| name.clone())
                    .ok_or(())?;
                session.account_tag_tree(&name).map_err(|_| ())?
            };
            let mut stored = layer.tag_tree.lock().map_err(|_| ())?;
            *stored = nodes;
            let mut table = layer.tag_tree_rows.lock().map_err(|_| ())?;
            // SAFETY: both live in the layer until the next call replaces them.
            *table = stored
                .iter()
                .map(|n| SiftTagNode {
                    name: SiftStr::new(extend(&n.name)),
                    value: SiftStr::new(extend(&n.value)),
                    depth: n.depth,
                    carried: u8::from(n.carried),
                })
                .collect();
            Ok(SiftRows::new(extend_rows(&table)))
        })
    }
}

/// Observe the messages of one account carrying one tag — D-18, scoped as #341 asks.
///
/// [`sift_observe_messages`] in every respect but the scope: the same callback, the same
/// windowed deliveries, the same synchronous [`sift_cancel_observation`], and the same rule
/// that a new observation starts empty. `tag` is a row's `value` from
/// [`sift_account_tag_tree`], as UTF-8. The list is the account's messages carrying exactly
/// that tag, newest first, leaving out those in Trash or Spam, read through the pending
/// overlay. A tag nested beneath it is a tag of its own and is not included.
///
/// The zero anchor is an error: a tag means something only within one account. Removing the
/// account cancels the observation, as it cancels every one anchored on it.
///
/// # Safety
/// `app` and `out` must be valid; `tag` must point to `tag_len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_observe_tag(
    app: *mut SiftApp,
    account: SiftId,
    tag: *const u8,
    tag_len: usize,
    count: u32,
    callback: SiftRowsCallback,
    context: *mut c_void,
    out: *mut SiftObservation,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let tag = borrowed(tag, tag_len)?;
            let layer = layer(app).ok_or(())?;
            if account == SiftId::from_u128(0) || tag.is_empty() {
                return Err(());
            }
            let id = layer
                .session
                .lock()
                .map_err(|_| ())?
                .observe(Watching::Tagged {
                    account: sift_foundation::identity::AccountId::from_u128(account.to_u128()),
                    tag: tag.to_owned(),
                    limit: count,
                });
            layer.sinks.lock().map_err(|_| ())?.insert(
                id.0,
                Sink {
                    callback,
                    context: context as usize,
                },
            );
            // The first delivery fills a list the shell has never drawn.
            crate::layer::post(
                layer,
                Task::Deliver {
                    layer: app as usize,
                },
            );
            Ok(SiftObservation(id.0))
        })
    }
}

/// Keep `tags` in the layer and hand back rows that borrow them, replacing the last call's.
///
/// # Safety
/// The rows borrow layer-owned storage that the next call to either tag entry point frees, as
/// both entry points document to the shell.
unsafe fn lend(
    layer: &Layer,
    tags: Vec<sift_session::Tag>,
) -> Result<SiftRows<'static, SiftTag<'static>>, ()> {
    let mut stored = layer.tag_names.lock().map_err(|_| ())?;
    *stored = tags;
    let mut table = layer.tag_rows.lock().map_err(|_| ())?;
    // SAFETY: both live in the layer until the next call replaces them.
    *table = stored
        .iter()
        .map(|t| SiftTag {
            name: SiftStr::new(unsafe { extend(&t.name) }),
            value: SiftStr::new(unsafe { extend(&t.value) }),
        })
        .collect();
    Ok(SiftRows::new(unsafe { extend_rows(&table) }))
}
