//! What an allowed fetch waits for, shares and leaves behind, through the application.

use super::*;
use sift_block::origin::{Authentication, Origin};
use sift_broker::broker::Position;
use sift_broker::stream::{Fetch, LOAD_DEADLINE, Source, Stream};
use sift_foundation::limits::L31_WHEEL_SLACK;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

pub(super) const PICTURE: &str = "https://cdn.test/picture.png";

pub(super) fn picture() -> Vec<u8> {
    let mut body = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR\0\0\0\x0a\0\0\0\x0a\x08\x06\0\0\0".to_vec();
    body.resize(40_000, 0x5a);
    body
}

/// An image host that answers every address with one picture and counts the requests. A socket
/// is not an option even in a test: Sift never listens (NFR-24).
#[derive(Clone, Default)]
pub(super) struct Host(Arc<AtomicUsize>);

impl Host {
    pub(super) fn asked(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }
}

pub(super) struct Body(std::io::Cursor<Vec<u8>>);

impl Source for Body {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, Unavailable> {
        Ok(std::io::Read::read(&mut self.0, buf).unwrap_or(0))
    }
}

impl Fetch for Host {
    type Source = Body;
    fn open(&mut self, _url: &str) -> Result<Body, Unavailable> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(Body(std::io::Cursor::new(picture())))
    }
}

/// An open document whose sender's images were allowed once, with one position per address.
pub(super) fn allowed(app: &mut App, urls: &[&str]) -> String {
    let positions = urls
        .iter()
        .map(|url| Position {
            url: (*url).to_owned(),
            declared_length: None,
            declared_width: Some(600),
            declared_height: Some(400),
            declared_pixels: None,
            style: None,
            alt: Some("a picture".to_owned()),
            in_zero_height_container: false,
            request_type: "image".to_owned(),
        })
        .collect();
    let origin = Origin::derive(&Authentication {
        signing_domain: Some("sender.test".to_owned()),
        ..Authentication::default()
    });
    let token = app.resources.open_document(origin, positions);
    assert!(app.resources.allow_once(token.as_str()));
    token.as_str().to_owned()
}

pub(super) fn address(token: &str, position: usize) -> String {
    format!(
        "{}://{token}/{position}",
        sift_foundation::identifiers::INTERNAL_SCHEME
    )
}

pub(super) fn drain(stream: &mut Stream) -> Result<Vec<u8>, Answer> {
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

fn load(app: &mut App, token: &str, host: &mut Host) -> Vec<u8> {
    fetch(app, token, 0, host)
        .join()
        .expect("thread")
        .expect("whole")
}

/// Ask for a position the way the body view does: granted here, fetched on a thread of its own.
fn fetch(
    app: &mut App,
    token: &str,
    position: usize,
    host: &Host,
) -> std::thread::JoinHandle<Result<Vec<u8>, Answer>> {
    let grant = app
        .grant_resource(&address(token, position))
        .expect("allowed");
    let mut host = host.clone();
    std::thread::spawn(move || {
        drain(&mut sift_broker::stream::open(
            grant,
            &mut host,
            LOAD_DEADLINE,
        )?)
    })
}

/// A clock the test moves: monotonic nanoseconds and wall milliseconds, together.
#[derive(Clone)]
struct Hand(Arc<std::sync::Mutex<Duration>>);

impl sift_scheduler::clock::Clock for Hand {
    fn monotonic(&self) -> sift_scheduler::clock::Monotonic {
        let at = self.0.lock().expect("clock").as_nanos();
        sift_scheduler::clock::Monotonic(u64::try_from(at).expect("fits"))
    }
    fn wall_millis(&self) -> u64 {
        u64::try_from(self.0.lock().expect("clock").as_millis()).expect("fits")
    }
}

impl Hand {
    fn advance(&self, by: Duration) {
        *self.0.lock().expect("clock") += by;
    }
}

/// An application whose clock the test holds, at the start of a wheel bucket, with D-134's
/// delay on and drawing `delay`.
fn delaying(delay: Duration) -> (App, Hand) {
    let hand = Hand(Arc::new(std::sync::Mutex::new(L31_WHEEL_SLACK * 200_000)));
    let mut app = App::with_clock(Box::new(hand.clone()));
    app.set_window_present(true);
    app.build_filter_engine();
    app.image_delay_for_test = Some(delay);
    (app, hand)
}

/// Whether anything waits on the wheel to let a document's images go.
fn release_armed(app: &App) -> bool {
    !app.image_releases.is_empty()
}

const OTHER: &str = "https://cdn.test/other.png";

#[test]
fn no_image_leaves_before_the_delay_ends_and_none_is_refused_for_it() {
    let (mut app, hand) = delaying(Duration::from_secs(12));
    let host = Host::default();
    let token = allowed(&mut app, &[PICTURE, OTHER]);
    let loads = [
        fetch(&mut app, &token, 0, &host),
        fetch(&mut app, &token, 1, &host),
    ];
    assert_eq!(app.image_releases.len(), 1, "one draw for the document");

    // Short of the bucket the draw landed in, the wheel has nothing to let go.
    hand.advance(Duration::from_secs(12));
    app.begin_fire();
    assert!(release_armed(&app));
    assert!(loads.iter().all(|l| !l.is_finished()));
    assert_eq!(host.asked(), 0, "an image left early");

    hand.advance(L31_WHEEL_SLACK);
    app.begin_fire();
    assert!(!release_armed(&app));
    for load in loads {
        assert_eq!(load.join().expect("thread").expect("whole"), picture());
    }
    assert_eq!(host.asked(), 2);

    // Released once, released for good: a later request in the same document does not wait.
    let grant = app.grant_resource(&address(&token, 0)).expect("allowed");
    assert!(!grant.is_held());
}

/// The load's own time starts at release. The delay here is longer than a deadline counted from
/// the request would allow, and the image still arrives.
#[test]
fn the_deadline_runs_from_the_release_rather_than_the_request() {
    let (mut app, hand) = delaying(Duration::from_secs(1));
    let host = Host::default();
    let token = allowed(&mut app, &[PICTURE]);
    let grant = app.grant_resource(&address(&token, 0)).expect("allowed");
    let allowed_time = Duration::from_millis(200);
    let mut serving = host.clone();
    let load = std::thread::spawn(move || {
        let begun = Instant::now();
        let mut stream = sift_broker::stream::open(grant, &mut serving, allowed_time)?;
        Ok::<_, Answer>((begun.elapsed(), drain(&mut stream)?))
    });
    // Held past the whole of its allowed time, on the real clock the deadline is read from.
    let held = Instant::now();
    while held.elapsed() < allowed_time * 2 {
        assert!(!load.is_finished(), "answered while held");
        std::thread::yield_now();
    }
    hand.advance(L31_WHEEL_SLACK * 2);
    app.begin_fire();
    let (waited, bytes) = load.join().expect("thread").expect("not unavailable");
    assert!(waited > allowed_time);
    assert_eq!(bytes, picture());
}

#[test]
fn a_document_torn_down_while_held_sends_nothing_and_leaves_no_timer() {
    let (mut app, hand) = delaying(Duration::from_secs(20));
    let host = Host::default();
    let token = allowed(&mut app, &[PICTURE, OTHER]);
    let loads = [
        fetch(&mut app, &token, 0, &host),
        fetch(&mut app, &token, 1, &host),
    ];
    let armed = app.wheel.armed();
    assert!(app.close_document(&token));
    for load in loads {
        assert_eq!(
            load.join().expect("thread").unwrap_err(),
            Answer::Unavailable(Unavailable::Revoked)
        );
    }
    assert!(!release_armed(&app));
    assert_eq!(app.wheel.armed(), armed - 1, "nothing wakes for it");
    hand.advance(Duration::from_secs(60));
    app.begin_fire();
    assert_eq!(host.asked(), 0);
}

#[test]
fn nothing_is_held_or_armed_with_the_setting_off() {
    let mut app = App::new();
    app.set_window_present(true);
    app.build_filter_engine();
    let token = allowed(&mut app, &[PICTURE]);
    let grant = app.grant_resource(&address(&token, 0)).expect("allowed");
    assert!(!grant.is_held());
    assert!(!release_armed(&app));
    // Turned on now, it is the next document's business: this one has been decided.
    app.image_delay_for_test = Some(Duration::from_secs(30));
    let grant = app.grant_resource(&address(&token, 0)).expect("allowed");
    assert!(!grant.is_held());
}

/// D-52 with D-133 and D-134: the body view reports the document rendered once every request
/// it made was answered, so the dwell begins there — after the shared fetch, and after the
/// held one — and runs its whole length from then.
#[test]
fn the_dwell_starts_once_shared_and_held_images_are_answered() {
    use crate::attention::Signal;
    let (mut app, hand) = delaying(Duration::from_secs(12));
    app.add_account("mail", "rich").expect("add");
    let message = LocalId::from_u128(7);
    crate::insert_message(app.account("mail").expect("open"), message, "unread", 1_000)
        .expect("insert");
    let unread = |app: &App| matches!(app.message_row(message), Ok(Some(row)) if row.unread);

    // Another message has already fetched one of the two addresses, so it is shared.
    let host = Host::default();
    let earlier = allowed(&mut app, &[PICTURE]);
    let first = fetch(&mut app, &earlier, 0, &host);
    hand.advance(Duration::from_secs(12) + L31_WHEEL_SLACK);
    app.begin_fire();
    first.join().expect("thread").expect("whole");

    let token = allowed(&mut app, &[PICTURE, OTHER]);
    let loads = [
        fetch(&mut app, &token, 0, &host),
        fetch(&mut app, &token, 1, &host),
    ];
    // Far past a dwell, with nothing answered: the view has not finished, so nothing counts.
    hand.advance(Duration::from_secs(11));
    app.begin_fire();
    assert!(loads.iter().all(|l| !l.is_finished()));
    assert!(unread(&app));

    hand.advance(Duration::from_secs(1) + L31_WHEEL_SLACK);
    app.begin_fire();
    for load in loads {
        load.join().expect("thread").expect("whole");
    }
    assert_eq!(host.asked(), 2, "one of the two was shared");

    app.reader_attention(message, Signal::Rendered);
    let dwell = sift_foundation::limits::L21_READ_DWELL;
    hand.advance(dwell / 2);
    app.begin_fire();
    assert!(
        unread(&app),
        "the time spent held is not time spent reading"
    );
    hand.advance(dwell / 2 + L31_WHEEL_SLACK);
    app.begin_fire();
    assert!(!unread(&app));
}

/// What the reader is told: the longest wait, and only where something will be waited for.
#[test]
fn the_reader_is_told_the_longest_hold_only_where_something_is_held() {
    let mut app = App::new();
    app.set_window_present(true);
    app.build_filter_engine();
    app.add_replayed_account("mail").expect("added");
    app.sync("mail", 5).expect("sync");
    let listed = crate::list_messages(app.account("mail").expect("open")).expect("list");
    app.image_delay_for_test = Some(Duration::from_secs(3));
    let id = listed
        .iter()
        .map(|(m, _)| *m)
        .find(|m| {
            app.open_document(*m, false, false)
                .is_ok_and(|d| d.fetching_positions > 0)
        })
        .expect("a message with remote content");
    let refused = app.open_document(id, false, false).expect("opened");
    assert_eq!(refused.blocked, refused.fetching_positions);
    assert_eq!(refused.images_held, None, "nothing will be fetched");
    app.allow_remote_content_once(id);
    let accepted = app.open_document(id, false, false).expect("opened");
    assert_eq!(accepted.images_held, Some(Duration::from_secs(35)));
    app.image_delay_for_test = None;
    let off = app.open_document(id, false, false).expect("opened");
    assert_eq!(off.images_held, None);
}

#[test]
fn pressure_and_the_last_window_closing_release_the_shared_images() {
    use sift_governor::Pressure;
    let mut app = App::new();
    app.set_window_present(true);
    app.build_filter_engine();
    let mut host = Host::default();
    let token = allowed(&mut app, &[PICTURE]);
    assert_eq!(load(&mut app, &token, &mut host), picture());
    assert_eq!(load(&mut app, &token, &mut host), picture());
    assert_eq!(host.asked(), 1);
    let held = app.shared_images_report();
    assert!(held.live_bytes > 0 && held.within_budget(), "{held:?}");
    assert_eq!(app.declared_caches().total_declared(), held.live_bytes);

    app.memory_pressure(Pressure::Warning);
    let shed = app.shared_images_report();
    assert_eq!((shed.live_bytes, shed.entries), (0, 0));
    assert_eq!(shed.evictions, 1);

    let mut app = App::new();
    app.set_window_present(true);
    app.build_filter_engine();
    let token = allowed(&mut app, &[PICTURE]);
    load(&mut app, &token, &mut host);
    app.set_window_present(false);
    assert_eq!(app.shared_images_report().live_bytes, 0);
}
