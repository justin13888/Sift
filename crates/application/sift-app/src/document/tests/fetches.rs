//! What an allowed fetch waits for, shares and leaves behind, through the application.

use super::*;
use sift_block::origin::{Authentication, Origin};
use sift_broker::broker::Position;
use sift_broker::stream::{Fetch, LOAD_DEADLINE, Source, Stream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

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
    let grant = app.grant_resource(&address(token, 0)).expect("allowed");
    let mut stream =
        sift_broker::stream::open(grant, host, Instant::now() + LOAD_DEADLINE).expect("a picture");
    drain(&mut stream).expect("whole")
}

#[test]
fn pressure_and_the_last_window_closing_release_the_shared_images() {
    use sift_governor::Pressure;
    let mut app = App::new();
    app.set_window_present(true);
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
    let token = allowed(&mut app, &[PICTURE]);
    load(&mut app, &token, &mut host);
    app.set_window_present(false);
    assert_eq!(app.shared_images_report().live_bytes, 0);
}
