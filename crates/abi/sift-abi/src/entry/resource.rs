use super::*;

use sift_layer::{ResourceAnswer, ResourceLoad};

/// What the broker said about one resource load.
///
/// Three answers, kept apart. "Sift refused this" and "this did not arrive" are different
/// facts, and FR-12 insists such pairs stay distinct — a reader that showed one as the other
/// would tell a person their mail was being censored, or that it was fine when it was not.
/// A transparent newtype rather than a C enum, deliberately.
///
/// cbindgen emits an enum as *both* a tagged `enum` and a `typedef`, and a Swift importer sees
/// two things with one name — which is ambiguous at the use site and cannot be disambiguated
/// without naming the module. A transparent wrapper with associated constants emits one
/// typedef and a set of `#define`s, which is unambiguous in every consumer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct SiftResourceAnswer(pub u32);

impl SiftResourceAnswer {
    /// The bytes are available.
    pub const BYTES: Self = Self(0);
    /// Deterministically refused, with a reason the reader can render.
    pub const BLOCKED: Self = Self(1);
    /// Could not be produced — a revoked token, a missing blob, a fabricated address.
    ///
    /// **Distinct from blocked, and the distinction is load-bearing.** "Sift refused this" and
    /// "this did not arrive" are different facts, and a fabricated or stale address resolving
    /// here is a defect being caught rather than a resource being refused.
    pub const UNAVAILABLE: Self = Self(2);
}

/// Resolve one address under the internal scheme.
///
/// **This is the body view's only channel out**, and it is a decision function rather than an
/// interception: N-1 leaves the view no network capability at all, so there is nothing to
/// intercept. A fabricated or stale address resolves to `Unavailable` rather than to nothing,
/// because a defect being caught and a resource being refused are different facts.
///
/// # Safety
/// `app` and `out` must be valid; `url` must point to `url_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_resolve_resource(
    app: *mut SiftApp,
    url: *const u8,
    url_len: usize,
    out: *mut SiftResourceAnswer,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let answer = layer(app)?.resolve_resource(borrowed(url, url_len)?)?;
            Ok(answer_code(answer))
        })
    }
}

const fn answer_code(answer: ResourceAnswer) -> SiftResourceAnswer {
    match answer {
        ResourceAnswer::Bytes => SiftResourceAnswer::BYTES,
        ResourceAnswer::Blocked => SiftResourceAnswer::BLOCKED,
        ResourceAnswer::Unavailable => SiftResourceAnswer::UNAVAILABLE,
    }
}

/// An allowed resource on its way to the body view. Opaque to a shell.
///
/// Owns everything the fetch needs and **nothing of the layer's**: no session, no pointer back
/// to the application, only a share of which way images are to leave. So a stream can be read on any thread, outlives nothing it depends on,
/// and is untouched by a shutdown that happens while it is being read — the layer's part ended
/// when the broker granted it.
#[derive(Debug)]
#[repr(C)]
pub struct SiftResourceStream {
    _private: [u8; 0],
}

/// Answer one address under the internal scheme and, where the answer is the bytes, hand back
/// a stream to read them from.
///
/// **Fast, and safe on the engine's own thread**: this is the decision and the grant, taken
/// under the session and nothing more. The fetch is [`sift_resource_begin`]'s, which the shell
/// calls off that thread — D-91's rule that the engine's delivery thread never waits on the
/// network.
///
/// `*out_stream` is set for `BYTES` and only then, and the shell owns it until it passes it to
/// [`sift_resource_close`]. For `BLOCKED` and `UNAVAILABLE` it is null.
///
/// # Safety
/// `app`, `out_answer` and `out_stream` must be valid; `url` must point to `url_len` bytes of
/// UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_resource_open(
    app: *mut SiftApp,
    url: *const u8,
    url_len: usize,
    out_answer: *mut SiftResourceAnswer,
    out_stream: *mut *mut SiftResourceStream,
) -> SiftStatus {
    unsafe {
        if out_answer.is_null() || out_stream.is_null() {
            return SiftStatus::Failed;
        }
        let mut stream = core::ptr::null_mut();
        let status = guard_out(out_answer, || {
            Ok(match layer(app)?.open_resource(borrowed(url, url_len)?)? {
                Ok(load) => {
                    stream = Box::into_raw(Box::new(load)).cast::<SiftResourceStream>();
                    SiftResourceAnswer::BYTES
                }
                Err(refused) => answer_code(refused),
            })
        });
        *out_stream = if status == SiftStatus::Ok {
            stream
        } else {
            core::ptr::null_mut()
        };
        status
    }
}

/// Fetch and validate a granted resource, and say what it is.
///
/// **Blocking** — D-134's delay, the slot wait, the connection, and D-29's header validation
/// all happen here, bounded by the delay's own longest and then the load's deadline — so a
/// shell calls it off the engine's thread. On success `*out_mime` is the media type **the
/// bytes** establish, never the one the server claimed, and is static. On failure the resource
/// was blocked or did not arrive, and the stream is finished: a shell answers the engine with a
/// failure, and closes it.
///
/// # Safety
/// `stream` must have come from [`sift_resource_open`] and not been closed, and no other call
/// may be using it; `out_mime` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_resource_begin(
    stream: *mut SiftResourceStream,
    out_mime: *mut SiftStr<'static>,
) -> SiftStatus {
    unsafe {
        guard_out(out_mime, || {
            // #262: blocking by contract, so never on the shell's loop. Inside the guard, so
            // a debug build's panic is a status rather than an unwind across the boundary,
            // and before the stream is read, so it does not depend on what was passed.
            sift_foundation::shell_loop::assert_off("sift_resource_begin");
            Ok(SiftStr::new(load(stream)?.begin()?))
        })
    }
}

/// Read the next bytes of a begun stream into `buf`. `*out_len` is zero at the end.
///
/// **Blocking**, like [`sift_resource_begin`]. A failure means the load ended without its
/// bytes — the document was revoked, the deadline passed, a bound was crossed by what arrived,
/// or the body ended early — and the bytes already handed over are to be discarded rather
/// than drawn: a truncated image shown as though it were whole is a lie told to the reader.
///
/// # Safety
/// As [`sift_resource_begin`]; `buf` must point to `buf_len` writable bytes and `out_len` must
/// be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_resource_read(
    stream: *mut SiftResourceStream,
    buf: *mut u8,
    buf_len: usize,
    out_len: *mut usize,
) -> SiftStatus {
    unsafe {
        guard_out(out_len, || {
            // #262: as `sift_resource_begin`.
            sift_foundation::shell_loop::assert_off("sift_resource_read");
            if buf.is_null() {
                return Err(Failed);
            }
            let load = load(stream)?;
            // SAFETY: the caller's obligation.
            load.read(core::slice::from_raw_parts_mut(buf, buf_len))
        })
    }
}

/// Release a stream, whatever state it is in. Closing null is not a failure.
///
/// This is what gives back the document's slot and drops the connection, so a shell closes
/// every stream it was handed — including one whose load it abandoned because the engine
/// stopped asking for it.
///
/// # Safety
/// `stream` must be null or have come from [`sift_resource_open`] and not been closed, and no
/// other call may be using it. It must not be used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_resource_close(stream: *mut SiftResourceStream) -> SiftStatus {
    guard(|| {
        if !stream.is_null() {
            // SAFETY: the caller's obligation — this pointer came from `Box::into_raw` in
            // `sift_resource_open` and is released exactly once, here.
            drop(unsafe { Box::from_raw(stream.cast::<ResourceLoad>()) });
        }
        Ok(())
    })
}

/// How many resource loads per document the broker lets run at once — L-29.
///
/// A shell that dispatches more than this onto its own threads has them wait inside
/// [`sift_resource_begin`] for a slot. That is correct and bounded, but a thread parked there
/// is a thread; a shell that queues its own work to this width parks none.
#[unsafe(no_mangle)]
pub extern "C" fn sift_resource_concurrency() -> u32 {
    sift_layer::resource_concurrency()
}

/// The one scheme a body view registers a handler for — N-1 and D-28.
///
/// A shell registers it with its web engine and **never with the operating system**, and MUST
/// NOT restate it: the addresses in a rendered document are written with this word, and a
/// handler registered under another serves none of them. `out` is static.
///
/// # Safety
/// `out` must be a valid writable pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_internal_scheme(out: *mut SiftStr<'static>) -> SiftStatus {
    unsafe { guard_out(out, || Ok(SiftStr::new(sift_layer::internal_scheme()))) }
}

/// N-1's per-load policy, in the content-blocker format both ports of the engine compile: every
/// scheme refused, and the internal one excepted.
///
/// A shell compiles it and installs it before a body view shows its first document. **One that
/// cannot compile it renders nothing**, and MUST NOT render without it. `out` is static.
///
/// # Safety
/// `out` must be a valid writable pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_body_view_rules(out: *mut SiftStr<'static>) -> SiftStatus {
    unsafe { guard_out(out, || Ok(SiftStr::new(sift_layer::body_view_rules()))) }
}

/// The state behind a stream handle.
///
/// # Safety
/// `stream` must be a live handle from [`sift_resource_open`] that no other call is using.
unsafe fn load<'a>(stream: *mut SiftResourceStream) -> Result<&'a mut ResourceLoad, Failed> {
    if stream.is_null() {
        return Err(Failed);
    }
    // SAFETY: the caller's obligation.
    Ok(unsafe { &mut *stream.cast::<ResourceLoad>() })
}

/// Borrow layer-owned text for as long as the document that owns it is open.
///
/// # Safety
/// The caller must not let the returned reference outlive the entry in `Layer::documents`
/// that owns it — which is what `sift_close_document` is for.
/// Borrow a caller's string, which is a pointer and a length and never NUL-terminated.
///
/// # Safety
/// `p` must point to `len` bytes, or be null.
pub(super) unsafe fn borrowed<'a>(p: *const u8, len: usize) -> Result<&'a str, Failed> {
    if p.is_null() {
        return Err(Failed);
    }
    // SAFETY: the caller's obligation.
    let bytes = unsafe { core::slice::from_raw_parts(p, len) };
    core::str::from_utf8(bytes).map_err(|_| Failed)
}

/// # Safety
/// The rows must live in layer-owned storage freed only by the call that tells the shell to
/// stop reading them.
pub(crate) unsafe fn extend_rows<T>(rows: &[T]) -> &'static [T] {
    // SAFETY: the caller's obligation.
    unsafe { &*(std::ptr::from_ref::<[T]>(rows)) }
}

pub(crate) unsafe fn extend(s: &str) -> &'static str {
    // SAFETY: the string lives in the layer's document table and is removed only by
    // `sift_close_document`, which is also what tells the shell to stop using it.
    unsafe { &*(std::ptr::from_ref::<str>(s)) }
}
