use super::*;

use sift_layer::model::{Attachment, Invitation, Link, Sealed, Unsubscribe, Warning, Withheld};

/// A rendered message body, as the reader receives it.
///
/// The strings point into layer-owned storage that lives until the document is closed, which
/// is longer than a delivery: the body view holds the HTML while it renders, and resolves
/// resources against the token afterwards.
#[derive(Debug)]
#[repr(C)]
pub struct SiftDocument<'a> {
    /// **Post-sanitization.** A raw provider payload never reaches a shell.
    pub html: SiftStr<'a>,
    /// D-28's per-document capability token. Every address in `html` is under it.
    pub token: SiftStr<'a>,
    /// Every position in the document that would fetch something, refused or not.
    ///
    /// Beside the refusal count rather than inferred from it: "three images, all three
    /// withheld" and "three images, one withheld" are different sentences, and only the pair
    /// distinguishes them.
    pub fetching_positions: u32,
    /// How many were refused. For the reader's **native** chrome — a count drawn inside the
    /// document is one a sender can counterfeit, and so is a control drawn inside it.
    pub blocked: u32,
    /// The longest, in seconds, that the images this document may load are held before they are
    /// asked for (D-134), or zero where nothing is held.
    ///
    /// For the reader's native chrome, for the reason `blocked` is. The hold is over by the
    /// time the body view finishes loading, so a shell stops saying so then.
    pub images_held_seconds: u32,
    /// How many navigation targets the body carries.
    pub links: u32,
    /// Whether "always load from this sender" has anything to key a durable allowance on.
    /// Where this is zero the control is **absent** rather than disabled: an allowance keyed
    /// on nothing applies to everyone, which is the opposite of what the control says.
    pub may_always_allow: u8,
    /// Whether FR-42's destination exists. Read it with [`sift_document_unsubscribe`].
    pub has_unsubscribe: u8,
    /// Whether the message is an invitation to an event — FR-45. Read it with
    /// [`sift_document_invitation`].
    pub has_invitation: u8,
    /// Nonzero where the body opened from the cache before its sender's FR-28 verdict was
    /// stored, so it was drawn under a null origin and the verdict is being read behind it
    /// (#269) — or where the filter engine a window opening builds was not ready yet, and the
    /// body was refused something for that alone (#120). Ask what either changes with
    /// [`sift_request_verdict`]: it is how a body drawn too early is refreshed.
    pub verifying: u8,
    /// D-39's *message is encrypted and unreadable* state: [`SIFT_SEALED_NONE`],
    /// [`SIFT_SEALED_ENCRYPTED`] or [`SIFT_SEALED_SIGNED`].
    ///
    /// Anything but none means `html` holds nothing of the message, and the reader shows the
    /// state in its place, in its own words (D-56). The raw source and the attachment list
    /// are read by message rather than through this document — [`sift_request_source`] and
    /// [`sift_request_attachments`] — so both still work.
    pub sealed: u32,
    /// The state's parameter: [`SIFT_SCHEME_SMIME`] or [`SIFT_SCHEME_OPENPGP`], and
    /// [`SIFT_SCHEME_UNKNOWN`] where nothing is sealed.
    pub scheme: u32,
}

/// The message's content is readable, and `html` is its body.
pub const SIFT_SEALED_NONE: u32 = 0;
/// The content is encrypted to a key Sift does not hold.
pub const SIFT_SEALED_ENCRYPTED: u32 = 1;
/// The content sits inside an opaque S/MIME signature Sift does not unwrap. **Not
/// encrypted**, and a shell that says it is misdescribes the message.
pub const SIFT_SEALED_SIGNED: u32 = 2;
/// No scheme is known.
pub const SIFT_SCHEME_UNKNOWN: u32 = 0;
/// S/MIME.
pub const SIFT_SCHEME_SMIME: u32 = 1;
/// OpenPGP.
pub const SIFT_SCHEME_OPENPGP: u32 = 2;

/// D-39's state and its scheme, as the two words [`SiftDocument`] carries.
pub(super) const fn sealed_words(sealed: Option<Sealed>) -> (u32, u32) {
    use sift_layer::model::{Scheme, Wrapper};
    match sealed {
        None => (SIFT_SEALED_NONE, SIFT_SCHEME_UNKNOWN),
        Some(s) => (
            match s.wrapper {
                Wrapper::Encrypted => SIFT_SEALED_ENCRYPTED,
                Wrapper::OpaqueSigned => SIFT_SEALED_SIGNED,
            },
            match s.scheme {
                Scheme::Smime => SIFT_SCHEME_SMIME,
                Scheme::OpenPgp => SIFT_SCHEME_OPENPGP,
            },
        ),
    }
}

/// One refused fetching position, and the rule that refused it.
///
/// The strings borrow from the open document and die with it.
#[derive(Debug)]
#[repr(C)]
pub struct SiftWithheld<'a> {
    /// Where it appeared, so the disclosure says *what* was lost rather than only how much.
    pub element: SiftStr<'a>,
    pub attribute: SiftStr<'a>,
    /// The address, decoded and bidi-stripped. Safe to render in native chrome.
    pub displayed: SiftStr<'a>,
    /// Why. Where no filter list is loaded this says so, rather than naming a rule that did
    /// not run — a user who believes a rule matched believes in a protection that is absent.
    pub rule: SiftStr<'a>,
}

impl SiftWithheld<'static> {
    /// # Safety
    /// The borrowed document must outlive every use of the result.
    pub(crate) unsafe fn of(w: &Withheld) -> Self {
        unsafe {
            Self {
                element: SiftStr::new(extend(&w.element)),
                attribute: SiftStr::new(extend(&w.attribute)),
                displayed: SiftStr::new(extend(&w.displayed)),
                rule: SiftStr::new(extend(&w.rule)),
            }
        }
    }
}

/// One navigation target, as FR-30 requires it be shown.
#[repr(C)]
pub struct SiftLink<'a> {
    /// Punycode-decoded and bidi-**stripped** — the opposite of what NFR-54 does to a display
    /// name, because a URL's component order carries meaning and prose's does not.
    pub displayed: SiftStr<'a>,
    /// What will actually be opened.
    pub target: SiftStr<'a>,
    /// The wrapper this was recovered from, or null where there was none. Never followed to
    /// find out where it goes — following it *is* the tracking event.
    pub wrapper: SiftStr<'a>,
    /// A `mailto:`, shown and reported as needing a mail handler rather than omitted.
    pub needs_a_mail_handler: u8,
}

impl SiftLink<'static> {
    /// # Safety
    /// The borrowed document must outlive every use of the result.
    pub(crate) unsafe fn of(l: &Link) -> Self {
        unsafe {
            Self {
                displayed: SiftStr::new(extend(&l.displayed)),
                target: SiftStr::new(extend(&l.target)),
                wrapper: l
                    .wrapper
                    .as_deref()
                    .map_or_else(SiftStr::null, |w| SiftStr::new(extend(w))),
                needs_a_mail_handler: u8::from(l.needs_a_mail_handler),
            }
        }
    }
}

/// An address can carry a token that names its recipient, so neither it nor the host that would
/// identify the list is in what a log or a panic can print.
impl core::fmt::Debug for SiftLink<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SiftLink")
            .field("wrapped", &!self.wrapper.is_null())
            .field("needs_a_mail_handler", &self.needs_a_mail_handler)
            .finish_non_exhaustive()
    }
}

/// FR-42's destination, and what its confirmation has to say of it (D-138).
#[repr(C)]
pub struct SiftUnsubscribe<'a> {
    /// The address, shown and opened as any other link is.
    pub link: SiftLink<'a>,
    /// The host the address names, for the confirmation to state alone: an address with a long
    /// path hides it. Worked out here, so a shell never reads an address for itself.
    pub host: SiftStr<'a>,
    /// Nonzero where the address is `http`: say the connection is not encrypted.
    pub unencrypted: u8,
    /// Nonzero where FR-28 attests nobody as the sender: warn that opening the address can tell
    /// them this one is in use.
    pub unattested: u8,
}

impl SiftUnsubscribe<'static> {
    /// # Safety
    /// The borrowed document must outlive every use of the result.
    pub(super) unsafe fn of(u: &Unsubscribe) -> Self {
        unsafe {
            Self {
                link: SiftLink::of(&u.link),
                host: SiftStr::new(extend(&u.host)),
                unencrypted: u8::from(u.unencrypted),
                unattested: u8::from(u.unattested),
            }
        }
    }
}

impl core::fmt::Debug for SiftUnsubscribe<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SiftUnsubscribe")
            .field("link", &self.link)
            .field("unencrypted", &self.unencrypted)
            .field("unattested", &self.unattested)
            .finish_non_exhaustive()
    }
}

/// The event an invitation describes — FR-45, for a native card above the body.
///
/// **Read-only.** Nothing on this boundary answers an invitation: a response is a message, and
/// Sift sends none. The strings are the sender's, normalized for chrome under NFR-54 and
/// bounded at L-25; each is null where the message states nothing.
#[derive(Debug)]
#[repr(C)]
pub struct SiftInvitation<'a> {
    /// [`SIFT_INVITATION_REQUEST`], [`SIFT_INVITATION_UPDATE`] or
    /// [`SIFT_INVITATION_CANCELLATION`].
    pub kind: u32,
    /// Nonzero where the event repeats, so the times are those of one occurrence.
    pub repeats: u8,
    pub title: SiftStr<'a>,
    pub location: SiftStr<'a>,
    /// The organizer's name, which is only a claim: shown beside the address and never alone
    /// where there is one.
    pub organizer_name: SiftStr<'a>,
    pub organizer_address: SiftStr<'a>,
    pub start: SiftMoment<'a>,
    /// The last moment, or for a whole day the last day, that the event covers. Of no form
    /// where the event states no end or ends as it starts.
    pub end: SiftMoment<'a>,
}

/// One of an event's times. The shell writes it out in the person's own locale (D-56).
#[derive(Debug)]
#[repr(C)]
pub struct SiftMoment<'a> {
    /// [`SIFT_MOMENT_NONE`], [`SIFT_MOMENT_INSTANT`], [`SIFT_MOMENT_DAY`] or
    /// [`SIFT_MOMENT_CLOCK`], which says how `millis` is read.
    pub form: u32,
    /// Milliseconds since the Unix epoch. Signed: a date before 1970 is a date.
    pub millis: i64,
    /// The zone a clock reading was named in. Null for every other form.
    pub zone: SiftStr<'a>,
}

/// An invitation to an event.
pub const SIFT_INVITATION_REQUEST: u32 = 0;
/// A change to an event already sent.
pub const SIFT_INVITATION_UPDATE: u32 = 1;
/// The event was cancelled.
pub const SIFT_INVITATION_CANCELLATION: u32 = 2;

/// No time is stated.
pub const SIFT_MOMENT_NONE: u32 = 0;
/// A point in time, shown in the person's own time zone.
pub const SIFT_MOMENT_INSTANT: u32 = 1;
/// A whole day, as its midnight in UTC. **Read in UTC**: a day is the same day in every zone.
pub const SIFT_MOMENT_DAY: u32 = 2;
/// A clock reading, as though it were UTC, in the zone `zone` names and the message does not
/// define — or, with no zone, on whatever clock the person reads it by.
pub const SIFT_MOMENT_CLOCK: u32 = 3;

impl SiftInvitation<'static> {
    /// # Safety
    /// The borrowed document must outlive every use of the result.
    pub(super) unsafe fn of(i: &Invitation) -> Self {
        use sift_layer::model::{ContentValue, InvitationKind as Kind, Moment, When};
        let words = |value: &Option<ContentValue>| {
            value.as_ref().map_or_else(SiftStr::null, |v| {
                SiftStr::new(unsafe { extend(v.as_str()) })
            })
        };
        let moment = |when: &Option<When>| SiftMoment {
            form: match when.as_ref().map(|w| &w.moment) {
                None => SIFT_MOMENT_NONE,
                Some(Moment::Instant(_)) => SIFT_MOMENT_INSTANT,
                Some(Moment::Day(_)) => SIFT_MOMENT_DAY,
                Some(Moment::Local { .. }) => SIFT_MOMENT_CLOCK,
            },
            millis: when.as_ref().map_or(0, |w| w.moment.millis()),
            zone: when.as_ref().map_or_else(SiftStr::null, |w| words(&w.zone)),
        };
        Self {
            kind: match i.kind {
                Kind::Request => SIFT_INVITATION_REQUEST,
                Kind::Update => SIFT_INVITATION_UPDATE,
                Kind::Cancellation => SIFT_INVITATION_CANCELLATION,
            },
            repeats: u8::from(i.repeats),
            title: words(&i.title),
            location: words(&i.location),
            organizer_name: words(&i.organizer_name),
            organizer_address: words(&i.organizer_address),
            start: moment(&i.start),
            end: moment(&i.end),
        }
    }
}

/// One attachment, as FR-10 lists it. Nothing here has been downloaded.
#[derive(Debug)]
#[repr(C)]
pub struct SiftAttachment<'a> {
    /// The identifier a save takes. Opaque above the adapter.
    pub part: SiftStr<'a>,
    /// What the sender declared. Advisory, and one of three sources.
    pub media_type: SiftStr<'a>,
    /// The sender's name, normalized for chrome under NFR-54.
    pub display_name: SiftStr<'a>,
    /// The name a save would derive under NFR-53. Shown beside the sender's where they
    /// differ, because a name that changed silently is one the user did not agree to.
    pub file_name: SiftStr<'a>,
    /// What the provider says it costs. Advisory: L-13 bounds what is transferred.
    pub declared_size: u64,
    /// [`SIFT_WARN_DECLARED`], [`SIFT_WARN_EXTENSION`] and [`SIFT_WARN_DISAGREES`], or-ed.
    /// Non-zero means FR-10's explicit warning is required before opening.
    pub warning: u32,
}

/// The declared media type is an executable one.
pub const SIFT_WARN_DECLARED: u32 = 1;
/// The name ends in an extension the platform will execute. **This is the source that decides
/// what actually happens**, and the one a type check never sees.
pub const SIFT_WARN_EXTENSION: u32 = 2;
/// The sources disagree, which FR-10 makes suspicious in its own right: a sender who labels
/// an executable as a document has said something about their intent.
pub const SIFT_WARN_DISAGREES: u32 = 4;

pub(super) const fn warning_bits(w: Warning) -> u32 {
    (if w.declared { SIFT_WARN_DECLARED } else { 0 })
        | (if w.extension { SIFT_WARN_EXTENSION } else { 0 })
        | (if w.disagrees { SIFT_WARN_DISAGREES } else { 0 })
}

impl SiftAttachment<'static> {
    /// # Safety
    /// The borrowed listing must outlive every use of the result.
    pub(super) unsafe fn of(a: &Attachment) -> Self {
        unsafe {
            Self {
                part: SiftStr::new(extend(&a.part)),
                media_type: SiftStr::new(extend(&a.media_type)),
                display_name: SiftStr::new(extend(a.display_name.as_str())),
                file_name: SiftStr::new(extend(&a.file_name)),
                declared_size: a.declared_size,
                warning: warning_bits(a.warning),
            }
        }
    }
}

/// One message's list row, by identity alone — FR-23's activation.
///
/// **What makes a message addressable from a cold start.** A notification carries identifiers
/// and nothing else across a relaunch, and a reader needs the row a list would have handed it:
/// subject and sender to title the window, attachments to show. With no window there is no
/// list to find it in, so the shell asks here.
///
/// The row is read through D-51's overlay like the list's, so a message put away since the
/// notification was posted — or removed by the server — is `Failed`, and the shell opens
/// Sift rather than a reader over something the list no longer shows. The strings are held by
/// the layer until the next call.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_message_row(
    app: *mut SiftApp,
    message: SiftId,
    out: *mut SiftMessageRow<'static>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let handle = handle(app)?;
            let row = handle.layer.message_row(message.message())?;
            let mut held = handle.looked_up.lock()?;
            // SAFETY: the row borrows from `looked_up`, which only the next call to this
            // function replaces — the lifetime the documentation above gives the shell.
            Ok(extend_row(row_of(held.insert(row))))
        })
    }
}

/// The thread a message belongs to, oldest first — D-54's native rows (#199).
///
/// What a shell draws beneath a row it expands: every message of that row's thread, the row
/// itself among them, read through D-51's overlay like the list. Each record is a list row,
/// so a shell draws a member with the code that draws the list. A message that is its own
/// thread lists itself; one no account holds lists nothing. At most `limit` rows are read.
///
/// The rows and their text are held by the layer until the next call replaces them. Whether a
/// thread is shown open is the shell's own state: nothing here records it.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_thread_rows(
    app: *mut SiftApp,
    message: SiftId,
    limit: u32,
    out: *mut SiftRows<'static, SiftMessageRow<'static>>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let handle = handle(app)?;
            handle
                .thread
                .lend(handle.layer.thread_rows(message.message(), limit)?, row_of)
        })
    }
}
