use super::*;

use sift_layer::model::OpenRefusal;

/// Which step refused the launch's open — #231. What the shell words the startup alert from,
/// and nothing a person wrote: D-56 leaves every word to the shell.
///
/// A `#[repr(transparent)]` newtype with constants rather than a C enum, for the reason
/// [`SiftJunkReporting`] is one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct SiftOpenRefusal(pub u32);

impl SiftOpenRefusal {
    /// The open was not refused, or has not been answered.
    pub const NONE: Self = Self(0);
    /// The container's directory could not be made.
    pub const ROOT: Self = Self(1);
    /// The credential store could not be read, or held no usable installation secret (D-71).
    pub const CREDENTIAL_STORE: Self = Self(2);
    /// The registry — the record of which accounts exist — did not open, did not authenticate
    /// under the installation secret, or could not be read.
    pub const REGISTRY: Self = Self(3);
    /// An account's key could not be read.
    pub const ACCOUNT_KEY: Self = Self(4);
    /// An account's own files did not open or authenticate (D-73), or could not be read.
    pub const ACCOUNT_STORE: Self = Self(5);
    /// An account's journal could not be read back into its queue.
    pub const JOURNAL: Self = Self(6);

    const fn of(refusal: OpenRefusal) -> Self {
        match refusal {
            OpenRefusal::Root => Self::ROOT,
            OpenRefusal::CredentialStore => Self::CREDENTIAL_STORE,
            OpenRefusal::Registry => Self::REGISTRY,
            OpenRefusal::AccountKey => Self::ACCOUNT_KEY,
            OpenRefusal::AccountStore => Self::ACCOUNT_STORE,
            OpenRefusal::Journal => Self::JOURNAL,
        }
    }
}

/// The launch's refused open, as [`sift_open_refusal`] reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct SiftOpenRefused {
    /// Which step refused.
    pub reason: SiftOpenRefusal,
    /// Whether [`sift_request_set_aside_registry`] would be taken: the registry refused, and
    /// no account's files are beside it, so setting it aside loses nothing. Never set for any
    /// other reason.
    pub can_set_aside: u8,
}

/// Why the launch's open was refused — #231.
///
/// Read after [`sift_request_open`], or [`sift_request_set_aside_registry`], answered
/// [`SiftStatus::Failed`]: the answer carries no reason, and this is where the alert finds
/// one. [`SiftOpenRefusal::NONE`] where the open has not been refused.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_open_refusal(
    app: *mut SiftApp,
    out: *mut SiftOpenRefused,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            Ok(layer(app)?.open_refusal()?.map_or(
                SiftOpenRefused {
                    reason: SiftOpenRefusal::NONE,
                    can_set_aside: 0,
                },
                |(reason, can_set_aside)| SiftOpenRefused {
                    reason: SiftOpenRefusal::of(reason),
                    can_set_aside: u8::from(can_set_aside),
                },
            ))
        })
    }
}

/// #231's way forward from a registry the launch could not open: rename it, with the engine's
/// files beside it, to `installation.registry.unreadable-<seconds>`, then open the container
/// again — on the layer's worker, answered through `callback` like [`sift_request_open`].
///
/// **Never deletes anything.** The registry is renamed in place and kept, and only while no
/// account's files are in the container: the registry is the one record of them, and a fresh
/// one beside them would make them files nobody can open. The worker checks that again before
/// it renames, so an account file that appeared since the refusal is still refused.
///
/// `Ok` once the container is open, empty of accounts, and the rest of the launch can follow;
/// `Failed` where nothing was set aside or the open that followed was refused too —
/// [`sift_open_refusal`] then says why. `Failed` from this call itself means the open was not
/// refused at the registry with nothing to lose, or the layer is shutting down.
///
/// # Safety
/// `app` and `ticket` must be valid; `context` must stay valid until the callback for this
/// ticket has returned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_request_set_aside_registry(
    app: *mut SiftApp,
    callback: SiftAnswerCallback,
    context: *mut c_void,
    ticket: *mut u64,
) -> SiftStatus {
    unsafe {
        guard_out(ticket, || {
            layer(app)?.request_set_aside_registry(answered(callback, context))
        })
    }
}
