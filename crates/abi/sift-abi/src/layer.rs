//! What a C shell supplies at initialization, and what its pointer points at.
//!
//! The running layer itself is `sift-layer`, which knows nothing of C: here are the function
//! pointers it reaches a shell through ([`CHost`]) and the rows a shell was last lent
//! ([`Handle`]).
//!
//! The shell's obligation is one line: when [`SiftSchedule`] is called, arrange for
//! [`sift_run_scheduled`](crate::entry::sift_run_scheduled) to be called with that ticket on
//! the main loop, and return immediately. On macOS that is `DispatchQueue.main.async`.

mod chost;
mod handle;

pub(crate) use chost::CHost;
#[cfg(test)]
pub(crate) use handle::LentDocument;
pub(crate) use handle::{Handle, SearchResult};

/// Run a scheduled item. The shell calls this, on its main loop, with the ticket it was given.
pub type SiftRun = extern "C" fn(ticket: u64);

/// Arrange for `run(ticket)` to happen on the shell's main loop, and return immediately.
///
/// **It must not run it inline.** Running it inline would deliver a callback from inside the
/// call that produced it, which is the reentrancy D-48 forbids outright.
///
/// **It is called from any thread**, and that is the point of it: a sync finishes on the
/// layer's worker, and this is how its completion reaches the main loop. On macOS that is
/// `DispatchQueue.main.async`, which is safe from anywhere.
pub type SiftSchedule = extern "C" fn(context: *mut core::ffi::c_void, run: SiftRun, ticket: u64);

/// Arm a coalescing platform timer, and call `run(ticket)` on the main loop when it fires.
///
/// **The leeway is the whole point.** D-25 rejects the async runtime's own timer precisely
/// because it cannot tell the kernel "this may fire late, batch it with something else", and
/// that hint is the entire mechanism by which wakeups coalesce. A shell that ignores
/// `leeway_millis` and arms an exact timer satisfies this signature and fails NFR-11.
///
/// On macOS this is a dispatch source timer with an explicit leeway; on Linux, an
/// absolute-mode timer file descriptor.
///
/// **Called from any thread**, like [`SiftSchedule`]: the re-arm after a wheel fire happens
/// where the fire's work finished, which is the layer's worker.
pub type SiftArmTimer = extern "C" fn(
    context: *mut core::ffi::c_void,
    run: SiftRun,
    ticket: u64,
    delay_millis: u64,
    leeway_millis: u64,
);

/// What the layer needs from the shell that the host callbacks do not carry.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct SiftInit {
    /// The container the application's files live under — UTF-8, pointer and length.
    ///
    /// **The shell supplies it; the layer never computes one.** The container API is platform
    /// code, and D-1's economics rest on the core having no platform toolkit. Deriving a path
    /// from `$HOME` would also be wrong under both the macOS sandbox and Flatpak, and would
    /// give the test harness no way to ask for a scratch root.
    pub container_root: crate::repr::SiftStr<'static>,
    /// D-48's hop.
    pub schedule: SiftSchedule,
    pub schedule_context: *mut core::ffi::c_void,
    /// D-25's platform timer, armed by the shell on the layer's behalf.
    ///
    /// It shares `schedule_context`: both are the same shell object, and a second context
    /// would be a second thing to keep alive for no gain. The layer computes *when* from its
    /// own wheel; the shell owns the one thing only it can do, which is asking the platform
    /// for a timer that is allowed to fire late.
    pub arm_timer: SiftArmTimer,
    /// The OAuth clients this bundle was configured with, one `kind=client` per line — empty
    /// where there are none.
    ///
    /// **Keyed by the register's opaque kind string, never by a provider name.** D-12 keeps
    /// the name out of this boundary; a kind is a string the layer hands out through
    /// `sift_providers` and takes back, and a shell copies it from its bundle without reading
    /// it. One client per kind, because an identifier one identity platform issued means
    /// nothing to another. A kind with none is absent from the add-account choices.
    ///
    /// **Configuration, not a secret.** A public client's identifier appears in every
    /// authorization URL it generates, which is why PKCE exists; D-88 forbids an embedded
    /// secret outright. It is stated once, here, rather than repeated at every call, because
    /// the layer needs it for three things a shell should not be answering separately.
    ///
    /// Neither a kind nor a client identifier contains a newline or `=`, so this needs no
    /// escaping.
    pub oauth_clients: crate::repr::SiftStr<'static>,
    /// Every URI scheme this shell's bundle claims, separated by newlines — D-36 and D-109.
    ///
    /// **A fact, not a conclusion, and the difference is the bug this replaced.** The macOS
    /// shell used to pass a boolean saying the scheme was registered, hardcoded to true beside
    /// a comment asserting the Info.plist did it. A configuration shipped without the derived
    /// scheme, the layer was told otherwise, D-71's refusal could not fire, and the failure
    /// surfaced as a browser page after the user had granted consent.
    ///
    /// A bundle is what registers a scheme, so only a shell can report this. Deciding what it
    /// *means* — which scheme this client requires, and whether it is among them — is the
    /// layer's, where the derivation already lives and where one rule serves both shells.
    ///
    /// A URI scheme cannot contain a newline, so this needs no escaping.
    pub registered_schemes: crate::repr::SiftStr<'static>,
    /// D-35 and Q-20 — `1` where the shell lowered the core-dump limit to zero and read it back
    /// as zero, `0` otherwise, including where it did not try.
    ///
    /// **Measured by the shell, recorded by the layer.** The limit has to be lowered before
    /// anything else at launch, which is before the layer exists; the layer's part is writing
    /// the answer into NFR-55's log with the launch, so the readback is kept beside every
    /// later line rather than only on a panel nobody had open.
    pub core_dumps_disabled: u8,
}
