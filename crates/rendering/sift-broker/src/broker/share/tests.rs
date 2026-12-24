//! D-133's window: one fetch, and what sharing it must never change.

use super::*;
use crate::broker::{Answer, Broker, Position, Reason, Request};
use crate::stream::{LOAD_DEADLINE, Stream, open};
use crate::token::{Address, Token};
use sift_block::engine::{Authority, Blocker};
use sift_block::origin::{Authentication, Infrastructure, Origin};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

const PICTURE: &str = "https://cdn.test/picture.png";

fn png(len: usize) -> Vec<u8> {
    let mut body = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x0a\0\0\0\x0a\x08\x06\0\0\0".to_vec();
    let mut n = 0u8;
    while body.len() < len {
        body.push(n);
        n = n.wrapping_mul(5).wrapping_add(17);
    }
    body
}

/// A body whose bytes arrive when the test sends them, and which says when it was let go of.
struct Fed {
    from: Receiver<Vec<u8>>,
    left: Vec<u8>,
    dropped: Arc<AtomicBool>,
}

impl Source for Fed {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, Unavailable> {
        if self.left.is_empty() {
            // A sender that is gone is the end of the body.
            self.left = self.from.recv().unwrap_or_default();
        }
        let n = self.left.len().min(buf.len());
        buf[..n].copy_from_slice(&self.left[..n]);
        self.left.drain(..n);
        Ok(n)
    }
}

impl Drop for Fed {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::SeqCst);
    }
}

/// A network that counts what it was asked for. Every request of a test shares one.
#[derive(Clone, Default)]
struct Network {
    opened: Arc<AtomicUsize>,
    dropped: Arc<AtomicBool>,
    next: Arc<Mutex<VecDeque<Receiver<Vec<u8>>>>>,
}

impl Network {
    /// Queue a body the test feeds by hand.
    fn feeding(&self) -> Sender<Vec<u8>> {
        let (send, receive) = channel();
        self.next.lock().unwrap().push_back(receive);
        send
    }

    /// Queue a whole body.
    fn whole(&self, body: Vec<u8>) {
        self.feeding().send(body).unwrap();
    }

    fn opened(&self) -> usize {
        self.opened.load(Ordering::SeqCst)
    }
}

impl Fetch for Network {
    type Source = Fed;
    fn open(&mut self, _url: &str) -> Result<Fed, Unavailable> {
        self.opened.fetch_add(1, Ordering::SeqCst);
        let from = self
            .next
            .lock()
            .unwrap()
            .pop_front()
            .ok_or(Unavailable::NotFetchable)?;
        Ok(Fed {
            from,
            left: Vec::new(),
            dropped: Arc::clone(&self.dropped),
        })
    }
}

fn position(url: &str) -> Position {
    Position {
        url: url.to_owned(),
        declared_length: None,
        declared_width: Some(600),
        declared_height: Some(400),
        declared_pixels: None,
        style: None,
        alt: Some("a picture".to_owned()),
        in_zero_height_container: false,
        request_type: "image".to_owned(),
    }
}

fn sender(domain: &str) -> Origin {
    Origin::derive(&Authentication {
        signing_domain: Some(domain.to_owned()),
        ..Authentication::default()
    })
}

fn document(broker: &mut Broker, from: &str, url: &str) -> Token {
    broker.open_document(sender(from), vec![position(url)])
}

fn allowed(broker: &mut Broker, url: &str) -> Token {
    let token = document(broker, "sender.test", url);
    assert!(broker.allow_once(token.as_str()));
    token
}

fn grant(broker: &Broker, token: &Token) -> Result<Grant, Answer> {
    broker.grant(
        &Request {
            url: Address {
                token: token.clone(),
                position: 0,
            }
            .to_url(),
            transferred_length: None,
        },
        &Authority::Loaded(Box::new(Blocker::from_rules(&[
            "||tracker.test^".to_owned()
        ]))),
        &Infrastructure::default(),
    )
}

fn load(broker: &Broker, token: &Token, network: &mut Network) -> Result<Stream, Answer> {
    open(
        grant(broker, token)?,
        network,
        Instant::now() + LOAD_DEADLINE,
    )
}

fn rest(stream: &mut Stream) -> Result<Vec<u8>, Answer> {
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let n = stream.read(&mut buf)?;
        if n == 0 {
            return Ok(out);
        }
        out.extend_from_slice(&buf[..n]);
    }
}

#[test]
fn two_messages_asking_for_one_address_make_one_request() {
    let mut broker = Broker::new();
    let mut network = Network::default();
    let body = png(100_000);
    network.whole(body.clone());

    let first = allowed(&mut broker, PICTURE);
    let second = allowed(&mut broker, PICTURE);
    assert_ne!(first.as_str(), second.as_str(), "each has its own token");

    let mut one = load(&broker, &first, &mut network).expect("allowed");
    let mut two = load(&broker, &second, &mut network).expect("allowed");
    assert_eq!(one.format(), two.format());
    assert_eq!(rest(&mut one).unwrap(), body);
    assert_eq!(rest(&mut two).unwrap(), body);
    // And one that asks after both have finished, while the window lasts.
    drop((one, two));
    let third = allowed(&mut broker, PICTURE);
    let mut three = load(&broker, &third, &mut network).expect("allowed");
    assert_eq!(rest(&mut three).unwrap(), body);

    assert_eq!(network.opened(), 1);
    let shared = broker.shared();
    assert_eq!((shared.hits, shared.misses), (2, 1));
}

#[test]
fn an_address_that_differs_at_all_is_a_fetch_of_its_own() {
    let mut broker = Broker::new();
    let mut network = Network::default();
    for url in [
        PICTURE,
        "https://cdn.test/picture.png?",
        "https://CDN.test/picture.png",
    ] {
        network.whole(png(100));
        let token = allowed(&mut broker, url);
        rest(&mut load(&broker, &token, &mut network).expect("allowed")).unwrap();
    }
    assert_eq!(network.opened(), 3);
}

#[test]
fn bytes_reach_a_waiting_message_as_they_arrive() {
    // D-91's streaming, for a participant that did not make the request.
    let mut broker = Broker::new();
    let mut network = Network::default();
    let feed = network.feeding();
    feed.send(png(64)).unwrap();
    let first = allowed(&mut broker, PICTURE);
    let second = allowed(&mut broker, PICTURE);
    let _one = load(&broker, &first, &mut network).expect("allowed");
    let mut two = load(&broker, &second, &mut network).expect("allowed");
    let mut buf = [0u8; 256];
    assert_eq!(two.read(&mut buf), Ok(64));
    feed.send(vec![7; 100]).unwrap();
    assert_eq!(two.read(&mut buf), Ok(100), "and the body has not ended");
    assert!(!network.dropped.load(Ordering::SeqCst));
}

#[test]
fn tearing_down_the_first_message_does_not_cancel_the_fetch_a_second_waits_on() {
    let mut broker = Broker::new();
    let mut network = Network::default();
    let feed = network.feeding();
    let body = png(200);
    feed.send(body[..64].to_vec()).unwrap();
    let first = allowed(&mut broker, PICTURE);
    let second = allowed(&mut broker, PICTURE);
    let mut one = load(&broker, &first, &mut network).expect("allowed");
    let mut two = load(&broker, &second, &mut network).expect("allowed");
    let waiting = std::thread::spawn(move || rest(&mut two));

    assert!(broker.revoke(&first));
    assert_eq!(
        one.read(&mut [0; 8]),
        Err(Answer::Unavailable(Unavailable::Revoked)),
        "the one torn down is answered as it always was"
    );
    drop(one);
    assert!(!network.dropped.load(Ordering::SeqCst));
    feed.send(body[64..].to_vec()).unwrap();
    drop(feed);
    assert_eq!(waiting.join().unwrap().unwrap(), body);
    assert_eq!(network.opened(), 1);
}

#[test]
fn tearing_down_both_messages_cancels_the_fetch() {
    let mut broker = Broker::new();
    let mut network = Network::default();
    let feed = network.feeding();
    feed.send(png(64)).unwrap();
    let first = allowed(&mut broker, PICTURE);
    let second = allowed(&mut broker, PICTURE);
    let mut one = load(&broker, &first, &mut network).expect("allowed");
    let mut two = load(&broker, &second, &mut network).expect("allowed");
    broker.revoke(&first);
    broker.revoke(&second);
    for stream in [&mut one, &mut two] {
        assert_eq!(
            stream.read(&mut [0; 8]),
            Err(Answer::Unavailable(Unavailable::Revoked))
        );
    }
    drop(one);
    assert!(!network.dropped.load(Ordering::SeqCst));
    drop(two);
    assert!(
        network.dropped.load(Ordering::SeqCst),
        "the connection goes with the last of them"
    );
    let shared = broker.shared();
    assert_eq!((shared.entries, shared.live_bytes), (0, 0));
}

#[test]
fn revocation_wakes_a_message_waiting_on_bytes_another_is_reading() {
    let mut broker = Broker::new();
    let mut network = Network::default();
    let feed = network.feeding();
    feed.send(png(64)).unwrap();
    let first = allowed(&mut broker, PICTURE);
    let second = allowed(&mut broker, PICTURE);
    let mut one = load(&broker, &first, &mut network).expect("allowed");
    let mut two = load(&broker, &second, &mut network).expect("allowed");
    let mut buf = [0u8; 64];
    one.read(&mut buf).unwrap();
    two.read(&mut buf).unwrap();

    // Whichever gets the turn blocks on the feed; the other waits for it. Both are answered
    // once the document is gone, the reader at its next look and the waiter at once.
    let reading = std::thread::spawn(move || rest(&mut one));
    let waiting = std::thread::spawn(move || rest(&mut two));
    broker.revoke(&first);
    broker.revoke(&second);
    drop(feed);
    for thread in [reading, waiting] {
        assert_eq!(
            thread.join().unwrap(),
            Err(Answer::Unavailable(Unavailable::Revoked))
        );
    }
}

#[test]
fn an_address_allowed_for_one_sender_is_not_served_to_a_sender_it_is_blocked_for() {
    // The window is reached through a grant, and a refused request is never given one.
    let mut broker = Broker::new();
    let mut network = Network::default();
    network.whole(png(500));
    assert!(broker.allow_origin("", &sender("sender.test")));
    let first = document(&mut broker, "sender.test", PICTURE);
    let other = document(&mut broker, "stranger.test", PICTURE);
    rest(&mut load(&broker, &first, &mut network).expect("allowed")).unwrap();
    assert_eq!(broker.shared().entries, 1, "the bytes are held");
    assert_eq!(
        load(&broker, &other, &mut network).unwrap_err(),
        Answer::Blocked(Reason::NotAllowedBySender)
    );
    assert_eq!(network.opened(), 1);
    assert_eq!(broker.shared().hits, 0, "and the window was never asked");
}

#[test]
fn the_window_ends_and_is_not_extended_by_use() {
    let mut broker = Broker::new();
    let mut network = Network::default();
    network.whole(png(500));
    let first = allowed(&mut broker, PICTURE);
    rest(&mut load(&broker, &first, &mut network).expect("allowed")).unwrap();
    let began = Instant::now();
    broker.expire_shared(began + L47_SHARE_WINDOW - Duration::from_secs(30));
    assert_eq!(broker.shared().entries, 1);
    let again = allowed(&mut broker, PICTURE);
    rest(&mut load(&broker, &again, &mut network).expect("shared")).unwrap();
    broker.expire_shared(began + L47_SHARE_WINDOW);
    assert_eq!(broker.shared().entries, 0, "however lately it was used");
    assert_eq!(broker.shared().live_bytes, 0);
}

#[test]
fn a_fetch_that_failed_is_not_kept() {
    let mut broker = Broker::new();
    let mut network = Network::default();
    let first = allowed(&mut broker, PICTURE);
    assert_eq!(
        load(&broker, &first, &mut network).unwrap_err(),
        Answer::Unavailable(Unavailable::NotFetchable)
    );
    assert_eq!(broker.shared().entries, 0);
    network.whole(png(100));
    load(&broker, &first, &mut network).expect("asked again");
    assert_eq!(network.opened(), 2);
}

#[test]
fn a_panic_in_the_transport_fails_the_fetch_rather_than_stranding_it() {
    struct Panics;
    impl Fetch for Panics {
        type Source = Fed;
        fn open(&mut self, _url: &str) -> Result<Fed, Unavailable> {
            panic!("the transport")
        }
    }
    let mut broker = Broker::new();
    let token = allowed(&mut broker, PICTURE);
    let granted = grant(&broker, &token).unwrap();
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = open(granted, &mut Panics, Instant::now() + LOAD_DEADLINE);
    }));
    assert!(caught.is_err());
    assert_eq!(broker.shared().entries, 0);
    let mut network = Network::default();
    network.whole(png(100));
    load(&broker, &token, &mut network).expect("the next request makes its own");
}

#[test]
fn an_image_larger_than_the_budget_is_streamed_within_it() {
    let budget = usize::try_from(L48_SHARED_IMAGE_BYTES).unwrap();
    let mut broker = Broker::new();
    let mut network = Network::default();
    let body = png(budget + budget / 2);
    network.whole(body.clone());
    let token = allowed(&mut broker, PICTURE);
    let mut stream = load(&broker, &token, &mut network).expect("allowed");
    let mut got = Vec::new();
    let mut buf = vec![0u8; BLOCK];
    loop {
        let n = stream.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        got.extend_from_slice(&buf[..n]);
        assert!(broker.shared().live_bytes <= L48_SHARED_IMAGE_BYTES);
    }
    assert!(got == body, "whole, and unaltered");
    drop(stream);
    assert_eq!(
        broker.shared().entries,
        0,
        "its beginning is gone, so nothing can join it"
    );
}

#[test]
fn a_slower_message_still_gets_every_byte_when_the_budget_runs_out() {
    let budget = usize::try_from(L48_SHARED_IMAGE_BYTES).unwrap();
    let mut broker = Broker::new();
    let mut network = Network::default();
    let body = png(budget + budget / 2);
    network.whole(body.clone());
    let first = allowed(&mut broker, PICTURE);
    let second = allowed(&mut broker, PICTURE);
    let mut one = load(&broker, &first, &mut network).expect("allowed");
    let mut two = load(&broker, &second, &mut network).expect("allowed");
    let ahead = std::thread::spawn(move || rest(&mut one));
    let behind = rest(&mut two).unwrap();
    assert!(behind == body);
    assert!(ahead.join().unwrap().unwrap() == body);
    assert_eq!(network.opened(), 1);
}

#[test]
fn the_oldest_finished_fetch_goes_first_when_room_is_needed() {
    let third = usize::try_from(L48_SHARED_IMAGE_BYTES).unwrap() / 3;
    let mut broker = Broker::new();
    let mut network = Network::default();
    let urls: Vec<String> = (0..3)
        .map(|i| format!("https://cdn.test/{i}.png"))
        .collect();
    for url in &urls {
        network.whole(png(third));
        let token = allowed(&mut broker, url);
        rest(&mut load(&broker, &token, &mut network).expect("allowed")).unwrap();
        assert!(broker.shared().live_bytes <= L48_SHARED_IMAGE_BYTES);
    }
    assert_eq!(broker.shared().evictions, 1);
    let newest = allowed(&mut broker, &urls[2]);
    load(&broker, &newest, &mut network).expect("still held");
    assert_eq!(network.opened(), 3);
    network.whole(png(10));
    let oldest = allowed(&mut broker, &urls[0]);
    load(&broker, &oldest, &mut network).expect("fetched again");
    assert_eq!(network.opened(), 4);
}

#[test]
fn a_release_drops_what_is_finished_and_lets_what_is_being_read_finish() {
    let mut broker = Broker::new();
    let mut network = Network::default();
    network.whole(png(500));
    let kept = allowed(&mut broker, "https://cdn.test/kept.png");
    rest(&mut load(&broker, &kept, &mut network).expect("allowed")).unwrap();
    let body = png(60_000);
    network.whole(body.clone());
    let token = allowed(&mut broker, PICTURE);
    let mut stream = load(&broker, &token, &mut network).expect("allowed");

    broker.release_shared();
    assert_eq!(broker.shared().entries, 1, "only the one being read");
    assert_eq!(rest(&mut stream).unwrap(), body);
    drop(stream);
    let shared = broker.shared();
    assert_eq!((shared.entries, shared.live_bytes), (0, 0));
}
