/*
 * Sift's C ABI — D-17's boundary.
 *
 * GENERATED FROM crates/abi/sift-abi. Do not edit.
 *
 * This file is committed deliberately. Committing generated output is widely disliked, and
 * D-60 accepts the dislike for two reasons: it keeps the Swift target independent of the
 * Rust toolchain in day-to-day shell work, and it makes every addition to the boundary
 * visible in review — which is what lets D-17's tripwire actually trip.
 *
 * Regenerating in CI and finding a difference fails the build.
 */


#ifndef SIFT_ABI_H
#define SIFT_ABI_H



#include <stdarg.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>

/**
 * Nothing about the account needs attention.
 */
#define SIFT_ACCOUNT_ATTENTION_NONE 0

/**
 * A change stopped being tried: quarantined under NFR-48, or expired under L-17.
 */
#define SIFT_ACCOUNT_ATTENTION_FAILED_CHANGE 1

/**
 * D-110: changes are queued on an account Sift is only watching, so none is sent.
 */
#define SIFT_ACCOUNT_ATTENTION_HELD_WHILE_WATCHING 2

/**
 * Both of the above. Neither is to be said in place of the other.
 */
#define SIFT_ACCOUNT_ATTENTION_BOTH 3

/**
 * The account's server is not unreachable.
 */
#define SIFT_UNREACHABLE_NONE 0

/**
 * The server's host name did not resolve — a mistyped address, or a name only a VPN or
 * another network resolves.
 */
#define SIFT_UNREACHABLE_NAME_UNRESOLVED 1

/**
 * The name resolved and no address it named accepted a connection: refused, or timed out.
 */
#define SIFT_UNREACHABLE_NO_ADDRESS_ANSWERED 2

/**
 * A connection was made and dropped before the server answered, at a point none of the
 * values below names: the request could not be written, reading the answer failed, or an
 * answer began and broke off.
 */
#define SIFT_UNREACHABLE_NO_ANSWER 3

/**
 * A connection was made and the secure connection over it could not be set up — a protocol
 * the server would not agree to, or a close during the handshake. The certificate was not the
 * cause; that is [`SIFT_UNREACHABLE_CERTIFICATE_UNTRUSTED`] (#284).
 */
#define SIFT_UNREACHABLE_SECURE_CONNECTION_FAILED 4

/**
 * The server closed or reset the connection without sending any answer (#284).
 */
#define SIFT_UNREACHABLE_CLOSED_WITHOUT_ANSWER 5

/**
 * The request was sent and no answer began before the transport stopped waiting (#284).
 */
#define SIFT_UNREACHABLE_NO_ANSWER_IN_TIME 6

/**
 * The certificate the server presented is not trusted by this machine, so nothing was sent
 * (#405). It may have expired, name another host, be private to the server, or belong to
 * something on the network that inspects secure connections; which is not known.
 */
#define SIFT_UNREACHABLE_CERTIFICATE_UNTRUSTED 7

/**
 * The account's server has not refused it.
 */
#define SIFT_REFUSED_NONE 0

/**
 * The provider's API is turned off for the application Sift signs in as — the application's
 * switch, not the person's.
 */
#define SIFT_REFUSED_SERVICE_DISABLED 1

/**
 * Refused for another stated reason, such as a policy on the account.
 */
#define SIFT_REFUSED_OTHER 2

/**
 * The server accepted the sign-in, and the account was added.
 */
#define SIFT_SIGN_IN_ADDED 0

/**
 * The server's host name did not resolve — a typing mistake, or a name only a VPN or another
 * network resolves.
 */
#define SIFT_SIGN_IN_NAME_UNRESOLVED 1

/**
 * The name resolved and no connection could be made, or it ended before an answer.
 */
#define SIFT_SIGN_IN_UNREACHABLE 2

/**
 * The server's certificate is not trusted by the platform (D-30).
 */
#define SIFT_SIGN_IN_CERTIFICATE_UNTRUSTED 3

/**
 * Something answered, but not as a mail server of the kind chosen.
 */
#define SIFT_SIGN_IN_NOT_A_SERVER 4

/**
 * The server refused the user name and password.
 */
#define SIFT_SIGN_IN_PASSWORD_REFUSED 5

/**
 * The server answered with trouble of its own, or asked for time.
 */
#define SIFT_SIGN_IN_SERVER_TROUBLE 6

/**
 * The server accepted the sign-in, and the account or its password could not be stored.
 */
#define SIFT_SIGN_IN_NOT_STORED 7

/**
 * Anything else.
 */
#define SIFT_SIGN_IN_FAILED 8

/**
 * Sift's own store.
 */
#define SIFT_SOURCE_LOCAL 0

/**
 * The provider's search found it and Sift's own index did not — usually a word in a body
 * nobody has opened. Only [`sift_search_server`]'s answer carries it; the label exists
 * because a merge that does not distinguish the two is the mistake FR-21 is about.
 */
#define SIFT_SOURCE_SERVER 1

/**
 * An operator whose value is any text — a name, an address, a word.
 */
#define SIFT_QUERY_VALUES_TEXT 0

/**
 * An operator whose value is one of the words in its `choices`, and nothing else.
 */
#define SIFT_QUERY_VALUES_ONE_OF 1

/**
 * An operator whose value is a date, written `YYYY-MM-DD`.
 */
#define SIFT_QUERY_VALUES_DATE 2

/**
 * An operator whose value is a folder: its role (`inbox`) or its name, quoted where it has
 * spaces — the names [`sift_folders`] lists.
 */
#define SIFT_QUERY_VALUES_FOLDER 3

/**
 * A word, searched for everywhere.
 */
#define SIFT_TOKEN_TEXT 0

/**
 * A quoted phrase.
 */
#define SIFT_TOKEN_PHRASE 1

/**
 * An operator and a value it accepts.
 */
#define SIFT_TOKEN_OPERATOR 2

/**
 * An operator with nothing after its colon — a query still being typed, searched as the word.
 */
#define SIFT_TOKEN_NEEDS_VALUE 3

/**
 * `name:value` where `name` is no operator: searched as text.
 */
#define SIFT_TOKEN_UNKNOWN_OPERATOR 4

/**
 * An operator with a value it does not accept (`is:flagged`, `before:yesterday`): searched
 * as text.
 */
#define SIFT_TOKEN_UNACCEPTED_VALUE 5

/**
 * An opening quote with no closing one: the words after it are searched as words.
 */
#define SIFT_TOKEN_UNCLOSED_QUOTE 6

/**
 * A usable path.
 */
#define SIFT_REACH_ONLINE 0

/**
 * A path that carries packets but not to the provider — D-96.
 */
#define SIFT_REACH_PORTAL 1

/**
 * A path that is up but restricted — one that needs a connection brought up first, say.
 */
#define SIFT_REACH_LIMITED 2

/**
 * No path at all.
 */
#define SIFT_REACH_OFFLINE 3

#define SIFT_LINK_WIRED 0

#define SIFT_LINK_WIFI 1

#define SIFT_LINK_CELLULAR 2

#define SIFT_LINK_TETHERED 3

#define SIFT_LINK_VPN 4

/**
 * A report, not a failure: D-14's *when nothing resolves, report unknown*.
 */
#define SIFT_LINK_UNKNOWN 5

#define SIFT_METERED_YES 0

#define SIFT_METERED_NO 1

#define SIFT_METERED_UNKNOWN 2

/**
 * D-58's tiers, as [`sift_network_tier`] reports them.
 */
#define SIFT_TIER_UNRESTRICTED 0

#define SIFT_TIER_CONSERVATIVE 1

#define SIFT_TIER_MINIMAL 2

#define SIFT_TIER_OFFLINE_PORTAL 3

#define SIFT_TIER_OFFLINE_NO_PATH 4

#define SIFT_TIER_PAUSED 5

/**
 * [`sift_network_override`]'s answer where the user has given this network no tier, and
 * [`sift_set_network_override`]'s argument for handing it back to detection.
 */
#define SIFT_OVERRIDE_NONE 100

/**
 * [`sift_network_override`]'s answer where the network last reported has no identity, so no
 * answer could be remembered for it — a shell offers no override there.
 */
#define SIFT_OVERRIDE_UNAVAILABLE 101

/**
 * A boolean.
 */
#define SIFT_SETTING_FLAG 0

/**
 * A count, a byte budget, or a duration in milliseconds. The unit is the setting's.
 */
#define SIFT_SETTING_NUMBER 1

#define SIFT_SETTING_TEXT 2

/**
 * [`sift_reader_attention`]: the whole document finished loading in the body view.
 */
#define SIFT_ATTENTION_RENDERED 0

/**
 * [`sift_reader_attention`]: the reader moved to another message, or closed.
 */
#define SIFT_ATTENTION_LEFT 1

/**
 * [`sift_reader_attention`]: the reader's window resigned key.
 */
#define SIFT_ATTENTION_UNFOCUSED 2

/**
 * [`sift_reader_attention`]: the reader's window became key.
 */
#define SIFT_ATTENTION_FOCUSED 3

/**
 * The message's content is readable, and `html` is its body.
 */
#define SIFT_SEALED_NONE 0

/**
 * The content is encrypted to a key Sift does not hold.
 */
#define SIFT_SEALED_ENCRYPTED 1

/**
 * The content sits inside an opaque S/MIME signature Sift does not unwrap. **Not
 * encrypted**, and a shell that says it is misdescribes the message.
 */
#define SIFT_SEALED_SIGNED 2

/**
 * No scheme is known.
 */
#define SIFT_SCHEME_UNKNOWN 0

/**
 * S/MIME.
 */
#define SIFT_SCHEME_SMIME 1

/**
 * OpenPGP.
 */
#define SIFT_SCHEME_OPENPGP 2

/**
 * An invitation to an event.
 */
#define SIFT_INVITATION_REQUEST 0

/**
 * A change to an event already sent.
 */
#define SIFT_INVITATION_UPDATE 1

/**
 * The event was cancelled.
 */
#define SIFT_INVITATION_CANCELLATION 2

/**
 * No time is stated.
 */
#define SIFT_MOMENT_NONE 0

/**
 * A point in time, shown in the person's own time zone.
 */
#define SIFT_MOMENT_INSTANT 1

/**
 * A whole day, as its midnight in UTC. **Read in UTC**: a day is the same day in every zone.
 */
#define SIFT_MOMENT_DAY 2

/**
 * A clock reading, as though it were UTC, in the zone `zone` names and the message does not
 * define — or, with no zone, on whatever clock the person reads it by.
 */
#define SIFT_MOMENT_CLOCK 3

/**
 * The declared media type is an executable one.
 */
#define SIFT_WARN_DECLARED 1

/**
 * The name ends in an extension the platform will execute. **This is the source that decides
 * what actually happens**, and the one a type check never sees.
 */
#define SIFT_WARN_EXTENSION 2

/**
 * The sources disagree, which FR-10 makes suspicious in its own right: a sender who labels
 * an executable as a document has said something about their intent.
 */
#define SIFT_WARN_DISAGREES 4

/**
 * The result of every entry point.
 *
 * **No entry point encodes failure in its return value's domain.** Sentinel returns,
 * null-means-error, and a thread-local last-error are all excluded — the first two make
 * the failure case indistinguishable from a legal value at some point in the future, and
 * the third makes it depend on which thread asked.
 *
 * The status distinguishes **three** things rather than two, and the third is the point:
 * a caught panic is its own value, everywhere. D-47 catches panics at each pipeline stage
 * and no unwind may cross this boundary, so the shell has to be able to tell "this failed
 * in a way the design anticipated" from "this failed in a way it did not". Collapsing
 * them would make every panic look like an ordinary parse failure, which D-47 forbids
 * explicitly. A fourth, [`SiftStatus::Busy`], is a call refused rather than failed: the
 * shell asks again, which it does not do after a failure. A fifth,
 * [`SiftStatus::Throttled`], is the provider's refusal rather than the layer's, with a delay.
 */
typedef enum {
  /**
   * The call succeeded and any out-parameters have been written.
   */
  Ok = 0,
  /**
   * The call failed in an identified way. The identified state is delivered separately;
   * **a failure crossing this boundary is a state, never a message**.
   */
  Failed = 1,
  /**
   * A panic was caught at this entry point. Out-parameters are not written.
   *
   * Counted against the subsystem whose tag was current, per D-24, and never absorbed
   * as an ordinary failure.
   */
  Panicked = 2,
  /**
   * The account the call needs is talking to its provider on the worker's behalf, so
   * nothing was done and out-parameters are not written — D-122.
   *
   * **Refused rather than waited for**, because every entry point that returns this is
   * called from the shell's main loop, and the job holding the account may take a sync's
   * whole turn. It is not a failure: asking again succeeds once the account is back, and
   * the layer says when that is through the `account_returned` host callback (D-67).
   */
  Busy = 3,
  /**
   * The provider asked Sift to wait before asking again — a throttle, or a service that
   * said it is unavailable for a stated time (#258). Carried beside the delay it asked for
   * by the answers that can meet it; the shell asks again after that delay, which it does
   * not do after a failure.
   */
  Throttled = 4,
} SiftStatus;

/**
 * An opaque pointer the shell supplies at registration and receives back with every
 * callback. The layer never dereferences it.
 */
typedef void *HostContext;

/**
 * An identifier, as sixteen big-endian bytes.
 *
 * D-78's local identity is 128 bits, and **C has no portable 128-bit integer type** — so it
 * crosses as bytes. That is not a workaround: the identity was already defined big-endian
 * *so that lexicographic byte order is numeric order is time order*, because the value is an
 * index key in every account database. The same property is what lets a shell compare two of
 * these with `memcmp` and get D-55's tiebreak.
 *
 * D-78 records the cost this is part of: the width is paid in every index, every foreign
 * reference, **and every row crossing this boundary** — for a property only the
 * unified-inbox merge needs, and D-4 concedes that is the feature to cut.
 */
typedef struct {
  uint8_t bytes[16];
} SiftId;

/**
 * A UTF-8 string, as a pointer and a length.
 *
 * **Never NUL-terminated, and the length is authoritative** — nothing on this boundary
 * scans for a terminator. Two consequences the shells depend on:
 *
 * - **Every truncation on this boundary is one the presentation layer performed
 *   deliberately**, under a bound in `limits.md`. None is a property of the encoding. A
 *   NUL-terminated representation would let an embedded NUL — which a sender can put in a
 *   header — truncate a subject at a point nobody chose, which is precisely the
 *   attacker-chooses-the-cut problem the limits register rejects for documents.
 * - **Validity is established once**, where normalization happens, and is not re-checked
 *   by the shell.
 *
 * # Safety
 *
 * Valid only for the duration of the call or callback that delivered it.
 */
typedef struct {
  const uint8_t *ptr;
  size_t len;
} SiftStr;

/**
 * A message row, as the list receives it.
 *
 * **Fixed layout, and the text fields are pointers into layer-owned storage valid for the
 * duration of the delivery.** A shell that needs a value beyond the callback copies it.
 *
 * D-66 excluded the alternative arithmetically: FR-6's ten fields against NFR-6's
 * 10,000-row fling is a hundred thousand boundary crossings per fling, versus one delivery.
 */
typedef struct {
  /**
   * D-78's local identity. Stable for as long as the message exists in that account, and
   * therefore usable as a key for selection, undo rendering and notification
   * click-through.
   */
  SiftId id;
  SiftId account;
  /**
   * Server-assigned received time — what D-55 orders on.
   */
  uint64_t received_millis;
  /**
   * The sender's `Date` header. **Displayed only.**
   */
  uint64_t origination_millis;
  /**
   * Normalized under NFR-54 before it got here. Validity is established once, where
   * normalization happens, and is **not re-checked by the shell**.
   */
  SiftStr sender;
  SiftStr subject;
  SiftStr snippet;
  uint8_t unread;
  uint8_t flagged;
  uint8_t has_attachments;
  /**
   * Marked rather than joined — D-4.
   */
  uint8_t duplicate_across_accounts;
  /**
   * D-38's correction (#334): the provider refused one of Sift's own writes to this
   * message, and the refusal put the row back where the server has it. Non-zero until the
   * reader has rendered the message (`SIFT_ATTENTION_RENDERED`) or a gesture changes it
   * again; one that finds it already as asked leaves the mark (#476). A flag rather than
   * words: the shell marks the row in its own terms, by a means reduced motion does not
   * suppress (D-56).
   */
  uint8_t corrected;
  uint32_t thread_count;
} SiftMessageRow;

/**
 * A contiguous, borrowed array of fixed-layout records.
 *
 * The alternative — an opaque row handle with a per-field accessor — was excluded
 * arithmetically rather than on taste. FR-6's list row carries about ten fields, and
 * NFR-6 requires 60 fps with **zero dropped frames over a 10,000-row fling**. That is a
 * hundred thousand boundary crossings per fling, against one delivery.
 *
 * # Safety
 *
 * Borrowed for the duration of the delivery. Each record's text fields are [`SiftStr`]
 * pointing into layer-owned storage with the same lifetime.
 */
typedef struct {
  const SiftMessageRow *ptr;
  size_t len;
} SiftRows_SiftMessageRow;

/**
 * Where a gesture that is carried out in steps has got to. A closed set of values rather than a
 * C enum, for the reason [`SiftJunkReporting`](super::SiftJunkReporting) is one.
 */
typedef uint32_t SiftGestureStage;
#define SiftGestureStage_RUNNING 0
/**
 * It did what was asked of it, and `skipped` is what it left. `enqueued` is zero where every
 * message was already so, which is not a failure.
 */
#define SiftGestureStage_FINISHED 1
/**
 * It changed nothing it was to change: it was not available over the whole selection, or
 * nothing of it could be recorded. The gesture before it can still be undone.
 */
#define SiftGestureStage_REFUSED 2

/**
 * How far a gesture carried out in steps has got, or how it ended — D-156.
 */
typedef struct {
  SiftGestureStage stage;
  /**
   * What it does, or where `undoing` is set what it is taking back. A `'static` name from the
   * register, like [`SiftUndoable`](super::SiftUndoable)'s.
   */
  SiftStr intent;
  uint8_t undoing;
  /**
   * How many messages it has finished with, of `total`. Zero while the selection is still
   * being checked, when nothing has been changed.
   */
  uint32_t done;
  uint32_t total;
  /**
   * How many messages' changes were recorded. Zero until it ends.
   */
  uint32_t enqueued;
  /**
   * How many were to be changed and were left as they were. Zero until it ends. The rest of
   * `total` was already as asked (FR-15).
   */
  uint32_t skipped;
} SiftGestureProgress;

/**
 * The eleven callbacks the shell registers, once, at initialization.
 *
 * Every field is required. There is no "optional callback": a shell that cannot destroy
 * its windows cannot honour L3, and a shell that cannot raise re-authentication has an
 * account that stalls silently — which is the failure FR-2 exists to prevent.
 */
typedef struct {
  /**
   * The shell's context, handed back to every callback below.
   */
  HostContext context;
  /**
   * **Destroy every window** — L3 in memory pressure.
   *
   * Destroys every window shell and its view hierarchy, leaving the application shell
   * that owns the always-on surface. Removing that too would leave the application
   * unreachable, so L3 is the deepest *in-process* shed and terminates nothing.
   *
   * Issued and never awaited: D-93's governor holds no lock a shed target needs and
   * waits for nothing, because waiting here would mean blocking on a main loop it does
   * not control — which, against D-48's synchronous cancellation, is a deadlock rather
   * than a delay.
   */
  void (*destroy_every_window)(HostContext);
  /**
   * **Re-authentication is needed** — FR-2.
   *
   * Raised through the always-on surface, because Sift may be resident with nothing on
   * screen. D-88's classifier is deliberately conservative about reaching here: only a
   * well-formed provider denial is non-transient, so a captive portal answering with a
   * login page does not produce this on every account at once.
   */
  void (*reauthentication_needed)(HostContext, SiftId account);
  /**
   * **The bundle was replaced** — FR-26.
   *
   * Sift implements no self-update; the platform channel replaced the bundle underneath
   * the running process. The shell surfaces a restart prompt rather than continuing
   * against replaced resources.
   */
  void (*bundle_replaced)(HostContext);
  /**
   * **A notification was activated** — FR-23.
   *
   * Opens that message, which under FR-25 may mean opening a window on a process that
   * has none. The identifiers are the ones [`Self::new_mail`] carried; a shell reads the
   * row back with `sift_message_row`, because an activation may arrive on a relaunched
   * process that holds nothing else about it.
   */
  void (*notification_activated)(HostContext, SiftId account, SiftId message);
  /**
   * **The account condition changed** — D-49.
   *
   * One condition per account, from the enumerated precedence-ordered set. The
   * discriminant is [`AccountCondition`](sift_foundation::condition::AccountCondition)'s
   * position in its `ALL`, and under D-66 the shell handles it **exhaustively at build
   * time** — there is no runtime fallback for an unrecognised value and one must not be
   * added.
   *
   * **Also called, with the condition unchanged, when what a shell draws beside it
   * changed** — the minute the account last synced, or its *server unreachable* reason
   * (#250). Both change only at the main-loop hop that ends a sync, so this adds no wakeup;
   * a shell redraws the account's status from `sift_accounts` either way.
   */
  void (*account_condition_changed)(HostContext, SiftId account, uint32_t condition);
  /**
   * **An authorization callback arrived** — D-36.
   *
   * Delivered by the platform's own launch machinery through the registered URI scheme.
   * Not a socket: NFR-24 admits no listening socket for any purpose, and D-36 removes
   * the loopback redirect rather than excusing it.
   *
   * The URL is attacker-reachable — any local application can invoke a registered
   * scheme — which is why D-88's state parameter is doing real work rather than being
   * ceremony. A callback whose state matches no flow in progress is **discarded without
   * comment**.
   */
  void (*authorization_callback)(HostContext, SiftStr url);
  /**
   * **New mail arrived** — FR-23.
   *
   * One call per account per wheel fire that brought any in — coalesced on the tick the
   * scheduler was already taking rather than posted per message, so it costs no wakeup of
   * its own. `delivered` is FR-23's count: delivered by a delta and unread at that moment,
   * never anything a backfill or a recovery merely discovered.
   *
   * `newest` holds the most recently received of them, or no row where it is no longer
   * visible — put away between the arrival and the announcement — and then there is nothing
   * for a notification to open. Its strings are borrowed for the call, under D-66's rule.
   *
   * Why this is not an observation: FR-23 exists for when there is no window, and an
   * observation belongs to one. The authorization a platform may require before the first
   * notification is the shell's to ask for.
   */
  void (*new_mail)(HostContext, SiftId account, uint32_t delivered, SiftRows_SiftMessageRow newest);
  /**
   * **An account a call was refused for is back** — D-122.
   *
   * A call that needs an account's provider — opening a body, its source, its attachments,
   * writing one, the runtime panel's flush — is refused with `SiftStatus::Busy` while a job
   * has that account's adapter out, rather than waiting for the job on the shell's loop.
   * This says when to ask again: once per account, on the main-loop hop after the job that
   * had it gives it back, and only where something was refused for it.
   *
   * Why this is not an observation: the calls it answers are not observations, and a
   * standalone reader that was refused has none to be told through.
   */
  void (*account_returned)(HostContext, SiftId account);
  /**
   * **A write the provider refused** — D-38, the state register's reconciliation notice.
   *
   * Sift's own action did not take effect: the provider refused `intent` — its stable
   * identifier, such as `archive` — on `count` messages of `account`, and settling the
   * refusal put each row back where the server has it. The shell names what did not take
   * effect in its own words, without animation, so the notice is the same under reduced
   * motion. `intent` is borrowed for the call (D-66).
   *
   * From any flush — the wheel's, which sends almost every intent with nobody looking, and
   * the runtime panel's — once per account and intent per main-loop hop, the counts of the
   * flushes since the last one added. Never where nothing was refused, so it costs nothing at
   * idle. Why this is not an observation: a refusal is announced whether or not a window is
   * open to draw it, and it cannot be recomputed once the intent has settled.
   */
  void (*reconciliation_notice)(HostContext, SiftId account, SiftStr intent, uint32_t count);
  /**
   * **Destroy every body view** — L2 in memory pressure (#359).
   *
   * Every window stays open; every body view goes, its document closed first and its
   * engine content process with the last of them — the largest single allocation a window
   * has, which is what L2 exists to reclaim. A reader that was showing a message keeps its
   * envelope and says the body was closed to free memory; the next message shown makes a
   * body view again, as the first one after a window opens does.
   *
   * Issued where the governor's own list sheds the body view and keeps the windows — a
   * climb into L2. A climb into L3 issues [`Self::destroy_every_window`] alone, because the
   * body views go with their windows. Never awaited, for L3's reason.
   */
  void (*destroy_every_body_view)(HostContext);
  /**
   * **A gesture over a long selection got further, or ended** — D-156 (#469).
   *
   * Only for a gesture whose call answered that it is running (`SiftGesture::running`). At most
   * one report is on its way at a time, and it says how far the gesture had got when the loop
   * came to it; the end is always reported, and once. Until then every action that changes
   * mail is unavailable and there is nothing to undo, so a shell asks again for both when it
   * hears the end.
   *
   * Why this is not an observation: every window draws the same progress, and the gesture goes
   * on when the window it was made in closes. A window opened meanwhile asks
   * `sift_gesture_progress`.
   */
  void (*gesture_progressed)(HostContext, SiftGestureProgress progress);
} SiftHostCallbacks;

/**
 * Run a scheduled item. The shell calls this, on its main loop, with the ticket it was given.
 */
typedef void (*SiftRun)(uint64_t ticket);

/**
 * Arrange for `run(ticket)` to happen on the shell's main loop, and return immediately.
 *
 * **It must not run it inline.** Running it inline would deliver a callback from inside the
 * call that produced it, which is the reentrancy D-48 forbids outright.
 *
 * **It is called from any thread**, and that is the point of it: a sync finishes on the
 * layer's worker, and this is how its completion reaches the main loop. On macOS that is
 * `DispatchQueue.main.async`, which is safe from anywhere.
 */
typedef void (*SiftSchedule)(void *context, SiftRun run, uint64_t ticket);

/**
 * Arm a coalescing platform timer, and call `run(ticket)` on the main loop when it fires.
 *
 * **The leeway is the whole point.** D-25 rejects the async runtime's own timer precisely
 * because it cannot tell the kernel "this may fire late, batch it with something else", and
 * that hint is the entire mechanism by which wakeups coalesce. A shell that ignores
 * `leeway_millis` and arms an exact timer satisfies this signature and fails NFR-11.
 *
 * On macOS this is a dispatch source timer with an explicit leeway; on Linux, an
 * absolute-mode timer file descriptor.
 *
 * **Called from any thread**, like [`SiftSchedule`]: the re-arm after a wheel fire happens
 * where the fire's work finished, which is the layer's worker.
 */
typedef void (*SiftArmTimer)(void *context,
                             SiftRun run,
                             uint64_t ticket,
                             uint64_t delay_millis,
                             uint64_t leeway_millis);

/**
 * What the layer needs from the shell that the host callbacks do not carry.
 */
typedef struct {
  /**
   * The container the application's files live under — UTF-8, pointer and length.
   *
   * **The shell supplies it; the layer never computes one.** The container API is platform
   * code, and D-1's economics rest on the core having no platform toolkit. Deriving a path
   * from `$HOME` would also be wrong under both the macOS sandbox and Flatpak, and would
   * give the test harness no way to ask for a scratch root.
   */
  SiftStr container_root;
  /**
   * D-48's hop.
   */
  SiftSchedule schedule;
  void *schedule_context;
  /**
   * D-25's platform timer, armed by the shell on the layer's behalf.
   *
   * It shares `schedule_context`: both are the same shell object, and a second context
   * would be a second thing to keep alive for no gain. The layer computes *when* from its
   * own wheel; the shell owns the one thing only it can do, which is asking the platform
   * for a timer that is allowed to fire late.
   */
  SiftArmTimer arm_timer;
  /**
   * The OAuth clients this bundle was configured with, one `kind=client` per line — empty
   * where there are none.
   *
   * **Keyed by the register's opaque kind string, never by a provider name.** D-12 keeps
   * the name out of this boundary; a kind is a string the layer hands out through
   * `sift_providers` and takes back, and a shell copies it from its bundle without reading
   * it. One client per kind, because an identifier one identity platform issued means
   * nothing to another. A kind with none is absent from the add-account choices.
   *
   * **Configuration, not a secret.** A public client's identifier appears in every
   * authorization URL it generates, which is why PKCE exists; D-88 forbids an embedded
   * secret outright. It is stated once, here, rather than repeated at every call, because
   * the layer needs it for three things a shell should not be answering separately.
   *
   * Neither a kind nor a client identifier contains a newline or `=`, so this needs no
   * escaping.
   */
  SiftStr oauth_clients;
  /**
   * Every URI scheme this shell's bundle claims, separated by newlines — D-36 and D-109.
   *
   * **A fact, not a conclusion, and the difference is the bug this replaced.** The macOS
   * shell used to pass a boolean saying the scheme was registered, hardcoded to true beside
   * a comment asserting the Info.plist did it. A configuration shipped without the derived
   * scheme, the layer was told otherwise, D-71's refusal could not fire, and the failure
   * surfaced as a browser page after the user had granted consent.
   *
   * A bundle is what registers a scheme, so only a shell can report this. Deciding what it
   * *means* — which scheme this client requires, and whether it is among them — is the
   * layer's, where the derivation already lives and where one rule serves both shells.
   *
   * A URI scheme cannot contain a newline, so this needs no escaping.
   */
  SiftStr registered_schemes;
  /**
   * D-35 and Q-20 — `1` where the shell lowered the core-dump limit to zero and read it back
   * as zero, `0` otherwise, including where it did not try.
   *
   * **Measured by the shell, recorded by the layer.** The limit has to be lowered before
   * anything else at launch, which is before the layer exists; the layer's part is writing
   * the answer into NFR-55's log with the launch, so the readback is kept beside every
   * later line rather than only on a panel nobody had open.
   */
  uint8_t core_dumps_disabled;
} SiftInit;

/**
 * An opaque handle to the running layer.
 *
 * The shell holds it and passes it back. It never dereferences it — which is what lets the
 * layer change shape without changing the boundary.
 */
typedef struct {
  uint8_t _private[0];
} SiftApp;

/**
 * What one gesture did, as the shell needs to know it.
 *
 * The undo affordance keys on `enqueued`: a gesture that enqueued nothing has nothing to take
 * back, and offering undo for it would be a control that does nothing.
 */
typedef struct {
  /**
   * Zero for a navigation or a surface. **Not a failure** — reporting a navigation as
   * "0 enqueued" would read as one.
   */
  uint8_t mutated;
  /**
   * How many messages' changes were recorded. **Zero with nothing skipped is not a failure**:
   * every message was already as asked (FR-15), and the gesture before can still be undone.
   */
  uint32_t enqueued;
  /**
   * Messages that were to be changed and were left as they were: their account is gone or has
   * no such folder, or its journal refused its share of the gesture, which it takes whole or
   * not at all (#469). The rest of a bulk gesture is still the user's, so these are skipped
   * rather than fatal, and a shell says how many. An undo takes back exactly what was
   * enqueued.
   */
  uint32_t skipped;
  /**
   * Whether the overlay hides it before any round trip — NFR-7's 16 ms.
   */
  uint8_t optimistic;
  /**
   * Whether it was only begun, because it is over more than L-60 messages (D-156). **Not a
   * failure and not a result**: `enqueued` and `skipped` are zero, and
   * `SiftHostCallbacks::gesture_progressed` says how far it gets and how it ends.
   */
  uint8_t running;
  /**
   * How many messages it is over. What is neither enqueued nor skipped was already as asked.
   */
  uint32_t total;
} SiftGesture;

/**
 * D-40's junk-reporting capability, as a shell words the junk affordance from it (#313).
 *
 * A declared capability, never a provider name: a shell words *native report* as a report and
 * *folder move only* as a move, and offers neither for *none*.
 *
 * A `#[repr(transparent)]` newtype with constants rather than a C enum, because cbindgen
 * emits an enum as both a tagged type and a typedef and Swift then sees the name twice.
 */
typedef uint32_t SiftJunkReporting;
/**
 * A report distinct from moving to the junk folder, which trains the provider's
 * classifier. Worded as a report.
 */
#define SiftJunkReporting_NATIVE_REPORT 0
/**
 * Only a move to the junk folder. Worded as a move, and never as a report (FR-39).
 */
#define SiftJunkReporting_FOLDER_MOVE_ONLY 1
/**
 * Neither: the junk actions are absent (FR-39).
 */
#define SiftJunkReporting_NONE 2

/**
 * The gesture that undo would reverse.
 */
typedef struct {
  uint32_t messages;
  /**
   * Whether FR-15's countdown applies. Where this is zero the gesture is still reversible
   * through the ordinary interface — there is simply no toast.
   */
  uint8_t timed;
  /**
   * What is left of L-22. Zero once the countdown has run out, which does not mean the
   * gesture became irreversible.
   */
  uint64_t remaining_millis;
  /**
   * What was done, for the affordance's own words. A `'static` name from the register,
   * so unlike every other borrowed string here it outlives any document.
   */
  SiftStr intent;
  /**
   * D-40's value over the selection the gesture acted on, so a junk report is worded as a
   * report or as a move by what its accounts declared then, not by the selection now (#313).
   */
  SiftJunkReporting junk_reporting;
} SiftUndoable;

/**
 * D-49's ten conditions, in precedence order. Lower is worse.
 *
 * A `#[repr(transparent)]` newtype with constants rather than a C enum, because cbindgen
 * emits an enum as both a tagged type and a typedef and Swift then sees the name twice.
 */
typedef uint32_t SiftCondition;
/**
 * FR-2. **The one condition that must reach the user with no window open.**
 */
#define SiftCondition_NEEDS_AUTHENTICATION 0
/**
 * Also what a full disk produces: mutations stop rather than being applied optimistically
 * to a store Sift cannot write.
 */
#define SiftCondition_STORAGE_UNAVAILABLE 1
/**
 * FR-22. Never resumes on its own, which is why it is not the same as the next one.
 */
#define SiftCondition_PAUSED_BY_USER 2
/**
 * FR-36. Resumes when the accounting period rolls over.
 */
#define SiftCondition_PAUSED_BY_DATA_CAP 3
/**
 * The account's server could not be reached on L-37 consecutive syncs while the network
 * was up (#250). [`SiftAccount::unreachable`] says how.
 */
#define SiftCondition_SERVER_UNREACHABLE 4
/**
 * The account's server answered and refused it access for a reason that holds for the
 * whole account. [`SiftAccount::refused`] says which.
 */
#define SiftCondition_ACCESS_REFUSED 5
/**
 * **Progress, not a fault.** The user action is nothing, and presenting it as a fault
 * would be dishonest.
 */
#define SiftCondition_RECOVERING 6
/**
 * NFR-29. A capability went away, or resynchronization has no efficient path.
 */
#define SiftCondition_DEGRADED 7
/**
 * A quarantined intent, or triage held on an account that is watched but not written to.
 */
#define SiftCondition_ATTENTION 8
/**
 * Draws nothing.
 */
#define SiftCondition_HEALTHY 9

/**
 * One account, as a shell needs to see it.
 *
 * **The label is the handle.** Every account-taking entry point across this boundary names an
 * account by the label it was added under, and until this existed nothing said what those
 * labels were — so a shell could add an account and then never reach it again, and the
 * runtime panel had to ask the user to type one. D-89 makes the identity Sift's own; the
 * label is what a person calls it and what the container recorded.
 */
typedef struct {
  /**
   * D-89's Sift-assigned identity — the anchor a message-list observation takes.
   */
  SiftId id;
  /**
   * What the account was added as, and what every other entry point takes.
   */
  SiftStr name;
  /**
   * What the container recorded so a later run knows how to reconnect it. **Not something
   * to branch on**: the provider model plans against declared capabilities, and this is a
   * name for a reconnection route rather than a provider a shell may reason about.
   */
  SiftStr kind;
  /**
   * D-49's single condition for this account.
   */
  SiftCondition condition;
  /**
   * Why the account needs attention — one of the `SIFT_ACCOUNT_ATTENTION_*` values. It says
   * so whatever the condition is: one that ranks above [`SiftCondition::ATTENTION`] does not
   * hide it here, and where that is the condition this is never the `NONE` value.
   */
  uint32_t attention;
  /**
   * Whether the user paused this account (D-95), whatever the condition is: *needs
   * authentication* and *storage unavailable* outrank a pause and do not lift it.
   */
  uint8_t paused;
  /**
   * Whether Sift may change this mailbox. An account is added watching and nothing else,
   * and this is the flag that says so.
   */
  uint8_t writes_enabled;
  /**
   * Intents recorded and held because writes are not authorized. Zero once they are.
   */
  uint32_t held;
  /**
   * Every intent not yet settled with the provider, held or not — what
   * [`sift_request_forget_account`] would discard.
   *
   * FR-4's confirmation states it **before** removal: D-32 notes a queued mutation is the
   * one thing a resync cannot restore, so removing an account with triage still pending is
   * the one removal that loses something the provider does not also hold.
   */
  uint32_t queued;
  /**
   * Why the server is unreachable, where the condition is [`SiftCondition::SERVER_UNREACHABLE`]
   * — one of the `SIFT_UNREACHABLE_*` values; [`SIFT_UNREACHABLE_NONE`] otherwise (#250).
   */
  uint32_t unreachable;
  /**
   * Whether a job has the account's adapter out right now — a sync or a flush talking to
   * its server (D-122).
   */
  uint8_t syncing;
  /**
   * Whether the network path was last reported as no path at all. The network's, not the
   * account's (D-49), so every row carries the same value; it is here so a shell draws one
   * status per account from one read.
   */
  uint8_t network_offline;
  /**
   * When the account last synced successfully, in seconds since the Unix epoch by the wall
   * clock — zero where it has not since launch.
   */
  int64_t last_synced;
  /**
   * Why the server refused the account, where the condition is
   * [`SiftCondition::ACCESS_REFUSED`] — one of the `SIFT_REFUSED_*` values;
   * [`SIFT_REFUSED_NONE`] otherwise.
   */
  uint32_t refused;
} SiftAccount;

/**
 * A contiguous, borrowed array of fixed-layout records.
 *
 * The alternative — an opaque row handle with a per-field accessor — was excluded
 * arithmetically rather than on taste. FR-6's list row carries about ten fields, and
 * NFR-6 requires 60 fps with **zero dropped frames over a 10,000-row fling**. That is a
 * hundred thousand boundary crossings per fling, against one delivery.
 *
 * # Safety
 *
 * Borrowed for the duration of the delivery. Each record's text fields are [`SiftStr`]
 * pointing into layer-owned storage with the same lifetime.
 */
typedef struct {
  const SiftAccount *ptr;
  size_t len;
} SiftRows_SiftAccount;

/**
 * One folder of one account, as a shell lists it — #196.
 *
 * **Sync discovered these and nothing listed them back**, so no shell could draw a folder,
 * offer one as a move's destination, step between them, or narrow a search to one. The
 * identity is D-83's local one: it is what `message.move-to-folder` takes as its parameter,
 * what [`sift_observe_messages`] and [`sift_search`] take as their `folder`, and it means
 * something only within the account it was listed for.
 */
typedef struct {
  /**
   * D-83's local identity. Never zero, so zero can mean *no folder* wherever one is taken.
   */
  int64_t id;
  /**
   * What the provider calls it, normalized under NFR-54 when it was discovered.
   */
  SiftStr name;
  /**
   * FR-5's semantic role — `Inbox`, `Archive`, `Sent`, `Trash`, `Spam` or `Drafts` — or
   * empty where the provider declared none. **A shell chooses an icon by this, never by the
   * name**: an inbox called `Posteingang` is still the inbox.
   */
  SiftStr role;
  /**
   * Whether FR-43's watched set includes it — whether Sift holds its mail to list. A move
   * may go to any folder; a list is worth drawing only for a watched one.
   */
  uint8_t watched;
  /**
   * Whether the provider declares it one of its own standard folders, whether or not it has
   * a `role` (#285): a mail category tab, or a server role FR-5 has no word for.
   */
  uint8_t system;
  /**
   * How deep it sits in the tree: zero at the top (#285).
   */
  uint32_t depth;
  /**
   * The `id` of the folder it sits beneath, always one listed before it, or zero at the top.
   */
  int64_t parent;
  /**
   * How many of the messages Sift holds in it are unread, counting a message marked read
   * as read from the moment it is marked.
   */
  uint32_t unread;
} SiftFolder;

/**
 * A contiguous, borrowed array of fixed-layout records.
 *
 * The alternative — an opaque row handle with a per-field accessor — was excluded
 * arithmetically rather than on taste. FR-6's list row carries about ten fields, and
 * NFR-6 requires 60 fps with **zero dropped frames over a 10,000-row fling**. That is a
 * hundred thousand boundary crossings per fling, against one delivery.
 *
 * # Safety
 *
 * Borrowed for the duration of the delivery. Each record's text fields are [`SiftStr`]
 * pointing into layer-owned storage with the same lifetime.
 */
typedef struct {
  const SiftFolder *ptr;
  size_t len;
} SiftRows_SiftFolder;

/**
 * The answer to account work a shell asked for — [`sift_request_open`],
 * [`sift_request_authorization`], [`sift_request_forget_account`] and
 * [`sift_request_set_password`] — and to a refresh of the counts, [`sift_request_counts`] and
 * [`sift_request_saved_search_counts`]. Delivered on the shell's main loop (D-48), exactly once
 * for the ticket the call wrote (#271).
 *
 * `status` is [`SiftStatus::Ok`] where the work was done, and otherwise
 * [`SiftStatus::Failed`] or [`SiftStatus::Panicked`]. `account` is the account the work
 * added or removed, and zero where it names none. D-48's rule holds inside: receive, record,
 * return.
 */
typedef void (*SiftAnswerCallback)(void *context, uint64_t ticket, SiftStatus status, SiftId account);

/**
 * What one turn of the flush did.
 *
 * **`authorized` is not a failure.** An account that is only being watched has a queue that
 * grows and sends nothing, and that is the state the user chose — so it crosses as a result
 * with a count in it rather than as an error, which is what lets a surface say *nothing has
 * been sent, and nothing will be until you say so* instead of drawing a fault.
 */
typedef struct {
  /**
   * Zero where writes are not authorized for this account. Nothing was issued.
   */
  uint8_t authorized;
  /**
   * Intents held because writes are not authorized. Zero once they are.
   */
  uint32_t held;
  uint32_t issued;
  uint32_t applied;
  /**
   * The provider refused, in its own terms. Settled: retrying changes nothing.
   */
  uint32_t refused;
  /**
   * Left for the scheduler to try again.
   */
  uint32_t deferred;
  /**
   * The request went out and no answer came back — D-85's `Reconciling`.
   */
  uint32_t reconciling;
  /**
   * Held rather than executed: unrecognised, or its gating capability has gone away.
   */
  uint32_t quarantined;
  /**
   * What is still queued afterwards.
   */
  uint32_t queued;
  /**
   * Whether the flush ended in a stated failure. **The state, not the sentence** — D-56
   * keeps prose on the shell's side of this boundary.
   */
  uint8_t failed;
} SiftFlush;

/**
 * The answer to [`sift_request_flush`], delivered on the shell's main loop (D-48).
 *
 * `status` is [`SiftStatus::Ok`] with `flush` non-null; [`SiftStatus::Busy`] where another job
 * had the account's adapter out, after which the `account_returned` host callback says when to
 * ask again; or [`SiftStatus::Failed`]. `flush` is valid for the callback only (D-66).
 */
typedef void (*SiftFlushCallback)(void *context,
                                  uint64_t ticket,
                                  SiftStatus status,
                                  const SiftFlush *flush);

/**
 * One choice in the add-account surface.
 *
 * **A shell renders it and hands the kind back; it never reads either.** `kind` is the
 * register's opaque string and `display_key` is a state identifier the shell translates —
 * D-56 and D-68 keep Sift's own prose, a provider's display name included, out of every layer
 * below the shell. So no shell names a provider in logic: it looks up a label by key and
 * passes the kind to [`sift_begin_authorization`].
 */
typedef struct {
  SiftStr kind;
  SiftStr display_key;
  /**
   * D-71 — whether this bundle claims the scheme this kind's client returns on. A choice
   * that cannot receive its callback is still listed, so the shell can say *why* it cannot
   * begin; beginning it is refused either way.
   */
  uint8_t scheme_registered;
  /**
   * FR-1 — whether this kind is added by server address, user name and password through
   * [`sift_add_password_account`] rather than by a browser sign-in. Such a kind has no
   * callback, so `scheme_registered` is zero for it and means nothing.
   */
  uint8_t takes_password;
} SiftProvider;

/**
 * A contiguous, borrowed array of fixed-layout records.
 *
 * The alternative — an opaque row handle with a per-field accessor — was excluded
 * arithmetically rather than on taste. FR-6's list row carries about ten fields, and
 * NFR-6 requires 60 fps with **zero dropped frames over a 10,000-row fling**. That is a
 * hundred thousand boundary crossings per fling, against one delivery.
 *
 * # Safety
 *
 * Borrowed for the duration of the delivery. Each record's text fields are [`SiftStr`]
 * pointing into layer-owned storage with the same lifetime.
 */
typedef struct {
  const SiftProvider *ptr;
  size_t len;
} SiftRows_SiftProvider;

/**
 * The answer to [`sift_add_password_account`], delivered on the shell's main loop.
 *
 * `outcome` is one of the `SIFT_SIGN_IN_*` values. `account` is the account added, zero
 * unless the outcome is [`SIFT_SIGN_IN_ADDED`]. `address` is the mailbox address the server
 * stated — empty where it stated none, which is not a failure. Valid for the callback only
 * (D-66). D-48's rule holds inside: receive, record, return.
 */
typedef void (*SiftSignInCallback)(void *context, uint32_t outcome, SiftId account, SiftStr address);

/**
 * A contiguous, borrowed array of fixed-layout records.
 *
 * The alternative — an opaque row handle with a per-field accessor — was excluded
 * arithmetically rather than on taste. FR-6's list row carries about ten fields, and
 * NFR-6 requires 60 fps with **zero dropped frames over a 10,000-row fling**. That is a
 * hundred thousand boundary crossings per fling, against one delivery.
 *
 * # Safety
 *
 * Borrowed for the duration of the delivery. Each record's text fields are [`SiftStr`]
 * pointing into layer-owned storage with the same lifetime.
 */
typedef struct {
  const uint32_t *ptr;
  size_t len;
} SiftRows_u32;

/**
 * Where the next page of a search starts — #293. A shell hands it back to
 * [`sift_search_more`] as it was handed out, and reads nothing in it.
 *
 * A place in D-79's merged order rather than a count of rows already shown, so mail that
 * arrives or is archived between pages shifts neither a repeat nor a gap into the next one.
 */
typedef struct {
  /**
   * Non-zero where the next page starts after the result below; zero where it starts from
   * the top, because the page held no local result to start after.
   */
  uint8_t placed;
  /**
   * The field credit that result was ordered on.
   */
  uint8_t weight;
  /**
   * That result's received time, in milliseconds since the epoch.
   */
  uint64_t received_millis;
  /**
   * That result's identity.
   */
  SiftId message;
} SiftSearchCursor;

/**
 * What a search found, and what it understood.
 */
typedef struct {
  /**
   * The same fixed-layout row the list uses, so a shell draws results with the code it
   * already has.
   */
  SiftRows_SiftMessageRow rows;
  /**
   * How each term was read, joined by `; `. Shown to the user, not logged.
   */
  SiftStr interpretation;
  /**
   * What this build could not answer about this query, one per line. Empty is the good
   * case and means exactly that.
   */
  SiftStr caveats;
  /**
   * How many accounts could have been asked to search server-side, and were not. Non-zero
   * is the shell's cue to call [`sift_search_server`]; always zero in that call's answer.
   */
  uint32_t delegable_accounts;
  /**
   * Where each row came from — [`SIFT_SOURCE_LOCAL`] or [`SIFT_SOURCE_SERVER`] — in step
   * with `rows`. Beside them rather than in them, so a result row stays byte-identical to a
   * list row and a shell draws both with one code path.
   */
  SiftRows_u32 sources;
  /**
   * How many accounts' servers were asked and did not answer. Always zero from
   * [`sift_search`]. Non-zero is the shell's cue to offer asking again: the caveats say
   * which, and why, and this says that asking again is worth offering.
   */
  uint32_t failed_accounts;
  /**
   * Non-zero where more local matches exist past these rows (#293). A shell shows the count
   * as incomplete — "200 messages" read as all of them is the mistake — and asks
   * [`sift_search_more`] for the next page when the list reaches its end.
   */
  uint8_t more;
  /**
   * Where the next page starts, for [`sift_search_more`]. Meaningful only where `more` is
   * non-zero.
   */
  SiftSearchCursor next;
} SiftSearch;

/**
 * A search's answer, delivered on the shell's main loop: the local half's, a next page's, or
 * the server half's.
 *
 * `generation` is the number the call that asked handed back; a shell that asked again since
 * will not receive this one, but it may compare anyway. `status` is [`SiftStatus::Ok`] with
 * the merged result, or an error with an empty one. D-48's rule holds inside: receive,
 * record, return.
 */
typedef void (*SiftSearchCallback)(void *context,
                                   uint64_t generation,
                                   SiftStatus status,
                                   SiftSearch result);

/**
 * A contiguous, borrowed array of fixed-layout records.
 *
 * The alternative — an opaque row handle with a per-field accessor — was excluded
 * arithmetically rather than on taste. FR-6's list row carries about ten fields, and
 * NFR-6 requires 60 fps with **zero dropped frames over a 10,000-row fling**. That is a
 * hundred thousand boundary crossings per fling, against one delivery.
 *
 * # Safety
 *
 * Borrowed for the duration of the delivery. Each record's text fields are [`SiftStr`]
 * pointing into layer-owned storage with the same lifetime.
 */
typedef struct {
  const SiftId *ptr;
  size_t len;
} SiftRows_SiftId;

/**
 * What [`sift_select_every_hit`] selected, delivered on the shell's main loop.
 *
 * `ticket` is the one the call wrote. `selected` is every message now selected, valid for the
 * callback only: how many the next action applies to, and which of the rows a shell shows are
 * among them. D-48's rule holds inside: receive, record, return.
 */
typedef void (*SiftSelectionCallback)(void *context,
                                      uint64_t ticket,
                                      SiftStatus status,
                                      SiftRows_SiftId selected);

/**
 * One operator name FR-20's grammar accepts.
 *
 * These are words of the query language, not of prose: the same in every locale, and what
 * the parser itself matches against, so a shell that completes from them cannot offer one the
 * search would read as text. Describing an operator to a person is the shell's job (D-56).
 */
typedef struct {
  /**
   * The name, without its colon.
   */
  SiftStr name;
  /**
   * What its value is drawn from — one of the `SIFT_QUERY_VALUES_*` constants.
   */
  uint32_t values;
  /**
   * For [`SIFT_QUERY_VALUES_ONE_OF`], every accepted value, one per line; empty otherwise.
   */
  SiftStr choices;
  /**
   * Non-zero for the name to offer. An alias (`sender` for `from`) is accepted where typed
   * and not worth offering beside the name it duplicates.
   */
  uint8_t canonical;
} SiftQueryOperator;

/**
 * A contiguous, borrowed array of fixed-layout records.
 *
 * The alternative — an opaque row handle with a per-field accessor — was excluded
 * arithmetically rather than on taste. FR-6's list row carries about ten fields, and
 * NFR-6 requires 60 fps with **zero dropped frames over a 10,000-row fling**. That is a
 * hundred thousand boundary crossings per fling, against one delivery.
 *
 * # Safety
 *
 * Borrowed for the duration of the delivery. Each record's text fields are [`SiftStr`]
 * pointing into layer-owned storage with the same lifetime.
 */
typedef struct {
  const SiftQueryOperator *ptr;
  size_t len;
} SiftRows_SiftQueryOperator;

/**
 * One token of a query, and how the search will read it.
 */
typedef struct {
  /**
   * Byte offset of the token in the UTF-8 query the shell passed.
   */
  size_t start;
  /**
   * Its length in bytes.
   */
  size_t len;
  /**
   * One of the `SIFT_TOKEN_*` constants.
   */
  uint32_t reading;
  /**
   * For an unknown operator, the operator name it is probably a typo of; for an unaccepted
   * value, the accepted value it is probably a typo of; empty where nothing is close. A word
   * of the grammar, so a shell may show it as it is.
   */
  SiftStr suggestion;
} SiftQueryToken;

/**
 * A contiguous, borrowed array of fixed-layout records.
 *
 * The alternative — an opaque row handle with a per-field accessor — was excluded
 * arithmetically rather than on taste. FR-6's list row carries about ten fields, and
 * NFR-6 requires 60 fps with **zero dropped frames over a 10,000-row fling**. That is a
 * hundred thousand boundary crossings per fling, against one delivery.
 *
 * # Safety
 *
 * Borrowed for the duration of the delivery. Each record's text fields are [`SiftStr`]
 * pointing into layer-owned storage with the same lifetime.
 */
typedef struct {
  const SiftQueryToken *ptr;
  size_t len;
} SiftRows_SiftQueryToken;

/**
 * D-14's report: what the platform's path monitor observed, as the shell read it.
 *
 * **Facts, not a tier.** The shell reports what its monitor says and the layer resolves the
 * tier, so the six rows of D-58's table are decided once for both shells rather than twice.
 * An ordinal the layer does not know is refused, never read as a permissive default.
 */
typedef struct {
  /**
   * One of the `SIFT_REACH_*` values.
   */
  uint32_t reachability;
  /**
   * One of the `SIFT_LINK_*` values.
   */
  uint32_t link;
  /**
   * One of the `SIFT_METERED_*` values. Unknown is the answer wherever the platform did not
   * resolve one — D-14 forbids guessing *not metered*.
   */
  uint32_t metered;
  /**
   * The platform's own low-data or constrained mode.
   */
  uint8_t constrained;
  /**
   * A stable identity for this network, for FR-35's override; empty where the platform
   * offers none.
   */
  SiftStr network_identity;
} SiftNetworkConditions;

/**
 * One setting, as D-101 enumerates it.
 */
typedef struct {
  /**
   * Stable, and never renumbered.
   */
  SiftStr key;
  /**
   * Which requirement or decision owns it, so a reviewer can find the argument rather than
   * the value. For the specification only: D-101 keeps identifiers out of the settings window.
   */
  SiftStr owner;
  /**
   * The shipped default, for flags. Empty for the other kinds, whose defaults are numbers
   * and lists a screen shows differently anyway.
   */
  SiftStr default_;
  /**
   * What it currently holds.
   */
  SiftStr value;
  uint32_t kind;
  /**
   * Whether it goes with the account under FR-4, rather than surviving every removal.
   */
  uint8_t account_scoped;
  /**
   * **Security state rather than a preference.** A record of decisions the user made in
   * context. A shell shows these and revokes from them; it does not offer bulk editing of
   * them in a screen away from any message.
   */
  uint8_t security_state;
} SiftSetting;

/**
 * A contiguous, borrowed array of fixed-layout records.
 *
 * The alternative — an opaque row handle with a per-field accessor — was excluded
 * arithmetically rather than on taste. FR-6's list row carries about ten fields, and
 * NFR-6 requires 60 fps with **zero dropped frames over a 10,000-row fling**. That is a
 * hundred thousand boundary crossings per fling, against one delivery.
 *
 * # Safety
 *
 * Borrowed for the duration of the delivery. Each record's text fields are [`SiftStr`]
 * pointing into layer-owned storage with the same lifetime.
 */
typedef struct {
  const SiftSetting *ptr;
  size_t len;
} SiftRows_SiftSetting;

/**
 * One durably enqueued intent, as FR-34 shows it.
 */
typedef struct {
  /**
   * The change's own identifier: what [`sift_retry_intent`] and [`sift_dismiss_intent`]
   * take. Not a message's.
   */
  SiftId id;
  SiftId message;
  /**
   * FR-13's closed set, by name; or `unrecognised`, for one a later build queued and this
   * one cannot read (NFR-48).
   */
  SiftStr intent;
  /**
   * D-85's six states. `Pending` for everything on an account that is watched and not
   * written to — which is the whole point of being able to read this.
   */
  SiftStr state;
  uint32_t attempts;
  /**
   * Intents against one message apply strictly in this order. Always, including through
   * batching, retry and a restart.
   */
  uint64_t sequence;
  /**
   * Whether [`sift_retry_intent`] would take it: it has stopped, this build knows what it
   * is, and its account can carry it now. A stopped change this is zero for can still be
   * dismissed.
   */
  uint8_t can_retry;
} SiftQueued;

/**
 * A contiguous, borrowed array of fixed-layout records.
 *
 * The alternative — an opaque row handle with a per-field accessor — was excluded
 * arithmetically rather than on taste. FR-6's list row carries about ten fields, and
 * NFR-6 requires 60 fps with **zero dropped frames over a 10,000-row fling**. That is a
 * hundred thousand boundary crossings per fling, against one delivery.
 *
 * # Safety
 *
 * Borrowed for the duration of the delivery. Each record's text fields are [`SiftStr`]
 * pointing into layer-owned storage with the same lifetime.
 */
typedef struct {
  const SiftQueued *ptr;
  size_t len;
} SiftRows_SiftQueued;

/**
 * One subsystem's live bytes.
 */
typedef struct {
  SiftStr name;
  /**
   * **Signed.** A subsystem that frees in one task what another allocated reads negative,
   * and clamping that to zero would hide the one number that says the tagging is wrong.
   */
  int64_t live_bytes;
} SiftSubsystemBytes;

/**
 * A contiguous, borrowed array of fixed-layout records.
 *
 * The alternative — an opaque row handle with a per-field accessor — was excluded
 * arithmetically rather than on taste. FR-6's list row carries about ten fields, and
 * NFR-6 requires 60 fps with **zero dropped frames over a 10,000-row fling**. That is a
 * hundred thousand boundary crossings per fling, against one delivery.
 *
 * # Safety
 *
 * Borrowed for the duration of the delivery. Each record's text fields are [`SiftStr`]
 * pointing into layer-owned storage with the same lifetime.
 */
typedef struct {
  const SiftSubsystemBytes *ptr;
  size_t len;
} SiftRows_SiftSubsystemBytes;

/**
 * A contiguous, borrowed array of fixed-layout records.
 *
 * The alternative — an opaque row handle with a per-field accessor — was excluded
 * arithmetically rather than on taste. FR-6's list row carries about ten fields, and
 * NFR-6 requires 60 fps with **zero dropped frames over a 10,000-row fling**. That is a
 * hundred thousand boundary crossings per fling, against one delivery.
 *
 * # Safety
 *
 * Borrowed for the duration of the delivery. Each record's text fields are [`SiftStr`]
 * pointing into layer-owned storage with the same lifetime.
 */
typedef struct {
  const SiftStr *ptr;
  size_t len;
} SiftRows_SiftStr;

/**
 * What the badge draws.
 */
typedef struct {
  SiftCondition condition;
  /**
   * How many accounts are in it. One account in trouble and five is a different sentence.
   */
  uint32_t accounts;
  /**
   * Whether the user has something to do. `RECOVERING` is the interesting zero.
   */
  uint8_t asks_something_of_the_user;
  uint8_t reaches_the_user_without_a_window;
  /**
   * Where the condition is [`SiftCondition::ATTENTION`], every reason the accounts in it have,
   * as one of the `SIFT_ACCOUNT_ATTENTION_*` values; the `NONE` value otherwise.
   */
  uint32_t attention;
  /**
   * Whether `app.pause-sync` would change something. Also one with no account, because
   * FR-22's surface always holds one of the two verbs.
   */
  uint8_t offers_pause;
  /**
   * Whether `app.resume-sync` would change something. **Both are one where only some accounts
   * are paused** (D-95), and a shell then offers both.
   */
  uint8_t offers_resume;
} SiftAnnunciator;

/**
 * Which observation a delivery belongs to.
 *
 * **Distinct from [`Generation`], and the two cannot be one value.** A generation is a
 * per-delivery staleness stamp: it advances on cancellation so that a delivery already
 * posted to the main loop is discarded on arrival. An observation handle is an identity: it
 * says *which* registration a callback is for, and it must not change while that
 * registration lives.
 *
 * Collapsing them was a defect rather than a simplification. With one value, two live
 * observations over different sets are indistinguishable — a shell watching a folder list
 * and a message list holds the same handle for both — and cancelling one either cancels
 * every observation or none of them. The shell has no way to tell which it got.
 *
 * A handle is never reused within a process, for the same reason a generation is not: a
 * reused handle would let a delivery for a dead observation be accepted by a live one that
 * happened to inherit its number.
 */
typedef uint64_t SiftObservation;
/**
 * Not a valid observation. What an out-parameter holds if a registration fails.
 */
#define SiftObservation_NONE 0
/**
 * The first handle a process issues. Deliberately not zero.
 */
#define SiftObservation_FIRST 1

/**
 * The generation of an observation.
 *
 * D-66's answer to a race D-48 would otherwise deadlock on. Cancellation is synchronous:
 * when it returns, no further callback for that observation will arrive, on any thread,
 * ever. But a delivery may already have been *posted* to the shell's main loop — and a
 * cancellation that waited for posted deliveries would be **waiting on the very loop that
 * called it**, which deadlocks deterministically rather than occasionally.
 *
 * So cancellation rendezvous with worker-side work only, and advances the generation. A
 * stale delivery reaching the main loop is discarded by comparing generations.
 */
typedef uint64_t Generation;
#define Generation_FIRST 0

/**
 * Delivered on the shell's main loop, non-reentrantly.
 *
 * The shell's rule inside one of these is D-48's: **receive, record, return; act on the next
 * turn of the loop.**
 *
 * It carries **both** identifiers, and they answer different questions. The observation says
 * which registration this delivery belongs to, so a shell holding several can route it. The
 * generation says whether it is still wanted, so a delivery posted before a cancellation is
 * discarded on arrival rather than waited for at the cancel — which is the deadlock D-48
 * names.
 */
typedef void (*SiftRowsCallback)(void *context,
                                 SiftObservation observation,
                                 Generation generation,
                                 SiftRows_SiftMessageRow rows);

/**
 * A rendered message body, as the reader receives it.
 *
 * The strings point into layer-owned storage that lives until the document is closed, which
 * is longer than a delivery: the body view holds the HTML while it renders, and resolves
 * resources against the token afterwards.
 */
typedef struct {
  /**
   * **Post-sanitization.** A raw provider payload never reaches a shell.
   */
  SiftStr html;
  /**
   * D-28's per-document capability token. Every address in `html` is under it.
   */
  SiftStr token;
  /**
   * Every position in the document that would fetch something, refused or not.
   *
   * Beside the refusal count rather than inferred from it: "three images, all three
   * withheld" and "three images, one withheld" are different sentences, and only the pair
   * distinguishes them.
   */
  uint32_t fetching_positions;
  /**
   * How many were refused. For the reader's **native** chrome — a count drawn inside the
   * document is one a sender can counterfeit, and so is a control drawn inside it.
   */
  uint32_t blocked;
  /**
   * The longest, in seconds, that the images this document may load are held before they are
   * asked for (D-134), or zero where nothing is held.
   *
   * For the reader's native chrome, for the reason `blocked` is. The hold is over by the
   * time the body view finishes loading, so a shell stops saying so then.
   */
  uint32_t images_held_seconds;
  /**
   * How many navigation targets the body carries.
   */
  uint32_t links;
  /**
   * Whether "always load from this sender" has anything to key a durable allowance on.
   * Where this is zero the control is **absent** rather than disabled: an allowance keyed
   * on nothing applies to everyone, which is the opposite of what the control says.
   */
  uint8_t may_always_allow;
  /**
   * Whether FR-42's destination exists. Read it with [`sift_document_unsubscribe`].
   */
  uint8_t has_unsubscribe;
  /**
   * Whether the message is an invitation to an event — FR-45. Read it with
   * [`sift_document_invitation`].
   */
  uint8_t has_invitation;
  /**
   * Nonzero where the body opened from the cache before its sender's FR-28 verdict was
   * stored, so it was drawn under a null origin and the verdict is being read behind it
   * (#269) — or where the filter engine a window opening builds was not ready yet, and the
   * body was refused something for that alone (#120). Ask what either changes with
   * [`sift_request_verdict`]: it is how a body drawn too early is refreshed.
   */
  uint8_t verifying;
  /**
   * D-39's *message is encrypted and unreadable* state: [`SIFT_SEALED_NONE`],
   * [`SIFT_SEALED_ENCRYPTED`] or [`SIFT_SEALED_SIGNED`].
   *
   * Anything but none means `html` holds nothing of the message, and the reader shows the
   * state in its place, in its own words (D-56). The raw source and the attachment list
   * are read by message rather than through this document — [`sift_request_source`] and
   * [`sift_request_attachments`] — so both still work.
   */
  uint32_t sealed;
  /**
   * The state's parameter: [`SIFT_SCHEME_SMIME`] or [`SIFT_SCHEME_OPENPGP`], and
   * [`SIFT_SCHEME_UNKNOWN`] where nothing is sealed.
   */
  uint32_t scheme;
} SiftDocument;

/**
 * The answer to [`sift_request_document`], delivered on the shell's main loop (D-48).
 *
 * `ticket` is the one the request returned. `status` is [`SiftStatus::Ok`] with `document`
 * non-null; [`SiftStatus::Throttled`] with `retry_after_millis` the delay the provider asked
 * for, after which the shell may ask again; or [`SiftStatus::Failed`] — which is also how a
 * request a newer one from the same `context` superseded is answered, so a shell that
 * compares tickets discards it. `document` is null unless the status is `Ok`.
 *
 * **The document stays open** until [`sift_close_document`], exactly as an open always has:
 * its strings outlive the callback, and a shell that drops one must close its token. Receive,
 * record, return — D-48.
 */
typedef void (*SiftDocumentCallback)(void *context,
                                     uint64_t ticket,
                                     SiftStatus status,
                                     uint64_t retry_after_millis,
                                     const SiftDocument *document);

/**
 * What a sender's FR-28 verdict, read after its body was drawn, changes for the reader (#269)
 * — and what the filter engine does, where it was built after the body was drawn (#120).
 */
typedef struct {
  /**
   * Nonzero where "always load from this sender" now has an attested sender to key on. The
   * document on screen is judged by the verdict from now on, so the bar's button acts on it
   * without the body being opened again.
   */
  uint8_t may_always_allow;
  /**
   * Nonzero where the verdict, or the engine, permits content the document on screen was
   * drawn withholding — the one case to open the body again, because only a new document can
   * load what the body view was already refused. Zero means the body stays as it is.
   */
  uint8_t permits_more;
  /**
   * Nonzero where the message's own header declares FR-42's destination. Whatever this says,
   * a shell showing one reads it again with [`sift_document_unsubscribe`], because the
   * verdict also decides its warning.
   */
  uint8_t declares_unsubscribe;
} SiftReconsidered;

/**
 * The answer to [`sift_request_verdict`]: as [`SiftDocumentCallback`], with what the verdict
 * changes, valid for the callback only (D-66). Null unless `Ok`.
 */
typedef void (*SiftVerdictCallback)(void *context,
                                    uint64_t ticket,
                                    SiftStatus status,
                                    uint64_t retry_after_millis,
                                    const SiftReconsidered *reconsidered);

/**
 * The answer to [`sift_request_source`]: as [`SiftDocumentCallback`], with the message's
 * whole source as inert text, valid for the callback only (D-66). Null unless `Ok`.
 */
typedef void (*SiftSourceCallback)(void *context,
                                   uint64_t ticket,
                                   SiftStatus status,
                                   uint64_t retry_after_millis,
                                   SiftStr source);

/**
 * One attachment, as FR-10 lists it. Nothing here has been downloaded.
 */
typedef struct {
  /**
   * The identifier a save takes. Opaque above the adapter.
   */
  SiftStr part;
  /**
   * What the sender declared. Advisory, and one of three sources.
   */
  SiftStr media_type;
  /**
   * The sender's name, normalized for chrome under NFR-54.
   */
  SiftStr display_name;
  /**
   * The name a save would derive under NFR-53. Shown beside the sender's where they
   * differ, because a name that changed silently is one the user did not agree to.
   */
  SiftStr file_name;
  /**
   * What the provider says it costs. Advisory: L-13 bounds what is transferred.
   */
  uint64_t declared_size;
  /**
   * [`SIFT_WARN_DECLARED`], [`SIFT_WARN_EXTENSION`] and [`SIFT_WARN_DISAGREES`], or-ed.
   * Non-zero means FR-10's explicit warning is required before opening.
   */
  uint32_t warning;
} SiftAttachment;

/**
 * A contiguous, borrowed array of fixed-layout records.
 *
 * The alternative — an opaque row handle with a per-field accessor — was excluded
 * arithmetically rather than on taste. FR-6's list row carries about ten fields, and
 * NFR-6 requires 60 fps with **zero dropped frames over a 10,000-row fling**. That is a
 * hundred thousand boundary crossings per fling, against one delivery.
 *
 * # Safety
 *
 * Borrowed for the duration of the delivery. Each record's text fields are [`SiftStr`]
 * pointing into layer-owned storage with the same lifetime.
 */
typedef struct {
  const SiftAttachment *ptr;
  size_t len;
} SiftRows_SiftAttachment;

/**
 * The answer to [`sift_request_attachments`]: as [`SiftDocumentCallback`], with FR-10's
 * rows, valid for the callback only (D-66). Empty unless `Ok`.
 */
typedef void (*SiftAttachmentsCallback)(void *context,
                                        uint64_t ticket,
                                        SiftStatus status,
                                        uint64_t retry_after_millis,
                                        SiftRows_SiftAttachment rows);

/**
 * One refused fetching position, and the rule that refused it.
 *
 * The strings borrow from the open document and die with it.
 */
typedef struct {
  /**
   * Where it appeared, so the disclosure says *what* was lost rather than only how much.
   */
  SiftStr element;
  SiftStr attribute;
  /**
   * The address, decoded and bidi-stripped. Safe to render in native chrome.
   */
  SiftStr displayed;
  /**
   * Why. Where no filter list is loaded this says so, rather than naming a rule that did
   * not run — a user who believes a rule matched believes in a protection that is absent.
   */
  SiftStr rule;
} SiftWithheld;

/**
 * A contiguous, borrowed array of fixed-layout records.
 *
 * The alternative — an opaque row handle with a per-field accessor — was excluded
 * arithmetically rather than on taste. FR-6's list row carries about ten fields, and
 * NFR-6 requires 60 fps with **zero dropped frames over a 10,000-row fling**. That is a
 * hundred thousand boundary crossings per fling, against one delivery.
 *
 * # Safety
 *
 * Borrowed for the duration of the delivery. Each record's text fields are [`SiftStr`]
 * pointing into layer-owned storage with the same lifetime.
 */
typedef struct {
  const SiftWithheld *ptr;
  size_t len;
} SiftRows_SiftWithheld;

/**
 * One navigation target, as FR-30 requires it be shown.
 */
typedef struct {
  /**
   * Punycode-decoded and bidi-**stripped** — the opposite of what NFR-54 does to a display
   * name, because a URL's component order carries meaning and prose's does not.
   */
  SiftStr displayed;
  /**
   * What will actually be opened.
   */
  SiftStr target;
  /**
   * The wrapper this was recovered from, or null where there was none. Never followed to
   * find out where it goes — following it *is* the tracking event.
   */
  SiftStr wrapper;
  /**
   * A `mailto:`, shown and reported as needing a mail handler rather than omitted.
   */
  uint8_t needs_a_mail_handler;
} SiftLink;

/**
 * A contiguous, borrowed array of fixed-layout records.
 *
 * The alternative — an opaque row handle with a per-field accessor — was excluded
 * arithmetically rather than on taste. FR-6's list row carries about ten fields, and
 * NFR-6 requires 60 fps with **zero dropped frames over a 10,000-row fling**. That is a
 * hundred thousand boundary crossings per fling, against one delivery.
 *
 * # Safety
 *
 * Borrowed for the duration of the delivery. Each record's text fields are [`SiftStr`]
 * pointing into layer-owned storage with the same lifetime.
 */
typedef struct {
  const SiftLink *ptr;
  size_t len;
} SiftRows_SiftLink;

/**
 * FR-42's destination, and what its confirmation has to say of it (D-138).
 */
typedef struct {
  /**
   * The address, shown and opened as any other link is.
   */
  SiftLink link;
  /**
   * The host the address names, for the confirmation to state alone: an address with a long
   * path hides it. Worked out here, so a shell never reads an address for itself.
   */
  SiftStr host;
  /**
   * Nonzero where the address is `http`: say the connection is not encrypted.
   */
  uint8_t unencrypted;
  /**
   * Nonzero where FR-28 attests nobody as the sender: warn that opening the address can tell
   * them this one is in use.
   */
  uint8_t unattested;
} SiftUnsubscribe;

/**
 * One of an event's times. The shell writes it out in the person's own locale (D-56).
 */
typedef struct {
  /**
   * [`SIFT_MOMENT_NONE`], [`SIFT_MOMENT_INSTANT`], [`SIFT_MOMENT_DAY`] or
   * [`SIFT_MOMENT_CLOCK`], which says how `millis` is read.
   */
  uint32_t form;
  /**
   * Milliseconds since the Unix epoch. Signed: a date before 1970 is a date.
   */
  int64_t millis;
  /**
   * The zone a clock reading was named in. Null for every other form.
   */
  SiftStr zone;
} SiftMoment;

/**
 * The event an invitation describes — FR-45, for a native card above the body.
 *
 * **Read-only.** Nothing on this boundary answers an invitation: a response is a message, and
 * Sift sends none. The strings are the sender's, normalized for chrome under NFR-54 and
 * bounded at L-25; each is null where the message states nothing.
 */
typedef struct {
  /**
   * [`SIFT_INVITATION_REQUEST`], [`SIFT_INVITATION_UPDATE`] or
   * [`SIFT_INVITATION_CANCELLATION`].
   */
  uint32_t kind;
  /**
   * Nonzero where the event repeats, so the times are those of one occurrence.
   */
  uint8_t repeats;
  SiftStr title;
  SiftStr location;
  /**
   * The organizer's name, which is only a claim: shown beside the address and never alone
   * where there is one.
   */
  SiftStr organizer_name;
  SiftStr organizer_address;
  SiftMoment start;
  /**
   * The last moment, or for a whole day the last day, that the event covers. Of no form
   * where the event states no end or ends as it starts.
   */
  SiftMoment end;
} SiftInvitation;

/**
 * NFR-53's plan: where an attachment would be written, resolved and shown before the write.
 */
typedef struct {
  /**
   * Names the plan. [`sift_write_attachment`] takes this rather than a path, so the path
   * that is written is the one that was shown — re-deriving at write time is exactly how
   * those two come apart.
   */
  uint64_t plan;
  /**
   * The **exact** final path, including any disambiguating suffix.
   */
  SiftStr final_path;
  /**
   * Whether the derived name differs from the sender's, which is worth saying out loud.
   */
  uint8_t renamed;
  uint64_t declared_size;
} SiftSavePlan;

/**
 * What a completed save wrote, and what the bytes turned out to be.
 */
typedef struct {
  uint64_t written;
  /**
   * The warning bits again, now including the source that only exists once the content
   * does. A `.pdf` whose bytes begin `MZ` is the case FR-10 wrote the rule for.
   */
  uint32_t warning;
} SiftSaveOutcome;

/**
 * The answer to [`sift_request_attachment_save`]: as [`SiftDocumentCallback`], with what was
 * written, valid for the callback only (D-66). Null unless `Ok`.
 *
 * **A save is never superseded.** Each is a file somebody confirmed by its path, so a second
 * save from the same context does not make the first stale, and every save is answered with
 * what it did.
 */
typedef void (*SiftSaveCallback)(void *context,
                                 uint64_t ticket,
                                 SiftStatus status,
                                 uint64_t retry_after_millis,
                                 const SiftSaveOutcome *outcome);

/**
 * What the broker said about one resource load.
 *
 * Three answers, kept apart. "Sift refused this" and "this did not arrive" are different
 * facts, and FR-12 insists such pairs stay distinct — a reader that showed one as the other
 * would tell a person their mail was being censored, or that it was fine when it was not.
 * A transparent newtype rather than a C enum, deliberately.
 *
 * cbindgen emits an enum as *both* a tagged `enum` and a `typedef`, and a Swift importer sees
 * two things with one name — which is ambiguous at the use site and cannot be disambiguated
 * without naming the module. A transparent wrapper with associated constants emits one
 * typedef and a set of `#define`s, which is unambiguous in every consumer.
 */
typedef uint32_t SiftResourceAnswer;
/**
 * The bytes are available.
 */
#define SiftResourceAnswer_BYTES 0
/**
 * Deterministically refused, with a reason the reader can render.
 */
#define SiftResourceAnswer_BLOCKED 1
/**
 * Could not be produced — a revoked token, a missing blob, a fabricated address.
 *
 * **Distinct from blocked, and the distinction is load-bearing.** "Sift refused this" and
 * "this did not arrive" are different facts, and a fabricated or stale address resolving
 * here is a defect being caught rather than a resource being refused.
 */
#define SiftResourceAnswer_UNAVAILABLE 2

/**
 * An allowed resource on its way to the body view. Opaque to a shell.
 *
 * Owns everything the fetch needs and **nothing of the layer's**: no session, no pointer back
 * to the application, only a share of which way images are to leave. So a stream can be read on any thread, outlives nothing it depends on,
 * and is untouched by a shutdown that happens while it is being read — the layer's part ended
 * when the broker granted it.
 */
typedef struct {
  uint8_t _private[0];
} SiftResourceStream;

/**
 * One tag a shell offers to choose from (#312).
 */
typedef struct {
  /**
   * What to draw: normalized and isolated under NFR-54, like every name that crosses here.
   * Whoever can label a message chooses it.
   */
  SiftStr name;
  /**
   * What to hand [`sift_invoke_action`] as `message.add-tag`'s or `message.remove-tag`'s
   * parameter. **Never drawn.** It is the same name without the isolation, which would
   * otherwise become part of a tag created from it.
   */
  SiftStr value;
} SiftTag;

/**
 * A contiguous, borrowed array of fixed-layout records.
 *
 * The alternative — an opaque row handle with a per-field accessor — was excluded
 * arithmetically rather than on taste. FR-6's list row carries about ten fields, and
 * NFR-6 requires 60 fps with **zero dropped frames over a 10,000-row fling**. That is a
 * hundred thousand boundary crossings per fling, against one delivery.
 *
 * # Safety
 *
 * Borrowed for the duration of the delivery. Each record's text fields are [`SiftStr`]
 * pointing into layer-owned storage with the same lifetime.
 */
typedef struct {
  const SiftTag *ptr;
  size_t len;
} SiftRows_SiftTag;

/**
 * One row of an account's tag tree, as a sidebar draws it (#341).
 */
typedef struct {
  /**
   * The row's own part of the name, below its parent's: normalized and isolated under
   * NFR-54, like [`SiftTag`]'s `name`.
   */
  SiftStr name;
  /**
   * The whole name, as [`sift_observe_tag`] and a tag gesture take it. **Never drawn.**
   */
  SiftStr value;
  /**
   * How deep it sits: zero at the top. Its parent is the nearest row before it one level
   * up.
   */
  uint32_t depth;
  /**
   * Nonzero where a message carries this tag. Zero where the row is there only because a
   * tag nested beneath it is: it holds no messages of its own, and is not somewhere to go.
   */
  uint8_t carried;
} SiftTagNode;

/**
 * A contiguous, borrowed array of fixed-layout records.
 *
 * The alternative — an opaque row handle with a per-field accessor — was excluded
 * arithmetically rather than on taste. FR-6's list row carries about ten fields, and
 * NFR-6 requires 60 fps with **zero dropped frames over a 10,000-row fling**. That is a
 * hundred thousand boundary crossings per fling, against one delivery.
 *
 * # Safety
 *
 * Borrowed for the duration of the delivery. Each record's text fields are [`SiftStr`]
 * pointing into layer-owned storage with the same lifetime.
 */
typedef struct {
  const SiftTagNode *ptr;
  size_t len;
} SiftRows_SiftTagNode;

/**
 * One saved search, as a shell draws it as a smart folder — FR-44.
 */
typedef struct {
  /**
   * Its identity: never zero, and never issued twice.
   */
  int64_t id;
  /**
   * What the user called it.
   */
  SiftStr name;
  /**
   * The query as the user wrote it — what a shell puts in its search field and hands
   * [`sift_search`] when the smart folder is selected.
   */
  SiftStr query;
  /**
   * The account it is narrowed to, as [`sift_accounts`] lists it, or zero for every account
   * — [`sift_search`]'s `account`.
   */
  SiftId account;
  /**
   * The folder of that account it is narrowed to, as [`sift_folders`] lists it, or zero for
   * all of them — [`sift_search`]'s `folder`.
   */
  int64_t folder;
  /**
   * How many messages it matches locally, at most L-43.
   */
  uint32_t matches;
  /**
   * One where more match than `matches` says — L-43 reached, so a shell draws a floor.
   */
  uint8_t more;
  /**
   * One where there is no count: it has not been counted since it was made or changed, or its
   * account or folder is gone. `matches` and `more` are zero, and a shell draws no count
   * rather than a zero. A store that refused a later count is not one of these: the last
   * count stands, and the refresh is answered `Failed`.
   */
  uint8_t uncounted;
} SiftSavedSearch;

/**
 * A contiguous, borrowed array of fixed-layout records.
 *
 * The alternative — an opaque row handle with a per-field accessor — was excluded
 * arithmetically rather than on taste. FR-6's list row carries about ten fields, and
 * NFR-6 requires 60 fps with **zero dropped frames over a 10,000-row fling**. That is a
 * hundred thousand boundary crossings per fling, against one delivery.
 *
 * # Safety
 *
 * Borrowed for the duration of the delivery. Each record's text fields are [`SiftStr`]
 * pointing into layer-owned storage with the same lifetime.
 */
typedef struct {
  const SiftSavedSearch *ptr;
  size_t len;
} SiftRows_SiftSavedSearch;

/**
 * One declared in-memory cache, as FR-34's panel shows it.
 *
 * The budget beside the live size, because either without the other says nothing: a cache is
 * within its bound or it is not, and a reader of the panel is who checks.
 */
typedef struct {
  SiftStr name;
  /**
   * Bytes held now.
   */
  uint64_t live_bytes;
  /**
   * The explicit byte budget. Never zero: a cache with none is not declared.
   */
  uint64_t budget_bytes;
  uint64_t entries;
  uint64_t hits;
  uint64_t misses;
  /**
   * Entries given up before they were finished with — the eviction policy at work.
   */
  uint64_t evictions;
} SiftCache;

/**
 * A contiguous, borrowed array of fixed-layout records.
 *
 * The alternative — an opaque row handle with a per-field accessor — was excluded
 * arithmetically rather than on taste. FR-6's list row carries about ten fields, and
 * NFR-6 requires 60 fps with **zero dropped frames over a 10,000-row fling**. That is a
 * hundred thousand boundary crossings per fling, against one delivery.
 *
 * # Safety
 *
 * Borrowed for the duration of the delivery. Each record's text fields are [`SiftStr`]
 * pointing into layer-owned storage with the same lifetime.
 */
typedef struct {
  const SiftCache *ptr;
  size_t len;
} SiftRows_SiftCache;

/**
 * Which step refused the launch's open — #231. What the shell words the startup alert from,
 * and nothing a person wrote: D-56 leaves every word to the shell.
 *
 * A `#[repr(transparent)]` newtype with constants rather than a C enum, for the reason
 * [`SiftJunkReporting`] is one.
 */
typedef uint32_t SiftOpenRefusal;
/**
 * The open was not refused, or has not been answered.
 */
#define SiftOpenRefusal_NONE 0
/**
 * The container's directory could not be made.
 */
#define SiftOpenRefusal_ROOT 1
/**
 * The credential store could not be read, or held no usable installation secret (D-71).
 */
#define SiftOpenRefusal_CREDENTIAL_STORE 2
/**
 * The registry — the record of which accounts exist — did not open, did not authenticate
 * under the installation secret, or could not be read.
 */
#define SiftOpenRefusal_REGISTRY 3
/**
 * An account's key could not be read.
 */
#define SiftOpenRefusal_ACCOUNT_KEY 4
/**
 * An account's own files did not open or authenticate (D-73), or could not be read.
 */
#define SiftOpenRefusal_ACCOUNT_STORE 5
/**
 * An account's journal could not be read back into its queue.
 */
#define SiftOpenRefusal_JOURNAL 6

/**
 * The launch's refused open, as [`sift_open_refusal`] reads it.
 */
typedef struct {
  /**
   * Which step refused.
   */
  SiftOpenRefusal reason;
  /**
   * Whether [`sift_request_set_aside_registry`] would be taken: the registry refused, and
   * no account's files are beside it, so setting it aside loses nothing. Never set for any
   * other reason.
   */
  uint8_t can_set_aside;
} SiftOpenRefused;

/**
 * Initialize the layer.
 *
 * The shell supplies its host callbacks **once**, here — D-67's set is process-scoped and
 * is unregistered only at shutdown, because a host callback has no observation and therefore
 * no generation to discard by.
 *
 * **It opens nothing** (#271). Opening the container reads every account's key from the
 * credential store and opens every account's files, and a launch that did that here made the
 * shell's loop wait for it before anything was drawn. The layer is handed back at once over
 * an application with no accounts; the shell draws its starting state and asks for the open
 * with [`sift_request_open`], whose answer says the accounts are there — or that the launch
 * is refused. Until that answer, a shell calls nothing that changes the application: what it
 * calls reads one with no accounts, and the open replaces it.
 *
 * # Safety
 * `out` must be a valid writable pointer to a `*mut SiftApp`.
 */
SiftStatus sift_initialize(SiftHostCallbacks callbacks, SiftInit init, SiftApp **out);

/**
 * Tear the layer down.
 *
 * D-70's teardown is bounded and **flushes nothing**; this is the entry point that starts
 * it, and it must not block on D-48's cancellation.
 *
 * # Safety
 * `app` must have come from [`sift_initialize`] and must not be used afterwards.
 */
SiftStatus sift_shutdown(SiftApp *app);

/**
 * Invoke an action by its stable identifier — D-98.
 *
 * **This is how a shell mutates anything.** The action set is an ABI surface, the palette
 * is a filtered view of the same register, and the test harness invokes through this exact
 * entry point rather than a test-only door.
 *
 * # Safety
 * `app` must be valid; `id` must point to `id_len` bytes of UTF-8.
 */
SiftStatus sift_invoke_action(SiftApp *app,
                              const uint8_t *id,
                              size_t id_len,
                              const uint8_t *parameter,
                              size_t parameter_len,
                              uint8_t confirmed,
                              SiftGesture *out);

/**
 * What could be undone right now.
 *
 * D-86 puts this record **in the layer**, and this is why it can be: a window shell is
 * destroyed when its window closes, in a product that runs with no window at all, so a
 * countdown owned by a view dies with the view. The always-on surface reads the same record
 * through the same entry point.
 *
 * `timed` distinguishes FR-15's countdown from ordinary reversibility. Every intent but
 * permanent delete stays reversible for as long as the message exists; only intents that
 * remove the message from view get a *window*, because those are the ones where the user has
 * nothing left to click. A countdown on every message the reader marks read would make the
 * mechanism worthless by making it constant.
 *
 * # Safety
 * `app` and `out` must be valid.
 */
SiftStatus sift_undoable(SiftApp *app, SiftUndoable *out);

/**
 * How many accounts this installation has — including the ones a previous run added.
 *
 * **A shell asks rather than counting what it has seen.** The macOS shell kept a counter that
 * began at zero every launch, so every launch took the account-less branch and offered to add
 * an account the user had already added: the container had the mail, sealed, with its queue
 * rebuilt from its journal, and the first-run screen was drawn over it.
 *
 * Zero is the genuine account-less state, and it is what makes the add-account flow the right
 * thing to show rather than an empty inbox.
 *
 * # Safety
 * `app` must be valid.
 */
uint32_t sift_account_count(SiftApp *app);

/**
 * Every account the container holds.
 *
 * The rows are borrowed for the duration of the call, like every other row array here, and
 * the text behind them lives in the layer until the next call replaces it.
 *
 * # Safety
 * `app` and `out` must be valid.
 */
SiftStatus sift_accounts(SiftApp *app, SiftRows_SiftAccount *out);

/**
 * Every folder of one account that the provider still enumerates — #196.
 *
 * The rows are the tree walked depth first (#285): each folder is followed by everything
 * beneath it, and carries its `depth` and `parent`. Within a level, folders with a role come
 * first in a fixed order, then the provider's other standard folders, then the rest by name
 * regardless of case. A retired folder (D-83) is not listed, because it is not somewhere a
 * message can go. The rows are borrowed like every other row array here, and the text behind
 * them lives in the layer until the next call replaces it.
 *
 * **As last read, by the refresh [`sift_request_counts`] asks for** (D-152): this reads no
 * store and waits for nothing. [`SiftStatus::Failed`] is an account whose folders have not been
 * read yet, or one this installation does not hold. **It is not an account with no folders**,
 * which is `Ok` and no rows: a shell keeps drawing what it last drew, and forgets nothing it
 * remembers about them.
 *
 * # Safety
 * `app` and `out` must be valid.
 */
SiftStatus sift_folders(SiftApp *app, SiftId account, SiftRows_SiftFolder *out);

/**
 * Read every account's folders, their unread counts and its tags again, off the shell's loop
 * — what [`sift_folders`], [`sift_account_tags`] and [`sift_account_tag_tree`] then answer with
 * (D-152).
 *
 * **Returns at once.** The answer arrives through `callback` once, on the shell's main loop,
 * its account always zero: the moment to call those and draw what they say. `Ok` means
 * everything was read. `Failed` and `Panicked` mean something was not; that keeps the value it
 * had, and the rest is new, so a shell draws in every case.
 *
 * **A shell asks when something may have changed them** — a list was delivered, a gesture was
 * made, an account's condition moved — and never on a timer of its own. Asks made while an
 * earlier one has not begun are answered together by one reading; one made while a reading is
 * running is answered by the next. `Failed` from this call itself means the layer is shutting
 * down, and the callback is never called.
 *
 * # Safety
 * `app` and `ticket` must be valid; `context` must stay valid until the callback for this
 * ticket has returned.
 */
SiftStatus sift_request_counts(SiftApp *app,
                               SiftAnswerCallback callback,
                               void *context,
                               uint64_t *ticket);

/**
 * Open the container the launch named, and everything the last run left in it — on the
 * layer's worker (#271).
 *
 * **Returns at once.** The accounts are read from the registry, each one's key from the
 * credential store, and each one's files opened sealed with its queue rebuilt from its journal
 * — none of it on the shell's loop, which draws its starting state meanwhile. The answer
 * arrives through `callback` once, on the shell's main loop: `Ok` once the accounts are there
 * to list and the wheel is armed for them, `Failed` for a **refused launch**.
 *
 * A refused launch rather than a degraded one, as it always was: an empty application over a
 * container that is there would look like the person's mail had gone, and a scratch root
 * beside it would quietly start a second installation. D-71's rule is the same shape — a
 * security guarantee that is absent refuses.
 *
 * Asked once per layer. `Failed` from this call itself means it was already asked, or the
 * layer is shutting down.
 *
 * # Safety
 * `app` and `ticket` must be valid; `context` must stay valid until the callback for this
 * ticket has returned.
 */
SiftStatus sift_request_open(SiftApp *app,
                             SiftAnswerCallback callback,
                             void *context,
                             uint64_t *ticket);

/**
 * FR-4 — remove an account, by D-89's identity: its files, its credentials, its per-account
 * settings, and everything in this process that still names it — on the layer's worker
 * (#271).
 *
 * **By identity rather than by label**, unlike every other account-taking entry point here.
 * A confirmation is on screen for as long as the person reading it likes, and a label can come
 * to mean a different account in the meantime — a re-authentication that adds the same
 * mailbox again is exactly that. The one call that cannot be undone takes the one handle that
 * cannot be reused.
 *
 * **Returns at once**, and the answer arrives through `callback` on the shell's main loop.
 * Erasing reaches the credential store and the disk, so none of it is made on the loop.
 *
 * # The teardown, in order
 *
 * A job already running for this account is not waited for: a sync or a flush holds the
 * session only across its store steps (D-122), so its next one finds no account with this
 * identity and writes nothing but the answer to what it had already sent. The first held step
 * takes the account out of the list, re-arms the wheel without it and forgets what this
 * boundary remembered about it — the last condition told, new mail not yet announced. Then,
 * with the session let go of, its credentials and files are erased; then its registry rows
 * go, in one transaction, and the observations anchored on it are cancelled.
 *
 * **A refusal is answered [`SiftStatus::Failed`] with the account listed again** (D-147): part of
 * it may already be erased, its observations are still live, and it may be asked for again.
 * Where its keys had begun to go, the next launch finishes the removal.
 *
 * **This is the confirmed call.** It removes; asking is the shell's, through D-98's
 * `app.remove-account`, and the confirmation states what is lost from [`SiftAccount`]'s
 * `queued` before this is reached.
 *
 * # Revocation
 *
 * Where it is possible and safe, the account's grant is then revoked at the provider — on the
 * worker, after the erasure, and never in its way. The answer does not wait for it and does
 * not report on it: the account is gone whether or not the provider answers.
 *
 * # Safety
 * `app` and `ticket` must be valid; `context` must stay valid until the callback for this
 * ticket has returned.
 */
SiftStatus sift_request_forget_account(SiftApp *app,
                                       SiftId account,
                                       SiftAnswerCallback callback,
                                       void *context,
                                       uint64_t *ticket);

/**
 * Replace the installation's own secret — D-43's discard-and-refill (#154).
 *
 * The secret addresses and seals the shared store of downloaded message files, so replacing
 * it **discards that store** and the provider refills it as messages are opened. The record
 * of accounts, their write authorisations and every setting are under the same secret and are
 * kept: they are sealed again under the new one before the old one is destroyed.
 *
 * **A shell MUST word it as a discard and a refill, never as a rotation** (D-76), and MUST
 * confirm it first; this is the confirmed call.
 *
 * **Returns at once**, and the answer arrives through `callback` on the shell's main loop, its
 * account always zero. `Failed` means it was not finished and nothing recorded was lost; where
 * it had begun, the next launch finishes it.
 *
 * # Safety
 * `app` and `ticket` must be valid; `context` must stay valid until the callback for this
 * ticket has returned.
 */
SiftStatus sift_request_discard_and_refill(SiftApp *app,
                                           SiftAnswerCallback callback,
                                           void *context,
                                           uint64_t *ticket);

/**
 * Authorize, or withdraw authorization for, writes to one account.
 *
 * **An account is added watching and nothing else**, and this is the only thing that changes
 * it. Until it existed, triage on a macOS account was journaled durably, applied
 * optimistically, and could never be issued — the posture was settable from the test harness
 * and from nowhere a person could reach.
 *
 * Withdrawing takes effect immediately for anything not yet issued. Intents already on the
 * wire are not recalled: a request that has left cannot be unsent, and pretending otherwise
 * is the one lie a mutation queue must not tell.
 *
 * # Safety
 * `app` must be valid; `label` must point to `label_len` bytes of UTF-8.
 */
SiftStatus sift_set_writes_enabled(SiftApp *app,
                                   const uint8_t *label,
                                   size_t label_len,
                                   uint8_t enabled);

/**
 * Try a stopped change again — D-85, over a row of [`sift_queue`] whose `can_retry` is set.
 *
 * It is `Pending` once more with the whole of L-17, takes its place as the latest gesture
 * against its message, and is sent by the account's next flush. Nothing is sent here.
 *
 * `confirmed` is nonzero where the person was asked. Only a permanent delete needs it, and
 * without it one is refused.
 *
 * `Failed` where the change is not one that can be tried again, or it could not be recorded;
 * either way it is as it was.
 *
 * # Safety
 * `app` must be valid; `label` must point to `label_len` bytes of UTF-8.
 */
SiftStatus sift_retry_intent(SiftApp *app,
                             const uint8_t *label,
                             size_t label_len,
                             SiftId intent,
                             uint8_t confirmed);

/**
 * Let a stopped change go — D-85: out of the queue, never sent, and the message stays as the
 * server has it. Taken for any `Expired` or `Quarantined` row, `unrecognised` included.
 *
 * `Failed` where the change has not stopped, or its removal could not be recorded; either way
 * it is still queued.
 *
 * # Safety
 * `app` must be valid; `label` must point to `label_len` bytes of UTF-8.
 */
SiftStatus sift_dismiss_intent(SiftApp *app, const uint8_t *label, size_t label_len, SiftId intent);

/**
 * Ask for what is queued for one account to be sent, once — FR-34's runtime panel (#262).
 *
 * **Returns at once.** The flush runs on the layer's worker, holding the session only across
 * the queue work and never across its round trip (D-122), and its answer arrives through
 * `callback` on the shell's main loop, exactly once for the ticket written to `ticket`. The
 * flush a person never asked for — the wheel's, once a minute — runs on the same worker (#49);
 * this is the panel's deliberate one.
 *
 * Two asks for one account before its flush begins are one flush, and both are answered with
 * it. One asked once a flush of that account is already out is answered by another, so what
 * was queued after the first began is sent too.
 *
 * A label no account has is answered as failed, on the worker, as a sync's is. `Failed` from
 * this call itself means the label is not UTF-8 or the layer is shutting down.
 *
 * # Safety
 * `app` and `ticket` must be valid; `label` must point to `label_len` bytes of UTF-8;
 * `context` must stay valid until the callback for this ticket has returned.
 */
SiftStatus sift_request_flush(SiftApp *app,
                              const uint8_t *label,
                              size_t label_len,
                              SiftFlushCallback callback,
                              void *context,
                              uint64_t *ticket);

/**
 * FR-15 — reverse the last reversible gesture.
 *
 * **Not an action.** `undo.last-gesture` is in D-98's register and has no intent behind it, so
 * invoking it through [`sift_invoke_action`] returns success and does nothing — which is what
 * the undo toast was wired to. The reversal is a gesture of its own shape: it acts over
 * D-85's undo group rather than over a message, so a bulk operation reverses as the one
 * gesture FR-17 promises.
 *
 * # Safety
 * `app` and `out` must be valid.
 */
SiftStatus sift_undo_last(SiftApp *app, SiftGesture *out);

/**
 * The URI scheme this client's authorization callback comes back on — D-36 and D-109.
 *
 * # Why a shell asks rather than derives
 *
 * It is one rule, and it is not the obvious one: a provider that lets an application name its
 * own redirect gets Sift's scheme, and one that does not — Google's iOS/macOS client type is
 * the case that forced this — accepts exactly one, the client identifier reversed. D-17 exists
 * to stop two shells growing two answers to a question like that, so the derivation stays in
 * `sift-foundation` and this is how a shell reaches it.
 *
 * It is derived from the client this installation was configured with **for `kind`**, which
 * the layer was given at initialization — so a shell that asks this and a flow that declares
 * a redirect cannot answer differently. Two kinds can require two different schemes.
 *
 * A shell needs it to tell the platform which scheme a callback will arrive on. It is empty
 * where no client is configured for the kind, and a shell must not begin an authorization in
 * that case.
 *
 * The string lives in the layer until the next call that asks for one.
 *
 * # Safety
 * `app` and `out` must be valid; `kind` must point to `kind_len` bytes of UTF-8.
 */
SiftStatus sift_callback_scheme(SiftApp *app, const uint8_t *kind, size_t kind_len, SiftStr *out);

/**
 * Every provider this installation can add an account of, in the register's order: the
 * browser sign-ins first, then the kinds added by password.
 *
 * A browser kind with no client configured is **absent**, not offered and broken — the rule
 * the capability model applies to every other affordance. A kind added by password has no
 * client to be missing, so it is always listed.
 *
 * The rows are borrowed until the next call; the text they point at is the register's and
 * lives for the process.
 *
 * # Safety
 * `app` and `out` must be valid.
 */
SiftStatus sift_providers(SiftApp *app, SiftRows_SiftProvider *out);

/**
 * D-36 — begin an authorization, and hand back the address to open in a browser.
 *
 * **The scheme registration is checked before the user goes anywhere.** Discovering it
 * afterwards means they have already granted consent and returned to nothing, and the
 * resulting page is a browser error rather than anything Sift can explain.
 *
 * The address is held by the layer until the flow completes or another begins, because the
 * verifier behind it is: PKCE binds the exchange to the process that started it, and a shell
 * holding the state would be a shell that could be asked to complete a flow it did not begin.
 *
 * `kind` is one a [`sift_providers`] row handed out. The client is the one this installation
 * was configured with for it, stated at initialization. It is not a parameter because it
 * was one: a shell repeating it at every call is a shell that can disagree with the bundle it
 * is running out of. A kind this build does not have, or has no client for, is refused.
 *
 * # Safety
 * `app` and `out` must be valid; `kind` must point to `kind_len` bytes of UTF-8.
 */
SiftStatus sift_begin_authorization(SiftApp *app,
                                    const uint8_t *kind,
                                    size_t kind_len,
                                    SiftStr *out);

/**
 * Finish an authorization from the address the system handed back, and add the account —
 * on the layer's worker (#271).
 *
 * The callback arrives through the registered URI scheme — **not a socket**, because NFR-24
 * admits none for any purpose. It is also one of only two local attack surfaces Sift has, so
 * a callback whose state matches no flow in progress is answered as failed and nothing else:
 * D-88's state parameter is doing real work here rather than being ceremony.
 *
 * **Returns at once.** The code is redeemed at the token endpoint, the pair stored in the
 * credential store and the mailbox's address asked for with the session let go of; only the
 * account's creation is held. The answer arrives through `callback` on the shell's main loop,
 * with the account added. `Failed` from this call itself means a string is not UTF-8, no
 * browser sign-in was begun, or the layer is shutting down.
 *
 * # Safety
 * `app` and `ticket` must be valid; both strings must point to their lengths in UTF-8;
 * `context` must stay valid until the callback for this ticket has returned.
 */
SiftStatus sift_request_authorization(SiftApp *app,
                                      const uint8_t *callback_url,
                                      size_t callback_url_len,
                                      const uint8_t *display_name,
                                      size_t display_name_len,
                                      SiftAnswerCallback callback,
                                      void *context,
                                      uint64_t *ticket);

/**
 * FR-1 — add an account of a kind reached at a server the person names, as a user name with a
 * password, **once the server has accepted them** (#248).
 *
 * `kind` is one a [`sift_providers`] row handed out with `takes_password` set. The server
 * address is what the person typed: an HTTPS address with a host and at most a port, which
 * the layer normalises — a plain `http` address is refused.
 *
 * **Two answers.** The return is about what was typed: `Ok` means it was usable and the
 * server is being asked; `Failed` means the kind is not added by password, the address, user
 * name or password is unusable, or the label is taken — nothing is sent and nothing is
 * stored. The server's answer arrives later through `callback`, on the shell's main loop
 * (D-48), with one of the `SIFT_SIGN_IN_*` outcomes: the main loop never waits on the
 * network for it.
 *
 * **On the worker, the server is asked first** — its session discovered as this user, with
 * the application released (D-122) — and only once it has accepted the sign-in is the
 * account created and the password written to the credential store (D-88, NFR-23). A sign-in
 * the server did not accept adds nothing and stores nothing. The account starts read-only
 * (D-110); ask for its first sync with [`sift_sync_account`] once the answer says it was
 * added.
 *
 * One sign-in at a time: a newer call, or [`sift_cancel_sign_in`], supersedes one still being
 * checked, and a superseded sign-in neither answers nor adds its account.
 *
 * # Safety
 * `app` must be valid; every string must point to its length in UTF-8. `context` must stay
 * valid until the answer arrives or [`sift_cancel_sign_in`] returns.
 */
SiftStatus sift_add_password_account(SiftApp *app,
                                     const uint8_t *kind,
                                     size_t kind_len,
                                     const uint8_t *server,
                                     size_t server_len,
                                     const uint8_t *username,
                                     size_t username_len,
                                     const uint8_t *password,
                                     size_t password_len,
                                     const uint8_t *display_name,
                                     size_t display_name_len,
                                     SiftSignInCallback callback,
                                     void *context);

/**
 * Stop waiting for a password sign-in — the add window closed, or the person went back.
 *
 * After this returns no answer is delivered, so a shell may free the context it handed
 * [`sift_add_password_account`]; and a sign-in whose server has not yet answered **adds no
 * account** when it does. A sign-in already added before this call stays added — the
 * account list says so. Synchronous for the reason [`sift_cancel_search`] is.
 *
 * # Safety
 * `app` must be valid.
 */
SiftStatus sift_cancel_sign_in(SiftApp *app);

/**
 * FR-2 for an account added by password — enter a new one, for an account whose password its
 * server refused, or that was changed there — on the layer's worker (#271).
 *
 * It replaces the stored password and ends *needs authentication*. **Returns at once**: the
 * write to the credential store is made with the session let go of, and the answer arrives
 * through `callback` on the shell's main loop. Nothing is sent to the server: the next sync,
 * on the worker, is what learns whether it accepts the password. The answer is `Failed`
 * where there is no such account, it does not sign in with a password, the password is
 * empty, or the credential store refused. `Failed` from this call itself means a string is
 * not UTF-8 or the layer is shutting down.
 *
 * # Safety
 * `app` and `ticket` must be valid; `label` and `password` must point to their lengths in
 * UTF-8; `context` must stay valid until the callback for this ticket has returned.
 */
SiftStatus sift_request_set_password(SiftApp *app,
                                     const uint8_t *label,
                                     size_t label_len,
                                     const uint8_t *password,
                                     size_t password_len,
                                     SiftAnswerCallback callback,
                                     void *context,
                                     uint64_t *ticket);

/**
 * D-89 — the label of another account that appears to be the same mailbox as this one, or
 * empty where none does.
 *
 * Asked by a shell at the end of a sign-in, so it can say *this mailbox appears to be already
 * configured* and let the person keep both or remove the other. **A warning, never a
 * refusal**: the account has already been added, and an address match is corroboration
 * rather than proof (D-44). Where several match, the first by label is named — the warning
 * is that one exists, and removing it raises FR-4's own confirmation.
 *
 * The text lives in the layer until the next call replaces it.
 *
 * # Safety
 * `app` and `out` must be valid; `label` must point to `label_len` bytes of UTF-8.
 */
SiftStatus sift_same_mailbox(SiftApp *app, const uint8_t *label, size_t label_len, SiftStr *out);

/**
 * FR-19, FR-20 and FR-21 — search, with the interpretation the user is shown.
 *
 * `account` narrows it to one account, and zero is every account — the same anchor
 * [`sift_observe_messages`] takes, so a window that is looking at one mailbox can search the
 * one it is looking at. FR-20's *narrow to this account* is a scope rather than a query term:
 * spelling it as an operator would mean parsing, translating and explaining a word for
 * something the shell already knows.
 *
 * `folder` narrows it further, to one of that account's folders as [`sift_folders`] listed
 * it, and zero is all of them (#196). A folder with no account, or one the account does not
 * have, is an error rather than an empty result.
 *
 * **The interpretation crosses the boundary as a result, not as a debug aid.** A query that
 * found nothing and one that was misread look identical from the results alone, and
 * `form:alice` is a plausible typo for `from:alice`. So is the caveat list: empty results and
 * unsearched fields also look identical, and a person who searches `has:attachment`, gets
 * nothing, and concludes they have no attachments has been misled by a filter that was never
 * evaluated.
 *
 * **It returns at once, and reads no store to do it** (D-158, #464). The search is made off
 * the shell's loop, and the answer arrives through `callback` on it, by D-48's hop, with the
 * ticket written to `out_ticket` as its `generation`. Until then a shell says it is searching
 * — never that nothing matched.
 *
 * **The latest request wins.** The next call here, to [`sift_search_more`] or to
 * [`sift_select_every_hit`], and [`sift_cancel_search`], each take this one's place: it is
 * given up between two of its steps, and its callback is never called. A call here also makes
 * a server half still out stale ([`sift_search_server`]).
 *
 * The callback's status is [`SiftStatus::Ok`] with the result, or an error with an empty one
 * where a store refused or the folder is not one the account has. Everything it borrows is
 * valid for the callback only (D-66). An error from this call itself — a folder with no
 * account among them — asks for nothing and is followed by no callback.
 *
 * # Safety
 * `app` and `out_ticket` must be valid; the query must point to its length in UTF-8.
 * `context` must stay valid until the answer arrives, another request takes its place or
 * [`sift_cancel_search`] returns.
 */
SiftStatus sift_search(SiftApp *app,
                       const uint8_t *query,
                       size_t query_len,
                       SiftId account,
                       int64_t folder,
                       uint32_t limit,
                       SiftSearchCallback callback,
                       void *context,
                       uint64_t *out_ticket);

/**
 * The next page of a search — #293.
 *
 * Takes what [`sift_search`] took, and the `next` of the result whose page this follows,
 * whichever half answered it. Answers with the local results that come after it in the same
 * D-79 order, with their own `more` and `next`, so a shell that reaches the end of its list
 * asks for the next page with the cursor it was last handed — and stops where `more` is zero.
 * It is answered as [`sift_search`] is, and takes the place of a local search still being made.
 *
 * **A server half still out is not cancelled**, and its answer, when it arrives, is the first
 * page again: a shell asks for the next page once the server half has answered or was never
 * asked, and appends what this answers.
 *
 * # Safety
 * As [`sift_search`].
 */
SiftStatus sift_search_more(SiftApp *app,
                            const uint8_t *query,
                            size_t query_len,
                            SiftId account,
                            int64_t folder,
                            SiftSearchCursor after,
                            uint32_t limit,
                            SiftSearchCallback callback,
                            void *context,
                            uint64_t *out_ticket);

/**
 * FR-17 — select **every** hit of a search, not only the rows a shell has drawn (#294).
 *
 * Takes what [`sift_search`] took, and every row the shell's list holds for this query, in two
 * lists by what `sources` labelled it: `shown_local` ([`SIFT_SOURCE_LOCAL`]) and `shown_server`
 * ([`SIFT_SOURCE_SERVER`]). The selection becomes every local match of the query in D-79's
 * order, however many pages that is, then each shown row the walk did not reach that is still a
 * result — in scope, not hidden by a queued gesture, and answering the query's state terms now.
 * **A local row is asked the query's other operators again, and a server row is not** (#484):
 * one drawn under `in:inbox` and moved since is left out, and one only a server found may match
 * in ways this store does not know. It is marked as made over search results, as
 * [`sift_select_hits`] marks it, so permanent delete is absent over it. A gesture then acts on
 * all of it as one undo group, and the flush batches it to each account's declared size.
 *
 * **It returns at once, with nothing selected** (D-158, #464). The hits are gathered off the
 * shell's loop and selected on it, just before `callback` is told what now is: a gesture made
 * in between finds nothing selected and is refused, and one already being carried out keeps
 * the messages it began with. What is selected is every hit that had arrived when this was
 * called. Asked again for the same query while its answer is still the selection — as a shell
 * does when the servers have added to its list — it adds what `shown` gained and nothing that
 * arrived meanwhile. `shown` is the two lists together.
 *
 * It takes the place of a local search still being made, and is never answered once a newer
 * request, [`sift_select`], [`sift_select_hits`] or [`sift_cancel_search`] has taken its own.
 * It is answered with an error, and nothing is selected, where a store refused or an account
 * was removed meanwhile. An error from this call itself — an account the installation does not
 * hold among them — leaves the selection as it was, and is followed by no callback.
 *
 * # Safety
 * `app` and `out_ticket` must be valid; the query must point to its length in UTF-8, and
 * each of `shown_local` and `shown_server` to its count of identifiers. `context` as for
 * [`sift_search`].
 */
SiftStatus sift_select_every_hit(SiftApp *app,
                                 const uint8_t *query,
                                 size_t query_len,
                                 SiftId account,
                                 int64_t folder,
                                 const SiftId *shown_local,
                                 size_t shown_local_count,
                                 const SiftId *shown_server,
                                 size_t shown_server_count,
                                 SiftSelectionCallback callback,
                                 void *context,
                                 uint64_t *out_ticket);

/**
 * FR-21 — the server half of a search, run on the layer's worker (#49, D-19).
 *
 * Takes what [`sift_search`] took, the folder scope included, and **returns at once**: the
 * provider is asked on the worker, never on the shell's loop, so this call itself never waits
 * for a server. A shell calls this after drawing the local half, when that half's
 * `delegable_accounts` is non-zero. The answer — the local and server results merged under
 * D-79, each row labelled by `sources` — arrives through `callback` on the shell's main loop
 * by D-48's hop, with the `generation` written to `out_generation` here.
 *
 * **A newer search supersedes this one's delivery.** The next [`sift_search`], the next call
 * here, and [`sift_cancel_search`] each make this answer stale, and a stale answer is never
 * delivered — so a provider that answers an older query after a person typed another never
 * replaces the fresher local rows. The work itself is not interrupted once begun; a request
 * superseded before the worker reached it is never sent at all.
 *
 * **Nothing on the shell's loop waits for it** (#182, #262). The worker holds the session
 * only for the plan, the store reads, the ingest of what was found and the merge, and lets go
 * of it for the provider's search request and every envelope fetch (D-122), so a selection or
 * a gesture waits for a store step at most — never for a slow server — and the next
 * keystroke's [`sift_search`] waits for nothing. Each held step finds its account again by
 * identity, so an account removed while its request was out contributes nothing and its half
 * is reported skipped; and a query changed meanwhile makes this answer stale, which is never
 * delivered.
 *
 * The callback's status is [`SiftStatus::Ok`] with the merged result, or an error with an
 * empty one where the store refused — the local rows the shell already shows stand. A
 * provider that fails or is held back by the tier is not an error: the result says so in its
 * caveats. Everything it borrows is valid for the callback only (D-66).
 *
 * # Safety
 * `app` and `out_generation` must be valid; the query must point to its length in UTF-8.
 * `context` must stay valid until the delivery arrives or [`sift_cancel_search`] returns.
 */
SiftStatus sift_search_server(SiftApp *app,
                              const uint8_t *query,
                              size_t query_len,
                              SiftId account,
                              int64_t folder,
                              uint32_t limit,
                              SiftSearchCallback callback,
                              void *context,
                              uint64_t *out_generation);

/**
 * Stop waiting for either half of a search, and for a selection of every hit — FR-21, D-158.
 *
 * After this returns, no answer to any request made before it is delivered, so a shell may
 * free the context it handed [`sift_search`], [`sift_search_more`], [`sift_search_server`] or
 * [`sift_select_every_hit`]. Called when a search is cleared and when the view that asked goes
 * away. A selection that was still being gathered is left empty. Synchronous for the reason
 * [`sift_cancel_observation`] is: a delivery computed before the cancel finds nothing to call.
 *
 * # Safety
 * `app` must be valid.
 */
SiftStatus sift_cancel_search(SiftApp *app);

/**
 * FR-20's vocabulary — every operator name the search accepts, canonical names first.
 *
 * Does not take the session, so it never waits on a sync or a server search. The rows are
 * borrowed like every other row array here, and live in the layer until the next call.
 *
 * # Safety
 * `app` and `out` must be valid.
 */
SiftStatus sift_query_operators(SiftApp *app, SiftRows_SiftQueryOperator *out);

/**
 * FR-20 — how each token of a query will be read, before it is run.
 *
 * [`sift_search`] never rejects a query: a term it does not understand is searched as text,
 * which is right for the results and wrong for the person typing, because `form:alice` read
 * as a word looks exactly like a search that found nothing. This is the other half, cheap
 * enough for every keystroke — it parses and nothing else, and does not take the session, so
 * it never waits on a sync or a server search.
 *
 * The rows are borrowed like every other row array here and live in the layer until the next
 * call. The offsets are into the bytes passed.
 *
 * # Safety
 * `app` and `out` must be valid; the query must point to its length in UTF-8.
 */
SiftStatus sift_check_query(SiftApp *app,
                            const uint8_t *query,
                            size_t query_len,
                            SiftRows_SiftQueryToken *out);

/**
 * Record what the platform's path monitor observed — D-14, NFR-30.
 *
 * **The only way the network reaches the application.** Until a shell calls this the layer
 * plans against Conservative, NFR-30's rule for an unknown metered state; after it, against
 * the tier D-58's table resolves from the report — or, where the report carries a network
 * identity the user gave a tier, against that ([`sift_set_network_override`], FR-35). A shell
 * calls it once at launch with the
 * monitor's first answer and again on every change. Pause is not read from here: D-95 makes
 * it per account, and each account's own pause is consulted where it applies. Nor is FR-36's
 * cap: it is per account too (`PausedByDataCap` is an account condition), its default is no
 * cap, and nothing yet evaluates one, so the installation's tier is resolved as never over it.
 *
 * **It takes the session**, so a report made while the worker runs a server search
 * ([`sift_search_server`]) waits on the shell's loop until that round trip ends.
 *
 * What changes with it: FR-21's server half is skipped, with a caveat, wherever the tier
 * forbids it — with no path, behind a portal — instead of being attempted and failing; and
 * the resource broker follows the same tier.
 *
 * # Safety
 * `app` must be valid; the identity must point to its length in UTF-8.
 */
SiftStatus sift_set_network_conditions(SiftApp *app, SiftNetworkConditions conditions);

/**
 * FR-35 — give the network last reported a tier of the user's choosing, which wins over
 * detection there every time (NFR-35), or hand it back to detection.
 *
 * `tier` is [`SIFT_TIER_UNRESTRICTED`], [`SIFT_TIER_CONSERVATIVE`], [`SIFT_TIER_MINIMAL`] or
 * [`SIFT_OVERRIDE_NONE`]. The override corrects detection's guess about cost, never
 * reachability: with no path or behind a portal the tier stays offline, and pause is the
 * account's (D-95). **Persisted by network identity before it is applied**, so it is planned
 * against at once and again whenever that network returns, across restarts.
 *
 * Fails, and changes nothing, for any other ordinal, where the network has no identity, or
 * where the registry refused the answer.
 *
 * # Safety
 * `app` must be valid.
 */
SiftStatus sift_set_network_override(SiftApp *app, uint32_t tier);

/**
 * FR-35's override for the network last reported: one of the `SIFT_TIER_*` values it can
 * hold, [`SIFT_OVERRIDE_NONE`] where detection decides, or [`SIFT_OVERRIDE_UNAVAILABLE`]
 * where the network has no identity to key one on.
 *
 * # Safety
 * `app` and `out` must be valid.
 */
SiftStatus sift_network_override(SiftApp *app, uint32_t *out);

/**
 * The tier the application is planning against — one of the `SIFT_TIER_*` values.
 *
 * # Safety
 * `app` and `out` must be valid.
 */
SiftStatus sift_network_tier(SiftApp *app, uint32_t *out);

/**
 * D-101's settings: every one, with its scope, its default and what it currently holds.
 *
 * **Enumerated across the boundary rather than known by each shell.** The surface is written
 * twice, in Swift and in GTK, and a default chosen independently by two shells is two
 * products — the ones that matter most being the ones that look least like decisions: the
 * dark transform is off, the debug surfaces are off, and there is no data cap.
 *
 * # Safety
 * `app` and `out` must be valid.
 */
SiftStatus sift_settings(SiftApp *app, SiftRows_SiftSetting *out);

/**
 * Record a setting.
 *
 * # Safety
 * `app` must be valid; both strings must point to their lengths in UTF-8.
 */
SiftStatus sift_set_setting(SiftApp *app,
                            const uint8_t *key,
                            size_t key_len,
                            const uint8_t *value,
                            size_t value_len);

/**
 * Record an account setting — D-101's other table.
 *
 * **Separate from [`sift_set_setting`] because the scope split is the storage split.** An
 * account setting goes with the account when it is removed and an installation setting does
 * not, and a single entry point taking a key would have to guess which table a key belongs to
 * from the key itself — which is exactly the ambiguity the two tables exist to remove.
 *
 * The two security-state rows are refused here as they are there: the per-sender lists are
 * records of decisions the user made in context, shown and revoked where the decision was
 * made rather than bulk-edited in a screen away from any message.
 *
 * # Safety
 * `app` must be valid; every string must point to its length in UTF-8.
 */
SiftStatus sift_set_account_setting(SiftApp *app,
                                    const uint8_t *label,
                                    size_t label_len,
                                    const uint8_t *key,
                                    size_t key_len,
                                    const uint8_t *value,
                                    size_t value_len);

/**
 * What an account setting currently holds.
 *
 * The text lives in the layer until the next call replaces it, like every other borrowed
 * string here.
 *
 * # Safety
 * `app` and `out` must be valid; both strings must point to their lengths in UTF-8.
 */
SiftStatus sift_account_setting(SiftApp *app,
                                const uint8_t *label,
                                size_t label_len,
                                const uint8_t *key,
                                size_t key_len,
                                SiftStr *out);

/**
 * FR-34's queue: what is durably enqueued, per account, by state.
 *
 * **This is the surface a person uses to check that nothing was sent.** An account that is
 * watched but not written to accumulates intents here, and being able to look at them — and
 * see that every one is `Pending` — is what makes the read-only posture something a user can
 * verify rather than something they are told.
 *
 * The rows borrow from the layer and are replaced by the next call.
 *
 * # Safety
 * `app` and `out` must be valid; `account` must point to `account_len` bytes of UTF-8.
 */
SiftStatus sift_queue(SiftApp *app,
                      const uint8_t *account,
                      size_t account_len,
                      SiftRows_SiftQueued *out);

/**
 * FR-34's per-subsystem live bytes, and the residual nothing claimed.
 *
 * The residual is reported rather than distributed. D-24's attribution is a tagging
 * allocator, and a number that added up perfectly would mean the tagging was being papered
 * over — an unattributed remainder is what an honest measurement of it looks like.
 *
 * # Safety
 * `app` and `out` must be valid.
 */
SiftStatus sift_memory(SiftApp *app, SiftRows_SiftSubsystemBytes *out);

/**
 * D-35's per-subsystem counters, as text, for a fatal-signal handler to copy into its report.
 *
 * Writes `name live_bytes` lines into `out` — every subsystem in FR-34's order, then the
 * attributed total — and returns how many bytes it wrote. A line that does not fit whole is
 * left out with everything after it. A null `out` writes nothing and returns zero.
 *
 * **The one entry point a signal handler may call.** It takes no `SiftApp`, because the
 * counters are the allocator's and outlive the layer, and a handler cannot know whether the
 * layer it would name is mid-teardown. It allocates nothing, takes no lock, touches no
 * thread-local and has no reachable panic, so it is safe to call from a handler on any thread
 * at any moment — including one that interrupted the allocator itself, where a torn reading
 * is the worst it can return.
 *
 * # Safety
 * `out` must be null or valid for `capacity` bytes of writes.
 */
size_t sift_crash_counters(uint8_t *out, size_t capacity);

/**
 * FR-33's debug view: which stages ran, over a document already open.
 *
 * Available in release builds behind a preference, per FR-33 — the gating is the shell's,
 * because the preference is the shell's.
 *
 * # Safety
 * `app` and `out` must be valid; `token` must point to `token_len` bytes of UTF-8.
 */
SiftStatus sift_document_stages(SiftApp *app,
                                const uint8_t *token,
                                size_t token_len,
                                SiftRows_SiftStr *out);

/**
 * D-49's annunciator: the one condition worth drawing, across every account.
 *
 * **One badge, not a list.** `AccountCondition`'s ordering is the precedence, so this is a
 * `min` over what applies — and `Healthy` renders nothing at all, because a badge that is
 * always present is a badge nobody reads.
 *
 * This is a poll rather than a push on purpose. The push exists too: D-67's
 * `account_condition_changed` host callback is what wakes a shell with no window, because
 * `NeedsAuthentication` is the one condition that MUST reach the user with nothing on screen.
 * A shell that had only the callback could not draw the badge when a window opens.
 *
 * # Safety
 * `app` and `out` must be valid.
 */
SiftStatus sift_annunciator(SiftApp *app, SiftAnnunciator *out);

/**
 * Whether an action is available right now.
 *
 * D-98 makes an unavailable action **absent rather than disabled**, so this is what decides
 * whether a shell draws the menu item at all. A greyed item tells a user the action exists
 * and they cannot have it; an absent one tells them nothing, which is the trade D-98 takes
 * deliberately and records the cost of.
 *
 * # Safety
 * `app` and `out` must be valid; `id` must point to `id_len` bytes of UTF-8.
 */
SiftStatus sift_action_available(SiftApp *app, const uint8_t *id, size_t id_len, uint8_t *out);

/**
 * D-99's selection, set from the shell, in a folder's list rather than a search's.
 *
 * Keyed on **identity**, never on index: a row that moves under a selection is the same
 * message, and a selection that followed the index would silently retarget the gesture.
 *
 * **A shell calls this whenever what it draws as selected changes, a redraw included.** A
 * toolkit's own reload may drop the selection without saying so, and a gesture would then act on
 * messages nobody can see are selected (#486).
 *
 * # Safety
 * `app` must be valid; `ids` must point to `count` identifiers.
 */
SiftStatus sift_select(SiftApp *app, const SiftId *ids, size_t count);

/**
 * [`sift_select`] for rows picked in a list of **search results** — FR-17 (#294).
 *
 * Whether a selection was made over search results is the shell's fact, since only the shell
 * knows what its list is showing; it travels with the selection so permanent delete is
 * absent over several hits, whatever the accounts declare. [`sift_select_every_hit`] selects
 * all of a query's hits rather than the rows picked.
 *
 * # Safety
 * As [`sift_select`].
 */
SiftStatus sift_select_hits(SiftApp *app, const SiftId *ids, size_t count);

/**
 * Fetch the bodies of the messages either side of the one being read, before anybody opens one
 * — D-73 (#492).
 *
 * Given in the order a person is likeliest to move to them, the row below first; no more than
 * L-62 are taken. **Each call replaces the last**, and a count of zero empties the set: a shell
 * calls this whenever the message it is showing, or the row beside it, changes.
 *
 * It returns at once and nothing is answered. A reader's request comes first, the rules of
 * D-73's other prefetch hold, and no message is opened or marked read by it.
 *
 * # Safety
 * As [`sift_select`].
 */
SiftStatus sift_fetch_ahead(SiftApp *app, const SiftId *ids, size_t count);

/**
 * What a reader reports about the message in front of it — D-52's mark-read dwell (#261).
 *
 * `state` is one of the `SIFT_ATTENTION_` constants. The dwell starts only once the body view
 * has reported the **whole** document loaded (`RENDERED`) in a focused window; `UNFOCUSED`
 * pauses it, `FOCUSED` resumes the remainder, and `LEFT` cancels it. When it runs out the
 * message gets FR-13's mark-read intent. **The shell owns no timer for this**: the layer arms
 * a one-shot on its own wheel and brings the platform timer forward to meet it.
 *
 * A reader that never reports `RENDERED` — a failed or a superseded load — never marks
 * anything read, and that is the point.
 *
 * # Safety
 * `app` must be valid.
 */
SiftStatus sift_reader_attention(SiftApp *app, SiftId message, uint32_t state);

/**
 * Tell the layer whether a window exists.
 *
 * FR-25 makes closing a window and quitting different acts, so "a window exists" is a fact
 * the shell owns and the layer is told — every `Window`-scoped action in the register turns
 * on it, and a layer that assumed one would offer a menu to nobody. Told there is none, the
 * layer has nothing selected, because the list that drew the selection is gone (D-99).
 *
 * **It returns at once.** The filter engine a window needs is built on the layer's worker, and
 * until it is ready every remote fetch is refused; a document drawn meanwhile that was refused
 * something for that alone arrives with `verifying` set.
 *
 * # Safety
 * `app` must be valid.
 */
SiftStatus sift_set_window_present(SiftApp *app, uint8_t present);

/**
 * Observe a window of the message list — D-18.
 *
 * The shell declares the window it is looking at and the layer maintains it across change.
 * Every outstanding request carries a cancellation handle, and **cancellation is
 * synchronous**: when [`sift_cancel_observation`] returns, no further callback for that
 * observation will arrive, on any thread, ever.
 *
 * The handle written to `out` is the observation's **identity**, which is what
 * [`sift_cancel_observation`] takes. It is not a generation and the two are not
 * interchangeable.
 *
 * `folder` narrows an account's list to one of its folders, as [`sift_folders`] listed it,
 * and zero is the whole account (#196). A folder under the unified anchor is an error: its
 * identity means something only within one account.
 *
 * **The rows are read off the shell's loop, and arrive some turns after this returns**
 * (D-152). The first delivery is the whole window, and is made even where the scope holds
 * nothing, so a shell that re-observes to show another account or folder knows when to stop
 * drawing the rows of the observation it cancelled (#249). Every one after it is made only
 * where something changed.
 *
 * # Safety
 * `app` and `out` must be valid.
 */
SiftStatus sift_observe_messages(SiftApp *app,
                                 SiftId anchor,
                                 int64_t folder,
                                 uint32_t count,
                                 SiftRowsCallback callback,
                                 void *context,
                                 SiftObservation *out);

/**
 * Cancel an observation, by its identity.
 *
 * Advances that observation's generation, which is what makes a delivery already posted to
 * the main loop discardable on arrival. Cancellation rendezvous with **worker-side work only** — waiting
 * for posted deliveries would be waiting on the caller's own loop, and that deadlocks
 * deterministically rather than occasionally.
 *
 * A shell must not call this from a place that cannot afford to wait briefly.
 *
 * # Safety
 * `app` must be valid.
 */
SiftStatus sift_cancel_observation(SiftApp *app,
                                   SiftObservation observation);

/**
 * Run a scheduled delivery. **The shell calls this, on its main loop, and nowhere else.**
 *
 * This is the far side of D-48's hop: the layer asked the shell to arrange for a ticket to
 * be run on its loop, and this is what running it means. Every observer callback the shell
 * receives is invoked from inside this call, which is what makes "delivered on the shell's
 * own main loop" true rather than hoped for.
 *
 * A ticket that was already run, or that belonged to a layer since torn down, resolves to
 * nothing. That is not a defect to report: a window closing between the post and the turn
 * of the loop is ordinary, and the guarantee cancellation makes is precisely that the
 * delivery finds nothing to call.
 *
 * # Safety
 * Called from the shell's main loop, with a ticket the layer issued.
 */
void sift_run_scheduled(uint64_t ticket);

/**
 * Add an account backed by D-65's recorded corpus rather than by a socket.
 *
 * **This is the fixture path, and it is deliberately part of the boundary rather than a
 * test-only door.** D-98 says the shell test harness invokes through the same entry points a
 * shell does; a second door would mean the thing under test is not the thing that ships.
 * What it adds is a real adapter over recorded exchanges — no network, no credential, no
 * account belonging to anybody — which is what lets a shell be driven, and looked at, before
 * a real mailbox is ever connected.
 *
 * # Safety
 * `app` must be valid; `label` must point to `label_len` bytes of UTF-8.
 */
SiftStatus sift_add_replayed_account(SiftApp *app,
                                     const uint8_t *label,
                                     size_t label_len,
                                     SiftId *out);

/**
 * Discover an account's folders and walk its delta.
 *
 * Folders first, because a delta needs somewhere to put what it finds and D-83 assigns local
 * identity on discovery rather than on first use.
 *
 * **It returns at once; the walk runs on the layer's worker** — D-19, #49. What it found
 * arrives the way every delivery does, through D-48's hop, so a shell sees the same thing it
 * saw when this blocked, without its loop stopping for a provider in the meantime.
 *
 * `Ok` means the sync is queued, not that it succeeded — and not that the label names an
 * account, which is only known where the sync runs. A failure is not returned from here.
 * What it changed about the account — that it needs authentication, say — reaches the shell
 * as a D-49 condition on the delivery that follows, the way the wheel's own failures do; a
 * transient one is tried again by the next fire. Asking again while a sync for the same
 * account is still queued asks once.
 *
 * It does not take the session lock, so it does not wait on a sync already running.
 *
 * # Safety
 * `app` must be valid; `label` must point to `label_len` bytes of UTF-8.
 */
SiftStatus sift_sync_account(SiftApp *app, const uint8_t *label, size_t label_len);

/**
 * One message's list row, by identity alone — FR-23's activation.
 *
 * **What makes a message addressable from a cold start.** A notification carries identifiers
 * and nothing else across a relaunch, and a reader needs the row a list would have handed it:
 * subject and sender to title the window, attachments to show. With no window there is no
 * list to find it in, so the shell asks here.
 *
 * The row is read through D-51's overlay like the list's, so a message put away since the
 * notification was posted — or removed by the server — is `Failed`, and the shell opens
 * Sift rather than a reader over something the list no longer shows. The strings are held by
 * the layer until the next call.
 *
 * # Safety
 * `app` and `out` must be valid.
 */
SiftStatus sift_message_row(SiftApp *app, SiftId message, SiftMessageRow *out);

/**
 * The thread a message belongs to, oldest first — D-54's native rows (#199).
 *
 * What a shell draws beneath a row it expands: every message of that row's thread, the row
 * itself among them, read through D-51's overlay like the list. Each record is a list row,
 * so a shell draws a member with the code that draws the list. A message that is its own
 * thread lists itself; one no account holds lists nothing. At most `limit` rows are read.
 *
 * The rows and their text are held by the layer until the next call replaces them. Whether a
 * thread is shown open is the shell's own state: nothing here records it.
 *
 * # Safety
 * `app` and `out` must be valid.
 */
SiftStatus sift_thread_rows(SiftApp *app,
                            SiftId message,
                            uint32_t limit,
                            SiftRows_SiftMessageRow *out);

/**
 * Ask for a message's body: its chosen part, run through the seven stages (#258).
 *
 * **Returns at once, and never waits on a provider or on a render.** A body the cache holds is
 * rendered on a lane of its own, with the session let go of, no provider asked and no adapter
 * lent (#492). Otherwise the request is queued for whoever has the account: a job that has it
 * lent — a sync between its pages, a flush or a server search between its round trips — serves
 * it through the conversation it already has open, and otherwise the worker borrows the
 * account for it alone; what it fetched is then rendered in the same way. It is never refused
 * as busy (D-122 as amended).
 *
 * The answer arrives through `callback`, on the shell's main loop, exactly once for the
 * ticket written to `ticket`. A newer request with the same `context` supersedes this one,
 * which is then answered as failed without waiting for its fetch or its render, and registers
 * no document; one rendered and not yet handed over is revoked. A shell may therefore retain
 * `context` for the request and release it in the callback.
 *
 * `dark` asks for the dark transform. `increased_contrast` is the system's increased-contrast
 * preference, which raises the threshold the transform's contrast repair targets. Each is
 * nonzero for true.
 *
 * # Safety
 * `app` and `ticket` must be valid; `context` must stay valid until the callback for this
 * ticket has returned.
 */
SiftStatus sift_request_document(SiftApp *app,
                                 SiftId message,
                                 uint8_t dark,
                                 uint8_t increased_contrast,
                                 SiftDocumentCallback callback,
                                 void *context,
                                 uint64_t *ticket);

/**
 * Ask what a message's FR-28 verdict changes, for a document that arrived with `verifying`
 * set (#269).
 *
 * The read itself is already queued — the cached open queued it — and this takes it over
 * rather than adding a second, so a shell may ask for every such document. As
 * [`sift_request_document`] otherwise: it returns at once, is answered exactly once through
 * `callback` on the main loop, and a newer request with the same `context` supersedes it.
 * Answered at once where the verdict is stored already — unless the document was refused
 * something only because the filter engine is still being built, and then when the build comes
 * back, whatever it came to (#120).
 *
 * # Safety
 * As [`sift_request_document`].
 */
SiftStatus sift_request_verdict(SiftApp *app,
                                SiftId message,
                                SiftVerdictCallback callback,
                                void *context,
                                uint64_t *ticket);

/**
 * FR-9's raw view: ask for a message's whole RFC 5322 source — D-126's one whole-message
 * fetch, made now because the person asked to see it (#258).
 *
 * As [`sift_request_document`]: it returns at once, is queued for whoever has the account,
 * and is answered once through `callback` on the main loop. **Inert text, never markup** — a
 * shell draws it as text in a native view and never hands it to the body view, so N-1 and the
 * no-script rule hold by construction. Bytes that are not UTF-8 arrive replaced.
 *
 * Refused past L-36 rather than truncated, and where the provider has no whole-message form.
 * Read by message rather than through a document, so a sealed message has a source like any
 * other. Nothing is kept: the text is the callback's, and asking again fetches again.
 *
 * # Safety
 * As [`sift_request_document`].
 */
SiftStatus sift_request_source(SiftApp *app,
                               SiftId message,
                               SiftSourceCallback callback,
                               void *context,
                               uint64_t *ticket);

/**
 * FR-10's list: ask for a message's attachments (#258).
 *
 * **Read from the structure its open already fetched** where a document of the message is
 * open, and answered on the next hop with nothing asked of anyone — which is the case a reader
 * asks in, under the body it just drew. Otherwise queued, as [`sift_request_document`] is,
 * for the structure alone: nothing is downloaded.
 *
 * # Safety
 * As [`sift_request_document`].
 */
SiftStatus sift_request_attachments(SiftApp *app,
                                    SiftId message,
                                    SiftAttachmentsCallback callback,
                                    void *context,
                                    uint64_t *ticket);

/**
 * FR-29's disclosure: every refused position in an open document, and the rule behind it.
 *
 * The rows borrow from the document and are valid until [`sift_close_document`]. That is one
 * lifetime rather than two that can disagree — the revocation that kills the addresses is the
 * same call that frees the rows describing them.
 *
 * # Safety
 * `app` and `out` must be valid; `token` must point to `token_len` bytes of UTF-8.
 */
SiftStatus sift_document_withheld(SiftApp *app,
                                  const uint8_t *token,
                                  size_t token_len,
                                  SiftRows_SiftWithheld *out);

/**
 * FR-8 — the user allows this message's remote content, once or for this sender.
 *
 * **The two controls are different things and this is where the difference lives.**
 * `durable` zero lets the document that is open fetch, and dies with its token, so
 * re-opening the same message asks again. `durable` non-zero writes the sender into the
 * allowance list and survives. A single flag serving both would silently make a transient
 * choice permanent, which is the failure a user can neither see nor undo.
 *
 * The shell holds a token, never an origin. Which sender a durable allowance keys on is the
 * layer's to resolve, from what authenticated the message — so a shell cannot name a sender
 * it was not given, and cannot key an allowance on one that authenticated nothing. Where
 * there is nothing to key on this **fails**, and the interface must not have offered the
 * control: `SiftDocument::may_always_allow` is what says so before it is pressed.
 *
 * **Answered in the call, because it is bounded** (#262). `durable` zero touches memory
 * only. `durable` non-zero writes one row to the account's own store — a single statement,
 * keyed on the origin so that a repeat writes nothing — which is the same size of store write
 * a triage gesture makes to journal its intent before it returns (D-51). Neither reaches a
 * provider, and the session it takes is held by no job across a round trip (D-122).
 *
 * # Safety
 * `app` must be valid; `token` must point to `token_len` bytes of UTF-8.
 */
SiftStatus sift_allow_remote_content(SiftApp *app,
                                     const uint8_t *token,
                                     size_t token_len,
                                     uint8_t durable);

/**
 * D-93 — the operating system says memory is under pressure.
 *
 * `pressure` is 0 normal, 1 warning, 2 critical, and anything else is treated as critical:
 * an unrecognised level from a platform source is not an argument for doing less.
 *
 * **Subscribed to, never polled.** Polling free memory is both a wakeup counted against
 * NFR-11 and a worse signal than the one the system already computes, so a shell arms a
 * platform pressure source and calls this from it.
 *
 * Returns the tier the governor now holds, so a shell can show it. The sheds are *issued*
 * here and never awaited — NFR-13's deadline is an issue deadline, and at L3 window
 * destruction is a host callback on the shell's own loop, so waiting on it from inside this
 * call would be a deadlock rather than a delay.
 *
 * # Safety
 * `app` and `out` must be valid.
 */
SiftStatus sift_memory_pressure(SiftApp *app, uint32_t pressure, uint32_t *out);

/**
 * FR-30: every navigation target, with the destination the confirmation sheet must show.
 *
 * # Safety
 * `app` and `out` must be valid; `token` must point to `token_len` bytes of UTF-8.
 */
SiftStatus sift_document_links(SiftApp *app,
                               const uint8_t *token,
                               size_t token_len,
                               SiftRows_SiftLink *out);

/**
 * FR-42: the unsubscribe destination, where the message declares one.
 *
 * Fails where there is none, which the shell already knows from `has_unsubscribe`, or from
 * `declares_unsubscribe` where a read behind an open document found one: ask again on that
 * answer, because the destination and its warnings may both have changed. The strings borrow
 * from the document and are valid until [`sift_close_document`].
 *
 * **Sift never issues the request.** The historical form is a message, which the no-send
 * constraint forbids outright; the modern form is an HTTP request to an address carrying a
 * per-recipient token, which is precisely what FR-29 treats as evidence that a resource is
 * tracking the reader. This hands the shell a destination to open in a browser, and nothing
 * on this boundary can be made to fetch it.
 *
 * # Safety
 * `app` and `out` must be valid; `token` must point to `token_len` bytes of UTF-8.
 */
SiftStatus sift_document_unsubscribe(SiftApp *app,
                                     const uint8_t *token,
                                     size_t token_len,
                                     SiftUnsubscribe *out);

/**
 * FR-45: the event an open document's message is an invitation to.
 *
 * Fails where it is not one, which the shell already knows from `has_invitation`. Nothing is
 * asked of a provider: the event was read with the body. The strings borrow from the document
 * and are valid until [`sift_close_document`].
 *
 * # Safety
 * `app` and `out` must be valid; `token` must point to `token_len` bytes of UTF-8.
 */
SiftStatus sift_document_invitation(SiftApp *app,
                                    const uint8_t *token,
                                    size_t token_len,
                                    SiftInvitation *out);

/**
 * FR-9's plain-text view of an open document: the text a reader sees, read back from the
 * sanitized tree with a line break wherever a block begins or ends.
 *
 * **Inert text, never markup.** A shell draws it as text in a native view and never hands it
 * to the body view, so N-1 and the no-script rule hold by construction rather than by
 * escaping. It is the same text D-81 indexes, so the view and the search agree on what the
 * message says. Empty where the message is sealed (D-39), which the shell already knows from
 * `SiftDocument::sealed`.
 *
 * The string borrows from the document and is valid until [`sift_close_document`], the
 * same lifetime as the HTML it was read from.
 *
 * # Safety
 * `app` and `out` must be valid; `token` must point to `token_len` bytes of UTF-8.
 */
SiftStatus sift_document_text(SiftApp *app, const uint8_t *token, size_t token_len, SiftStr *out);

/**
 * Resolve where an attachment would be written. **Writes nothing, and asks no provider.**
 *
 * Two calls rather than one, because the requirement is that the exact path be shown
 * *before* the write. One call that saved and then reported would satisfy every test and
 * none of the requirement.
 *
 * The directory is the user's and comes from the platform's own chooser; Sift decides only
 * the name, and decides it under NFR-53.
 *
 * **Read from the structure the message's open document holds** (#262): a shell lists
 * attachments under the body it drew, so that structure is in hand whenever Save can be
 * pressed, and nothing here reaches a provider. A message with no open document fails. What
 * is left is bounded and local — the directory checked, and at most the disambiguation
 * bound's name probes inside it — which is why this one is answered in the call rather than
 * through a request.
 *
 * # Safety
 * `app` and `out` must be valid; `part` and `directory` must point to their lengths in UTF-8.
 */
SiftStatus sift_plan_attachment_save(SiftApp *app,
                                     SiftId message,
                                     const uint8_t *part,
                                     size_t part_len,
                                     const uint8_t *directory,
                                     size_t directory_len,
                                     SiftSavePlan *out);

/**
 * Fetch the planned part and write it to the planned path (#262).
 *
 * **Returns at once, and never waits on a provider or a disk.** The save is queued like a
 * body ([`sift_request_document`]): whoever has the account serves it — a sync between its
 * pages, through the conversation it has open, or the worker borrowing the account for it
 * alone — and both the fetch and the write are made with the session let go of. It is never
 * refused as busy. The answer arrives through `callback`, on the shell's main loop, exactly
 * once for the ticket written to `ticket`: `Ok` with what was written, `Throttled` with the
 * provider's delay, or `Failed`.
 *
 * **Nothing is overwritten**, and that is held at the syscall rather than by a check — a
 * check before a write is a race, and the file that appears between the two is the one
 * somebody cared about.
 *
 * The plan is consumed by this call, so one plan writes at most one file. A shell that wants
 * a second copy, or to try again after a failure, asks for a second plan, which resolves — and
 * shows — a second path.
 *
 * # Safety
 * `app` and `ticket` must be valid; `context` must stay valid until the callback for this
 * ticket has returned.
 */
SiftStatus sift_request_attachment_save(SiftApp *app,
                                        uint64_t plan,
                                        SiftSaveCallback callback,
                                        void *context,
                                        uint64_t *ticket);

/**
 * Close a document: revoke its token and release what was held for it.
 *
 * D-90 revokes at **navigation**, which is earlier and more often than teardown. Message A's
 * addresses are dead before message B's document exists, whether or not the view survives —
 * which is what keeps "two messages share no address space" true across a reused view.
 *
 * # Safety
 * `app` must be valid; `token` must point to `token_len` bytes of UTF-8.
 */
SiftStatus sift_close_document(SiftApp *app, const uint8_t *token, size_t token_len);

/**
 * Resolve one address under the internal scheme.
 *
 * **This is the body view's only channel out**, and it is a decision function rather than an
 * interception: N-1 leaves the view no network capability at all, so there is nothing to
 * intercept. A fabricated or stale address resolves to `Unavailable` rather than to nothing,
 * because a defect being caught and a resource being refused are different facts.
 *
 * # Safety
 * `app` and `out` must be valid; `url` must point to `url_len` bytes of UTF-8.
 */
SiftStatus sift_resolve_resource(SiftApp *app,
                                 const uint8_t *url,
                                 size_t url_len,
                                 SiftResourceAnswer *out);

/**
 * Answer one address under the internal scheme and, where the answer is the bytes, hand back
 * a stream to read them from.
 *
 * **Fast, and safe on the engine's own thread**: this is the decision and the grant, taken
 * under the session and nothing more. The fetch is [`sift_resource_begin`]'s, which the shell
 * calls off that thread — D-91's rule that the engine's delivery thread never waits on the
 * network.
 *
 * `*out_stream` is set for `BYTES` and only then, and the shell owns it until it passes it to
 * [`sift_resource_close`]. For `BLOCKED` and `UNAVAILABLE` it is null.
 *
 * # Safety
 * `app`, `out_answer` and `out_stream` must be valid; `url` must point to `url_len` bytes of
 * UTF-8.
 */
SiftStatus sift_resource_open(SiftApp *app,
                              const uint8_t *url,
                              size_t url_len,
                              SiftResourceAnswer *out_answer,
                              SiftResourceStream **out_stream);

/**
 * Fetch and validate a granted resource, and say what it is.
 *
 * **Blocking** — D-134's delay, the slot wait, the connection, and D-29's header validation
 * all happen here, bounded by the delay's own longest and then the load's deadline — so a
 * shell calls it off the engine's thread. On success `*out_mime` is the media type **the
 * bytes** establish, never the one the server claimed, and is static. On failure the resource
 * was blocked or did not arrive, and the stream is finished: a shell answers the engine with a
 * failure, and closes it.
 *
 * # Safety
 * `stream` must have come from [`sift_resource_open`] and not been closed, and no other call
 * may be using it; `out_mime` must be valid.
 */
SiftStatus sift_resource_begin(SiftResourceStream *stream, SiftStr *out_mime);

/**
 * Read the next bytes of a begun stream into `buf`. `*out_len` is zero at the end.
 *
 * **Blocking**, like [`sift_resource_begin`]. A failure means the load ended without its
 * bytes — the document was revoked, the deadline passed, a bound was crossed by what arrived,
 * or the body ended early — and the bytes already handed over are to be discarded rather
 * than drawn: a truncated image shown as though it were whole is a lie told to the reader.
 *
 * # Safety
 * As [`sift_resource_begin`]; `buf` must point to `buf_len` writable bytes and `out_len` must
 * be valid.
 */
SiftStatus sift_resource_read(SiftResourceStream *stream,
                              uint8_t *buf,
                              size_t buf_len,
                              size_t *out_len);

/**
 * Release a stream, whatever state it is in. Closing null is not a failure.
 *
 * This is what gives back the document's slot and drops the connection, so a shell closes
 * every stream it was handed — including one whose load it abandoned because the engine
 * stopped asking for it.
 *
 * # Safety
 * `stream` must be null or have come from [`sift_resource_open`] and not been closed, and no
 * other call may be using it. It must not be used afterwards.
 */
SiftStatus sift_resource_close(SiftResourceStream *stream);

/**
 * How many resource loads per document the broker lets run at once — L-29.
 *
 * A shell that dispatches more than this onto its own threads has them wait inside
 * [`sift_resource_begin`] for a slot. That is correct and bounded, but a thread parked there
 * is a thread; a shell that queues its own work to this width parks none.
 */
uint32_t sift_resource_concurrency(void);

/**
 * The one scheme a body view registers a handler for — N-1 and D-28.
 *
 * A shell registers it with its web engine and **never with the operating system**, and MUST
 * NOT restate it: the addresses in a rendered document are written with this word, and a
 * handler registered under another serves none of them. `out` is static.
 *
 * # Safety
 * `out` must be a valid writable pointer.
 */
SiftStatus sift_internal_scheme(SiftStr *out);

/**
 * N-1's per-load policy, in the content-blocker format both ports of the engine compile: every
 * scheme refused, and the internal one excepted.
 *
 * A shell compiles it and installs it before a body view shows its first document. **One that
 * cannot compile it renders nothing**, and MUST NOT render without it. `out` is static.
 *
 * # Safety
 * `out` must be a valid writable pointer.
 */
SiftStatus sift_body_view_rules(SiftStr *out);

/**
 * Save the login for the image proxy now set, or — with both strings empty — remove it.
 *
 * **One way.** The layer keeps it in the credential store and nowhere else (NFR-23), for the
 * address the setting holds now and no other, and no call hands it back.
 *
 * **Returns at once**, and the answer arrives through `callback` on the shell's main loop, its
 * account always zero. `Failed` means no proxy is set, the login is one no proxy can be sent
 * — each part is 1 to 255 bytes with no control character, and a user name has no colon — or
 * the credential store refused.
 *
 * # Safety
 * `app` and `ticket` must be valid; `user` and `password` must point to their lengths in UTF-8;
 * `context` must stay valid until the callback for this ticket has returned.
 */
SiftStatus sift_request_image_proxy_login(SiftApp *app,
                                          const uint8_t *user,
                                          size_t user_len,
                                          const uint8_t *password,
                                          size_t password_len,
                                          SiftAnswerCallback callback,
                                          void *context,
                                          uint64_t *ticket);

/**
 * D-135's disclosure: the images an open document was allowed and its proxy did not deliver.
 *
 * Beside [`sift_document_withheld`], which is decided when the document opens; these are known
 * only once the fetches have been answered, so a shell asks when the body view has loaded the
 * document and adds them to the count it shows. Empty where no proxy is set or it delivered.
 * An image whose own host failed is not here: that is not Sift's to explain.
 *
 * The rows are valid until [`sift_close_document`], a later call's included.
 *
 * # Safety
 * `app` and `out` must be valid; `token` must point to `token_len` bytes of UTF-8.
 */
SiftStatus sift_document_undelivered(SiftApp *app,
                                     const uint8_t *token,
                                     size_t token_len,
                                     SiftRows_SiftWithheld *out);

/**
 * How many actions the register holds.
 *
 * Exposed so a shell can assert at build time that it handles every one — D-66 makes an
 * unknown discriminant a **build failure, not a runtime case**, and there is deliberately
 * no runtime fallback for one.
 */
uint32_t sift_action_count(void);

/**
 * The identifier of the *n*th action.
 *
 * # Safety
 * `out` must be a valid writable pointer.
 */
SiftStatus sift_action_id(uint32_t index, SiftStr *out);

/**
 * FR-37 — every tag a message in the selection carries, once each (#312).
 *
 * What *Remove Tag…* offers, so a person chooses a tag the selection has rather than typing
 * one: a typed name nothing carries is a removal that settles as success and changes
 * nothing. Read through the overlay (D-51), so a removal still on its way is not offered
 * again and a pending addition is. Ordered by value without regard to case.
 *
 * The rows are borrowed like every other row array here. Their text lives in the layer until
 * the next call to this or to [`sift_account_tags`] replaces it.
 *
 * # Safety
 * `app` and `out` must be valid.
 */
SiftStatus sift_selection_tags(SiftApp *app, SiftRows_SiftTag *out);

/**
 * FR-37 — every tag one account's messages carry, once each (#312).
 *
 * What *Add Tag…* offers before a person types a new name. A tag a pending addition is
 * applying is included; one no stored message carries is not. Ordered and borrowed as
 * [`sift_selection_tags`]'s rows are.
 *
 * **As last read, by the refresh [`sift_request_counts`] asks for** (D-152): this reads no
 * store and waits for nothing. [`SiftStatus::Failed`] is an account whose tags have not been
 * read yet, or one this installation does not hold. **It is not an account with no tags**,
 * which is `Ok` and no rows: a shell that offers what this lists asks for a refresh first, and
 * says so where there is still nothing to list.
 *
 * # Safety
 * `app` and `out` must be valid.
 */
SiftStatus sift_account_tags(SiftApp *app, SiftId account, SiftRows_SiftTag *out);

/**
 * FR-37's tags of one account, as a tree — #341.
 *
 * [`sift_account_tags`]'s tags, walked depth first: each followed by the tags nested beneath
 * it, siblings ordered by name without regard to case. **Nested by the separator the
 * account's adapter declares**, and listed flat where it declares none, so a shell assumes
 * no separator of its own. A tag nested beneath a name no message carries brings a row for
 * that name, with `carried` zero.
 *
 * The rows are borrowed like every other row array here. Their text lives in the layer until
 * the next call to this replaces it.
 *
 * **As last read, by the refresh [`sift_request_counts`] asks for** (D-152), and
 * [`SiftStatus::Failed`] where that has not read this account yet or no such account is held,
 * exactly as [`sift_folders`] says it.
 *
 * # Safety
 * `app` and `out` must be valid.
 */
SiftStatus sift_account_tag_tree(SiftApp *app, SiftId account, SiftRows_SiftTagNode *out);

/**
 * Observe the messages of one account carrying one tag — D-18, scoped as #341 asks.
 *
 * [`sift_observe_messages`] in every respect but the scope: the same callback, the same
 * windowed deliveries, the same synchronous [`sift_cancel_observation`], and the same rule
 * that a new observation starts empty. `tag` is a row's `value` from
 * [`sift_account_tag_tree`], as UTF-8. The list is the account's messages carrying exactly
 * that tag, newest first, leaving out those in Trash or Spam, read through the pending
 * overlay. A tag nested beneath it is a tag of its own and is not included.
 *
 * The zero anchor is an error: a tag means something only within one account. Removing the
 * account cancels the observation, as it cancels every one anchored on it.
 *
 * # Safety
 * `app` and `out` must be valid; `tag` must point to `tag_len` bytes.
 */
SiftStatus sift_observe_tag(SiftApp *app,
                            SiftId account,
                            const uint8_t *tag,
                            size_t tag_len,
                            uint32_t count,
                            SiftRowsCallback callback,
                            void *context,
                            SiftObservation *out);

/**
 * D-40 — the junk-reporting capability over the current selection (#313).
 *
 * The intersection of the selected messages' accounts' values (D-99), so a selection that
 * spans an account that reports and one that only moves is worded as a move. With nothing
 * selected, or no account holding the selection, it is [`SiftJunkReporting::NONE`], which
 * is also when [`sift_action_available`] reports both junk actions absent.
 *
 * # Safety
 * `app` and `out` must be valid.
 */
SiftStatus sift_selection_junk_reporting(SiftApp *app, SiftJunkReporting *out);

/**
 * FR-44 — every saved search, in the user's order, each with its count (D-130).
 *
 * The searches are read here, so the call after one is made, renamed or moved shows it. **The
 * counts are as last read**, by the refresh [`sift_request_saved_search_counts`] asks for
 * (D-152): this reads no mail.
 *
 * The rows are borrowed like every other row array here, and the text behind them lives in
 * the layer until the next call replaces it.
 *
 * # Safety
 * `app` and `out` must be valid.
 */
SiftStatus sift_saved_searches(SiftApp *app, SiftRows_SiftSavedSearch *out);

/**
 * Count every saved search again, off the shell's loop — what [`sift_saved_searches`] then
 * answers with (D-130, D-152).
 *
 * [`sift_request_counts`] in every respect but what is read, and asked at the same moments. It
 * is a call of its own because the two do not take the same time: a folder's count is a row,
 * and a saved search can pass over a mailbox, so folders waiting for this would be drawn when
 * the slowest search ended.
 *
 * `Failed` means a store refused at least one of them, which keeps the count it had, as
 * [`sift_request_counts`] says. A search whose account or folder is gone is not a failure: it is
 * read, and found to have nothing to count.
 *
 * Each count is the local search alone, read to L-43. The server is never asked and nothing is
 * armed, so a smart folder costs no wakeup of its own.
 *
 * # Safety
 * As [`sift_request_counts`].
 */
SiftStatus sift_request_saved_search_counts(SiftApp *app,
                                            SiftAnswerCallback callback,
                                            void *context,
                                            uint64_t *ticket);

/**
 * FR-44 — keep a search as a smart folder, last in the order, and write its identity.
 *
 * The scope is [`sift_search`]'s: `account` zero is every account, and `folder` zero is every
 * folder of it. A blank name or query, an account the installation does not hold, a folder
 * without an account or not of it, and a store that refused are each an error, and nothing
 * is kept.
 *
 * # Safety
 * `app` and `out_id` must be valid; both strings must point to their lengths in UTF-8.
 */
SiftStatus sift_save_search(SiftApp *app,
                            const uint8_t *name,
                            size_t name_len,
                            const uint8_t *query,
                            size_t query_len,
                            SiftId account,
                            int64_t folder,
                            int64_t *out_id);

/**
 * FR-44 — rename a saved search, change its query, or change its scope. It keeps its place.
 *
 * Refused as [`sift_save_search`] refuses, and where there is no such search.
 *
 * # Safety
 * As [`sift_save_search`], with no out-parameter.
 */
SiftStatus sift_edit_saved_search(SiftApp *app,
                                  int64_t id,
                                  const uint8_t *name,
                                  size_t name_len,
                                  const uint8_t *query,
                                  size_t query_len,
                                  SiftId account,
                                  int64_t folder);

/**
 * FR-44 — forget a saved search. Nothing in any mailbox changes, and one already gone is not
 * an error.
 *
 * # Safety
 * `app` must be valid.
 */
SiftStatus sift_remove_saved_search(SiftApp *app, int64_t id);

/**
 * FR-44 — move a saved search to place `to` in the order, counted from zero, the others
 * closing up around it. A place past the end is the end.
 *
 * # Safety
 * `app` must be valid.
 */
SiftStatus sift_move_saved_search(SiftApp *app, int64_t id, uint32_t to);

/**
 * FR-34's *every cache's statistics*: each cache the layer holds in memory, with the budget it
 * declared.
 *
 * Fast: nothing is read from disk that is not already counted. The rows are the layer's and
 * are replaced by the next call.
 *
 * # Safety
 * `app` and `out` must be valid.
 */
SiftStatus sift_caches(SiftApp *app, SiftRows_SiftCache *out);

/**
 * Why the launch's open was refused — #231.
 *
 * Read after [`sift_request_open`], or [`sift_request_set_aside_registry`], answered
 * [`SiftStatus::Failed`]: the answer carries no reason, and this is where the alert finds
 * one. [`SiftOpenRefusal::NONE`] where the open has not been refused.
 *
 * # Safety
 * `app` and `out` must be valid.
 */
SiftStatus sift_open_refusal(SiftApp *app, SiftOpenRefused *out);

/**
 * #231's way forward from a registry the launch could not open: rename it, with the engine's
 * files beside it, to `installation.registry.unreadable-<seconds>`, then open the container
 * again — on the layer's worker, answered through `callback` like [`sift_request_open`].
 *
 * **Never deletes anything.** The registry is renamed in place and kept, and only while no
 * account's files are in the container: the registry is the one record of them, and a fresh
 * one beside them would make them files nobody can open. The worker checks that again before
 * it renames, so an account file that appeared since the refusal is still refused.
 *
 * `Ok` once the container is open, empty of accounts, and the rest of the launch can follow;
 * `Failed` where nothing was set aside or the open that followed was refused too —
 * [`sift_open_refusal`] then says why. `Failed` from this call itself means the open was not
 * refused at the registry with nothing to lose, or the layer is shutting down.
 *
 * # Safety
 * `app` and `ticket` must be valid; `context` must stay valid until the callback for this
 * ticket has returned.
 */
SiftStatus sift_request_set_aside_registry(SiftApp *app,
                                           SiftAnswerCallback callback,
                                           void *context,
                                           uint64_t *ticket);

/**
 * How far the gesture being carried out in steps has got, for a window that opens while one is
 * — D-156. The rest is said by `gesture_progressed`, as is how it ended.
 *
 * Anything but [`SiftStatus::Ok`] is that none is running, as it is for `sift_undoable`.
 *
 * # Safety
 * `app` and `out` must be valid.
 */
SiftStatus sift_gesture_progress(SiftApp *app, SiftGestureProgress *out);

#endif  /* SIFT_ABI_H */
