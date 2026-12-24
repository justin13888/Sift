//! The fetch behind an allowed answer, and the bytes it hands the body view.
//!
//! # Why the broker defines the fetch and does not perform it
//!
//! D-59's layer table puts this crate below the network: the rendering layer "may not reach
//! the store, the network, the adapters", and the broker is the one component in it with an
//! edge outward — **expressed as a trait it defines and the application layer implements**.
//! [`Fetch`] is that trait. What a fetch is allowed to be, what it is held to, and what of it
//! reaches the engine are decided here; which socket carries it is the application's.
//!
//! # What is handed over — D-29
//!
//! Original bytes, after **bounded structural validation**: the leading bytes must be one of
//! the raster formats below, and the header's own dimensions are held to L-12 before a byte is
//! handed to the engine that will decode it. Vector images are refused rather than rasterized
//! — D-29's honest fallback — because an XML surface with external references is a parser this
//! pipeline never inspected. Everything else is refused too: a format the broker cannot bound
//! is one whose decode it cannot bound.
//!
//! # Streamed, counted, and cancelled
//!
//! Nothing is buffered here beyond the header the validation needs, which is itself bounded;
//! what one fetch shares with another request is D-133's window, which has a budget. Every
//! byte that arrives is counted against L-10 and L-13 **as it arrives**, because the sender
//! controls the declared length and the body both. Every read checks the document's token and
//! the load's deadline, so navigation cancels a fetch mid-body and a stalled one ends.

use crate::broker::{Answer, Grant, Reader, Reason, Unavailable, transferred_bound};
pub use crate::sniff::{Format, Sniff, sniff};
use sift_foundation::limits::L12_RASTER_PIXELS;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long one load may take from being let go to its last byte — D-91's deadline.
///
/// Not in the limits register, and not measured: D-91 requires that every load have one and
/// names no number. Twice the transport's own I/O timeout, so a single stalled read ends the
/// load rather than outliving it, and short enough that a slot held by a dead fetch is given
/// back while the reader is still looking at the message.
pub const LOAD_DEADLINE: Duration = Duration::from_secs(60);

/// The most bytes read to find a header before the resource is refused.
///
/// A JPEG's frame header follows whatever metadata segments the sender put first, so the
/// search is bounded rather than exhaustive: a sender who can make the broker buffer without
/// limit has found the buffering D-91 rejects.
pub const SNIFF_BOUND: usize = 256 * 1024;

/// The body of one remote resource, read as it arrives.
///
/// Implemented by the application over its transport. A source has already been checked for a
/// usable status; what it yields is the body and nothing else.
pub trait Source {
    /// Read some of the body. `Ok(0)` is the end of it.
    ///
    /// # Errors
    /// The body could not be read — the connection failed, or the answer ended inside its own
    /// framing. Never a short success: a truncated image drawn as though it were whole is a
    /// lie told to the reader.
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, Unavailable>;

    /// The length the server declared for the body, where it declared one.
    fn declared_length(&self) -> Option<u64> {
        None
    }
}

/// Opening a remote resource. The broker's edge outward, implemented above it.
pub trait Fetch {
    /// Movable between threads: a shared body is read by whichever request needs its next
    /// bytes, and each request runs on a thread of its own.
    type Source: Source + Send + 'static;

    /// Request `url` and hand back its body.
    ///
    /// # Errors
    /// [`Unavailable::NotFetchable`] where the address cannot be fetched at all, or was
    /// answered with anything but the resource.
    fn open(&mut self, url: &str) -> Result<Self::Source, Unavailable>;
}

/// One allowed resource, validated and on its way to the engine.
#[derive(Debug)]
pub struct Stream {
    grant: Grant,
    source: Reader,
    deadline: Instant,
    format: Format,
    /// The bytes read to validate the header, handed out before anything else. Emptied once
    /// they have been, so a long body holds one read rather than its first quarter-megabyte.
    prefix: Vec<u8>,
    handed: usize,
    /// Every byte the source has yielded, the prefix included. What L-10 and L-13 are
    /// enforced against.
    received: u64,
}

/// Fetch an allowed resource and validate it, holding one of its document's slots.
///
/// The order is the design. D-134's delay before everything, and `allowed` is counted from
/// its end: an image held is one whose load has not begun, so no delay can use up the time it
/// had to arrive in. Then the slot, because queueing for it is what bounds how many
/// fetches one message can have open; then the connection, or a seat at the one another
/// allowed request made for the same address (D-133); then the declared length, so a
/// declared oversize costs no body; then the header, **before any byte reaches the engine**.
///
/// # Errors
/// The answer the request gets instead: *blocked* where Sift refused what arrived — a bound,
/// or D-29's validation — and *unavailable* where it did not arrive, the document went, or
/// the deadline passed.
pub fn open<F: Fetch>(
    mut grant: Grant,
    fetch: &mut F,
    allowed: Duration,
) -> Result<Stream, Answer> {
    grant.released().map_err(Answer::Unavailable)?;
    let deadline = Instant::now() + allowed;
    let slot = grant.acquire(deadline);
    grant.settled(slot).map_err(Answer::Unavailable)?;
    let joined = Arc::clone(&grant.window).join(&grant, fetch, deadline);
    let source = grant.settled(joined).map_err(Answer::Unavailable)?;
    if let Some(bound) = source.declared_length().and_then(transferred_bound) {
        return Err(Answer::Blocked(Reason::Bounds(bound)));
    }

    let mut prefix = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    let (format, width, height) = loop {
        match sniff(&prefix) {
            Sniff::Is {
                format,
                width,
                height,
            } => break (format, width, height),
            Sniff::Refused(why) => return Err(Answer::Blocked(Reason::Validation(why))),
            Sniff::Need => {}
        }
        if prefix.len() >= SNIFF_BOUND {
            return Err(Answer::Blocked(Reason::Validation(
                "no image header within the bytes the broker reads to find one",
            )));
        }
        live(&grant, deadline)?;
        let room = chunk.len().min(SNIFF_BOUND - prefix.len());
        let n = source
            .read(&mut chunk[..room])
            .map_err(Answer::Unavailable)?;
        if n == 0 {
            // It ended before saying what it was. That is a resource that did not arrive,
            // not one Sift refused.
            return Err(Answer::Unavailable(Unavailable::NotFetchable));
        }
        prefix.extend_from_slice(&chunk[..n]);
    };

    // L-12 against the header's own dimensions, before the engine decodes a pixel. L-11 is
    // the same number and bounds the classifier's decode, which reads these same bytes.
    if u64::from(width) * u64::from(height) > L12_RASTER_PIXELS {
        return Err(Answer::Blocked(Reason::Bounds("L-12 rasterized pixels")));
    }
    let received = prefix.len() as u64;
    if let Some(bound) = transferred_bound(received) {
        return Err(Answer::Blocked(Reason::Bounds(bound)));
    }
    Ok(Stream {
        grant,
        source,
        deadline,
        format,
        prefix,
        handed: 0,
        received,
    })
}

/// Whether a fetch may go on: its document is live and its deadline has not passed.
fn live(grant: &Grant, deadline: Instant) -> Result<(), Answer> {
    if grant.is_revoked() {
        return Err(Answer::Unavailable(Unavailable::Revoked));
    }
    if Instant::now() >= deadline {
        return Err(Answer::Unavailable(Unavailable::Deadline));
    }
    Ok(())
}

impl Stream {
    /// What the bytes are, as the engine is to be told.
    #[must_use]
    pub const fn format(&self) -> Format {
        self.format
    }

    /// The next bytes, `Ok(0)` at the end.
    ///
    /// # Errors
    /// Revocation and the deadline, checked before every read; a bound, the moment what
    /// arrived crosses it — **refused, not truncated**, because a truncated image is one whose
    /// shape the sender chose by choosing where the cap fell; and a body that ended early.
    pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, Answer> {
        live(&self.grant, self.deadline)?;
        if self.handed < self.prefix.len() {
            let n = buf.len().min(self.prefix.len() - self.handed);
            buf[..n].copy_from_slice(&self.prefix[self.handed..self.handed + n]);
            self.handed += n;
            if self.handed == self.prefix.len() {
                self.prefix = Vec::new();
                self.handed = 0;
            }
            return Ok(n);
        }
        let n = self.source.read(buf).map_err(Answer::Unavailable)?;
        self.received += n as u64;
        if let Some(bound) = transferred_bound(self.received) {
            return Err(Answer::Blocked(Reason::Bounds(bound)));
        }
        Ok(n)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::broker::{Broker, Position, Request};
    use crate::token::Address;
    use sift_block::engine::{Authority, Blocker};
    use sift_block::origin::{Authentication, Infrastructure, Origin};
    use sift_foundation::limits::{L10_IMAGE_BYTES, L13_FETCH_BYTES, L29_DOC_CONCURRENCY};

    pub(crate) fn png(width: u32, height: u32) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        b.extend_from_slice(&width.to_be_bytes());
        b.extend_from_slice(&height.to_be_bytes());
        b.extend_from_slice(&[8, 6, 0, 0, 0]);
        b
    }

    /// A source over bytes in memory, handing out at most `step` per read.
    #[derive(Debug)]
    struct Memory {
        bytes: Vec<u8>,
        at: usize,
        step: usize,
        declared: Option<u64>,
    }

    impl Source for Memory {
        fn read(&mut self, buf: &mut [u8]) -> Result<usize, Unavailable> {
            let n = buf.len().min(self.step).min(self.bytes.len() - self.at);
            buf[..n].copy_from_slice(&self.bytes[self.at..self.at + n]);
            self.at += n;
            Ok(n)
        }
        fn declared_length(&self) -> Option<u64> {
            self.declared
        }
    }

    /// A fetch that hands out one fixed body and records what it was asked for.
    #[derive(Debug, Default)]
    struct Canned {
        body: Vec<u8>,
        step: usize,
        declared: Option<u64>,
        asked: Vec<String>,
    }

    impl Fetch for Canned {
        type Source = Memory;
        fn open(&mut self, url: &str) -> Result<Memory, Unavailable> {
            self.asked.push(url.to_owned());
            Ok(Memory {
                bytes: self.body.clone(),
                at: 0,
                step: self.step.max(1),
                declared: self.declared,
            })
        }
    }

    fn canned(body: Vec<u8>) -> Canned {
        Canned {
            body,
            step: 7,
            ..Canned::default()
        }
    }

    /// A broker with one allowed document of `n` positions, and a grant for position 0.
    fn granted(n: usize) -> (Broker, crate::token::Token, Grant) {
        let origin = Origin::derive(&Authentication {
            signing_domain: Some("sender.test".to_owned()),
            ..Authentication::default()
        });
        let mut broker = Broker::new();
        let positions = (0..n)
            .map(|i| Position {
                url: format!("https://cdn.test/{i}.png"),
                declared_length: None,
                declared_width: Some(600),
                declared_height: Some(400),
                declared_pixels: None,
                style: None,
                alt: Some("an image".to_owned()),
                in_zero_height_container: false,
                request_type: "image".to_owned(),
            })
            .collect();
        let token = broker.open_document(origin, positions);
        assert!(broker.allow_once(token.as_str()));
        let grant = grant_for(&broker, &token, 0).expect("allowed");
        (broker, token, grant)
    }

    fn grant_for(broker: &Broker, token: &crate::token::Token, i: usize) -> Result<Grant, Answer> {
        let authority = Authority::Loaded(Box::new(Blocker::from_rules(&[
            "||tracker.test^".to_owned()
        ])));
        broker.grant(
            &Request {
                url: Address {
                    token: token.clone(),
                    position: i,
                }
                .to_url(),
                transferred_length: None,
            },
            &authority,
            &Infrastructure::default(),
        )
    }

    fn later() -> Instant {
        Instant::now() + LOAD_DEADLINE
    }

    fn drain(stream: &mut Stream) -> Result<Vec<u8>, Answer> {
        let mut out = Vec::new();
        let mut buf = [0u8; 5];
        loop {
            let n = stream.read(&mut buf)?;
            if n == 0 {
                return Ok(out);
            }
            out.extend_from_slice(&buf[..n]);
        }
    }

    #[test]
    fn an_allowed_image_arrives_whole_and_unaltered() {
        // D-29: original bytes after validation, not a re-encoding of them.
        let mut body = png(600, 400);
        body.extend(std::iter::repeat_n(0xab, 10_000));
        let (_broker, _token, grant) = granted(1);
        let mut fetch = canned(body.clone());
        let mut stream = open(grant, &mut fetch, LOAD_DEADLINE).expect("validated");
        assert_eq!(stream.format(), Format::Png);
        assert_eq!(drain(&mut stream).unwrap(), body);
        assert_eq!(
            fetch.asked,
            ["https://cdn.test/0.png"],
            "the position's own address"
        );
    }

    #[test]
    fn a_vector_image_is_refused_rather_than_handed_to_the_engine() {
        // D-29's honest fallback: an XML surface with external references is a parser this
        // pipeline never inspected.
        let (_broker, _token, grant) = granted(1);
        let mut fetch = canned(
            b"<svg xmlns=\"http://www.w3.org/2000/svg\"><image href=\"https://x/\"/></svg>"
                .to_vec(),
        );
        assert!(matches!(
            open(grant, &mut fetch, LOAD_DEADLINE),
            Err(Answer::Blocked(Reason::Validation(_)))
        ));
    }

    #[test]
    fn a_decode_bomb_is_refused_from_its_header_before_a_pixel_is_decoded() {
        // Ten thousand by ten thousand is a hundred megapixels in a few dozen bytes.
        let (_broker, _token, grant) = granted(1);
        let mut fetch = canned(png(10_000, 10_000));
        assert_eq!(
            open(grant, &mut fetch, LOAD_DEADLINE).unwrap_err(),
            Answer::Blocked(Reason::Bounds("L-12 rasterized pixels"))
        );
    }

    #[test]
    fn a_declared_oversize_is_refused_before_the_body_is_read() {
        let (_broker, _token, grant) = granted(1);
        let mut fetch = canned(png(10, 10));
        fetch.declared = Some(L13_FETCH_BYTES + 1);
        assert_eq!(
            open(grant, &mut fetch, LOAD_DEADLINE).unwrap_err(),
            Answer::Blocked(Reason::Bounds("L-13 single fetch without confirmation"))
        );
    }

    #[test]
    fn a_body_larger_than_it_declared_is_refused_as_it_arrives_rather_than_truncated() {
        // A small declaration with a large body is the obvious way around a declared-length
        // check, so the bound is enforced against what actually arrives.
        let bound = L13_FETCH_BYTES.min(L10_IMAGE_BYTES);
        let mut body = png(10, 10);
        body.resize(usize::try_from(bound).unwrap() + 1, 0);
        let (_broker, _token, grant) = granted(1);
        let mut fetch = canned(body);
        fetch.step = 1024 * 1024;
        fetch.declared = Some(1024);
        let mut stream = open(grant, &mut fetch, LOAD_DEADLINE).expect("the header is fine");
        let mut buf = vec![0u8; 1024 * 1024];
        let refused = loop {
            match stream.read(&mut buf) {
                Ok(0) => panic!("the whole oversize body was handed over"),
                Ok(_) => {}
                Err(answer) => break answer,
            }
        };
        assert!(
            matches!(refused, Answer::Blocked(Reason::Bounds(_))),
            "{refused:?}"
        );
    }

    #[test]
    fn navigation_cancels_a_fetch_mid_body() {
        // D-90 revokes at navigation, and D-91 cancels and answers rather than racing.
        let mut body = png(10, 10);
        body.extend(std::iter::repeat_n(0, 4096));
        let (mut broker, token, grant) = granted(1);
        let mut fetch = canned(body);
        let mut stream = open(grant, &mut fetch, LOAD_DEADLINE).expect("validated");
        let mut buf = [0u8; 8];
        stream.read(&mut buf).expect("live");
        assert!(broker.revoke(&token));
        assert_eq!(
            stream.read(&mut buf),
            Err(Answer::Unavailable(Unavailable::Revoked))
        );
    }

    /// A fetch whose proxy is down.
    struct Down;

    impl Fetch for Down {
        type Source = Memory;
        fn open(&mut self, _url: &str) -> Result<Memory, Unavailable> {
            Err(Unavailable::Proxy(crate::broker::ProxyFault::Unreachable))
        }
    }

    #[test]
    fn an_image_the_proxy_did_not_deliver_is_remembered_until_one_gets_through() {
        // D-135: known only after the fetch, so the document keeps it for the reader's count.
        let (broker, token, grant) = granted(1);
        assert_eq!(broker.undelivered(token.as_str()), []);
        let fault = crate::broker::ProxyFault::Unreachable;
        assert_eq!(
            open(grant, &mut Down, LOAD_DEADLINE).unwrap_err(),
            Answer::Unavailable(Unavailable::Proxy(fault))
        );
        assert_eq!(broker.undelivered(token.as_str()), [(0, fault)]);

        // The failure is not shared with the next request, which makes its own.
        let again = grant_for(&broker, &token, 0).expect("allowed");
        open(again, &mut canned(png(10, 10)), LOAD_DEADLINE).expect("the proxy is back");
        assert_eq!(broker.undelivered(token.as_str()), []);
    }

    #[test]
    fn an_image_that_waited_out_a_proxy_that_is_down_is_counted_with_the_ones_it_failed() {
        // D-135 with L-29: more images than slots, and a proxy that never answers.
        let (broker, token, first) = granted(3);
        let late = |i| {
            let grant = grant_for(&broker, &token, i).expect("allowed");
            let answer = open(grant, &mut Down, Duration::ZERO).unwrap_err();
            assert_eq!(answer, Answer::Unavailable(Unavailable::Deadline));
        };
        late(1);
        assert_eq!(broker.undelivered(token.as_str()), [], "merely slow");
        open(first, &mut Down, LOAD_DEADLINE).unwrap_err();
        late(2);
        let fault = crate::broker::ProxyFault::Unreachable;
        assert_eq!(
            broker.undelivered(token.as_str()),
            [(0, fault), (1, fault), (2, fault)],
            "whether it ran out of time before the proxy was known to be down or after"
        );
    }

    #[test]
    fn a_proxy_that_took_longer_to_fail_than_the_load_had_is_still_named() {
        // D-135: two addresses that never answer outlast D-91's deadline between them.
        struct Slow;
        impl Fetch for Slow {
            type Source = Memory;
            fn open(&mut self, url: &str) -> Result<Memory, Unavailable> {
                // Nothing is ever sent, so this is the connection attempt's own time passing.
                let (_open, never) = std::sync::mpsc::channel::<()>();
                let _ = never.recv_timeout(Duration::from_millis(60));
                Down.open(url)
            }
        }
        let (broker, token, grant) = granted(1);
        let fault = crate::broker::ProxyFault::Unreachable;
        assert_eq!(
            open(grant, &mut Slow, Duration::from_millis(30)).unwrap_err(),
            Answer::Unavailable(Unavailable::Proxy(fault))
        );
        assert_eq!(broker.undelivered(token.as_str()), [(0, fault)]);
    }

    #[test]
    fn a_load_past_its_deadline_is_answered_unavailable() {
        let (_broker, _token, grant) = granted(1);
        let mut fetch = canned(png(10, 10));
        let mut stream = open(grant, &mut fetch, LOAD_DEADLINE).expect("validated");
        stream.deadline = Instant::now();
        assert_eq!(
            stream.read(&mut [0u8; 8]),
            Err(Answer::Unavailable(Unavailable::Deadline))
        );
    }

    #[test]
    fn a_hold_ends_at_its_own_bound_where_nothing_releases_it() {
        // D-134: a reader is told a longest wait, so a wheel that is late must not make it
        // longer.
        let (broker, token, grant) = granted(1);
        let bound = Duration::from_millis(30);
        broker.delay(token.as_str(), Some(bound));
        assert!(grant.is_held());
        let begun = Instant::now();
        let mut fetch = canned(png(10, 10));
        open(grant, &mut fetch, Duration::from_secs(5)).expect("let go");
        assert!(begun.elapsed() >= bound);
        assert!(!broker.release(token.as_str()), "it was already over");
    }

    #[test]
    fn a_body_that_ends_before_its_header_did_not_arrive_rather_than_being_refused() {
        // FR-12's pair: "this did not arrive" is not "Sift refused this".
        let (_broker, _token, grant) = granted(1);
        let mut fetch = canned(b"\x89PNG\r\n".to_vec());
        assert_eq!(
            open(grant, &mut fetch, LOAD_DEADLINE).unwrap_err(),
            Answer::Unavailable(Unavailable::NotFetchable)
        );
    }

    #[test]
    fn concurrency_is_bounded_per_document_and_a_finished_fetch_gives_its_slot_back() {
        // L-29: queues rather than fails, and a slot that is never returned would stall the
        // ninth image of every message for good.
        let bound = usize::try_from(L29_DOC_CONCURRENCY).unwrap();
        let (broker, token, first) = granted(bound + 1);
        let mut held = vec![first];
        for i in 1..=bound {
            held.push(grant_for(&broker, &token, i).expect("allowed"));
        }
        for grant in held.iter_mut().take(bound) {
            grant.acquire(later()).expect("a free slot");
        }
        assert_eq!(broker.in_flight(token.as_str()), Some(bound));

        // The one past the bound waits, and here times out rather than being refused outright.
        let mut extra = held.pop().expect("one more");
        assert_eq!(
            extra.acquire(Instant::now() + Duration::from_millis(20)),
            Err(Unavailable::Deadline)
        );

        // Giving one back is what lets it through.
        drop(held.pop());
        assert_eq!(broker.in_flight(token.as_str()), Some(bound - 1));
        extra.acquire(later()).expect("the freed slot");
        assert_eq!(broker.in_flight(token.as_str()), Some(bound));
    }

    #[test]
    fn revocation_wakes_a_fetch_waiting_for_a_slot() {
        let bound = usize::try_from(L29_DOC_CONCURRENCY).unwrap();
        let (mut broker, token, first) = granted(bound + 1);
        let mut held = vec![first];
        for i in 1..bound {
            held.push(grant_for(&broker, &token, i).expect("allowed"));
        }
        for grant in &mut held {
            grant.acquire(later()).expect("a free slot");
        }
        let mut waiting = grant_for(&broker, &token, bound).expect("allowed");
        let waiter = std::thread::spawn(move || waiting.acquire(Instant::now() + LOAD_DEADLINE));
        assert!(broker.revoke(&token));
        assert_eq!(waiter.join().unwrap(), Err(Unavailable::Revoked));
    }

    #[test]
    fn a_shed_cancels_a_fetch_mid_body_and_wakes_a_fetch_waiting_for_a_slot() {
        // D-93: L3 revokes every live document at once, and each grant under one learns it
        // exactly as it would from navigation — the stream at its next read, the waiter at once.
        let bound = usize::try_from(L29_DOC_CONCURRENCY).unwrap();
        let (mut broker, token, first) = granted(bound + 1);
        let mut body = png(10, 10);
        body.extend(std::iter::repeat_n(0, 4096));
        let mut fetch = canned(body);
        let mut stream = open(first, &mut fetch, LOAD_DEADLINE).expect("validated");
        let mut buf = [0u8; 8];
        stream.read(&mut buf).expect("live");

        let mut held = Vec::new();
        for i in 1..bound {
            let mut grant = grant_for(&broker, &token, i).expect("allowed");
            grant.acquire(later()).expect("a free slot");
            held.push(grant);
        }
        assert_eq!(broker.in_flight(token.as_str()), Some(bound));
        let mut waiting = grant_for(&broker, &token, bound).expect("allowed");
        let waiter = std::thread::spawn(move || waiting.acquire(Instant::now() + LOAD_DEADLINE));

        broker.shed();

        assert_eq!(waiter.join().unwrap(), Err(Unavailable::Revoked));
        assert_eq!(
            stream.read(&mut buf),
            Err(Answer::Unavailable(Unavailable::Revoked))
        );
        assert!(held.iter().all(Grant::is_revoked));
        assert_eq!(broker.live_documents(), 0);
    }

    #[test]
    fn a_refused_position_is_granted_nothing() {
        // The grant is the same decision as the answer: an unallowed sender fetches nothing.
        let mut broker = Broker::new();
        let token = broker.open_document(
            Origin::Null,
            vec![Position {
                url: "https://cdn.test/x.png".to_owned(),
                declared_length: None,
                declared_width: None,
                declared_height: None,
                declared_pixels: None,
                style: None,
                alt: None,
                in_zero_height_container: false,
                request_type: "image".to_owned(),
            }],
        );
        assert_eq!(
            grant_for(&broker, &token, 0).unwrap_err(),
            Answer::Blocked(Reason::NotAllowedBySender)
        );
    }

    #[test]
    fn a_jpeg_that_hides_its_header_past_the_bound_is_refused() {
        // Metadata segments of the maximum length, one after another, forever.
        let mut body = vec![0xff, 0xd8];
        while body.len() <= SNIFF_BOUND {
            body.extend_from_slice(&[0xff, 0xe1, 0xff, 0xff]);
            body.extend(std::iter::repeat_n(0, 0xfffd));
        }
        let (_broker, _token, grant) = granted(1);
        let mut fetch = canned(body);
        fetch.step = 16 * 1024;
        assert!(matches!(
            open(grant, &mut fetch, LOAD_DEADLINE),
            Err(Answer::Blocked(Reason::Validation(_)))
        ));
    }
}
