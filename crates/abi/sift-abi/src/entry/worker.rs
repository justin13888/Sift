use super::*;

use sift_layer::model::MessageRow;

/// One application row, as the boundary carries it.
///
/// Every string points into the row it came from and is valid for the delivery only, which
/// is D-66's rule: a shell that needs a value beyond the callback copies it.
/// # Safety
/// The row must borrow from layer-owned storage freed only by the call that tells the shell
/// to stop reading it.
pub(super) const unsafe fn extend_row(r: SiftMessageRow<'_>) -> SiftMessageRow<'static> {
    // SAFETY: the caller's obligation. The lifetime is the only thing that changes.
    unsafe { core::mem::transmute::<SiftMessageRow<'_>, SiftMessageRow<'static>>(r) }
}

pub(crate) fn row_of(r: &MessageRow) -> SiftMessageRow<'_> {
    SiftMessageRow {
        id: SiftId::from_u128(r.id.as_u128()),
        account: SiftId::from_u128(r.account.as_u128()),
        received_millis: r.received_millis,
        origination_millis: r.origination_millis,
        sender: SiftStr::new(&r.sender),
        subject: SiftStr::new(&r.subject),
        snippet: SiftStr::new(&r.snippet),
        unread: u8::from(r.unread),
        flagged: u8::from(r.flagged),
        has_attachments: u8::from(r.has_attachments),
        duplicate_across_accounts: 0,
        corrected: u8::from(r.corrected),
        thread_count: r.thread_count,
    }
}

/// Add an account backed by D-65's recorded corpus rather than by a socket.
///
/// **This is the fixture path, and it is deliberately part of the boundary rather than a
/// test-only door.** D-98 says the shell test harness invokes through the same entry points a
/// shell does; a second door would mean the thing under test is not the thing that ships.
/// What it adds is a real adapter over recorded exchanges — no network, no credential, no
/// account belonging to anybody — which is what lets a shell be driven, and looked at, before
/// a real mailbox is ever connected.
///
/// # Safety
/// `app` must be valid; `label` must point to `label_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_add_replayed_account(
    app: *mut SiftApp,
    label: *const u8,
    label_len: usize,
    out: *mut SiftId,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let id = layer(app)?.add_replayed_account(borrowed(label, label_len)?)?;
            Ok(SiftId::from_u128(id.as_u128()))
        })
    }
}

/// Discover an account's folders and walk its delta.
///
/// Folders first, because a delta needs somewhere to put what it finds and D-83 assigns local
/// identity on discovery rather than on first use.
///
/// **It returns at once; the walk runs on the layer's worker** — D-19, #49. What it found
/// arrives the way every delivery does, through D-48's hop, so a shell sees the same thing it
/// saw when this blocked, without its loop stopping for a provider in the meantime.
///
/// `Ok` means the sync is queued, not that it succeeded — and not that the label names an
/// account, which is only known where the sync runs. A failure is not returned from here.
/// What it changed about the account — that it needs authentication, say — reaches the shell
/// as a D-49 condition on the delivery that follows, the way the wheel's own failures do; a
/// transient one is tried again by the next fire. Asking again while a sync for the same
/// account is still queued asks once.
///
/// It does not take the session lock, so it does not wait on a sync already running.
///
/// # Safety
/// `app` must be valid; `label` must point to `label_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_sync_account(
    app: *mut SiftApp,
    label: *const u8,
    label_len: usize,
) -> SiftStatus {
    // SAFETY: the caller's obligation.
    guard(|| unsafe { layer(app)?.sync_account(borrowed(label, label_len)?) })
}
