use super::*;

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
            if url.is_null() {
                return Err(());
            }
            let bytes = core::slice::from_raw_parts(url, url_len);
            let address = core::str::from_utf8(bytes).map_err(|_| ())?;
            let Some(layer) = layer(app) else {
                return Err(());
            };
            let answer = {
                let mut session = layer.session.lock().map_err(|_| ())?;
                session.app_mut().resolve_resource(address, None)
            };
            Ok(answer_code(&answer))
        })
    }
}

fn answer_code(answer: &sift_broker::broker::Answer) -> SiftResourceAnswer {
    match answer {
        sift_broker::broker::Answer::Bytes { .. } => SiftResourceAnswer::BYTES,
        sift_broker::broker::Answer::Blocked(_) => SiftResourceAnswer::BLOCKED,
        sift_broker::broker::Answer::Unavailable(_) => SiftResourceAnswer::UNAVAILABLE,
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

/// Where one stream is. Behind [`SiftResourceStream`].
pub(super) enum Fetching {
    /// Decided and granted, with where to read which way it leaves when it does (D-135);
    /// nothing is on the wire yet.
    Granted(
        sift_broker::broker::Grant,
        sift_app::document::proxied::ImageRoute,
    ),
    /// Validated, with bytes to hand out.
    Open(Box<sift_app::document::ResourceStream>),
    /// Ended, one way or the other. Every later call fails.
    Finished,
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
            let address = borrowed(url, url_len)?;
            let layer = layer(app).ok_or(())?;
            let granted = {
                let mut session = layer.session.lock().map_err(|_| ())?;
                let app = session.app_mut();
                app.grant_resource(address)
                    .map(|grant| (grant, app.image_route()))
            };
            Ok(match granted {
                Ok((grant, route)) => {
                    if grant.is_held() {
                        // D-134: the end of the delay may be sooner than the next poll.
                        crate::layer::hasten_timer(layer);
                    }
                    stream = Box::into_raw(Box::new(Fetching::Granted(grant, route)))
                        .cast::<SiftResourceStream>();
                    SiftResourceAnswer::BYTES
                }
                Err(refused) => answer_code(&refused),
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
            // a debug build's panic is a status rather than an unwind across the boundary.
            sift_foundation::shell_loop::assert_off("sift_resource_begin");
            let fetching = fetching(stream)?;
            let Fetching::Granted(grant, route) = core::mem::replace(fetching, Fetching::Finished)
            else {
                return Err(());
            };
            let open = sift_app::document::fetch_resource(grant, route).map_err(|_| ())?;
            let mime = open.format().mime();
            *fetching = Fetching::Open(Box::new(open));
            Ok(SiftStr::new(mime))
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
            if buf.is_null() || buf_len == 0 {
                return Err(());
            }
            let fetching = fetching(stream)?;
            let Fetching::Open(open) = fetching else {
                return Err(());
            };
            // SAFETY: the caller's obligation.
            let buf = core::slice::from_raw_parts_mut(buf, buf_len);
            match open.read(buf) {
                Ok(n) => {
                    if n == 0 {
                        // Ended: the connection and the slot go now, not at close.
                        *fetching = Fetching::Finished;
                    }
                    Ok(n)
                }
                Err(_) => {
                    *fetching = Fetching::Finished;
                    Err(())
                }
            }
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
            drop(unsafe { Box::from_raw(stream.cast::<Fetching>()) });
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
    u32::try_from(sift_foundation::limits::L29_DOC_CONCURRENCY).unwrap_or(u32::MAX)
}

/// The state behind a stream handle.
///
/// # Safety
/// `stream` must be a live handle from [`sift_resource_open`] that no other call is using.
unsafe fn fetching<'a>(stream: *mut SiftResourceStream) -> Result<&'a mut Fetching, ()> {
    if stream.is_null() {
        return Err(());
    }
    // SAFETY: the caller's obligation.
    Ok(unsafe { &mut *stream.cast::<Fetching>() })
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
pub(super) unsafe fn borrowed<'a>(p: *const u8, len: usize) -> Result<&'a str, ()> {
    if p.is_null() {
        return Err(());
    }
    // SAFETY: the caller's obligation.
    let bytes = unsafe { core::slice::from_raw_parts(p, len) };
    core::str::from_utf8(bytes).map_err(|_| ())
}

/// # Safety
/// The rows must live in layer-owned storage freed only by the call that tells the shell to
/// stop reading them.
pub(super) unsafe fn extend_rows<T>(rows: &[T]) -> &'static [T] {
    // SAFETY: the caller's obligation.
    unsafe { &*(std::ptr::from_ref::<[T]>(rows)) }
}

pub(super) unsafe fn extend(s: &str) -> &'static str {
    // SAFETY: the string lives in the layer's document table and is removed only by
    // `sift_close_document`, which is also what tells the shell to stop using it.
    unsafe { &*(std::ptr::from_ref::<str>(s)) }
}
