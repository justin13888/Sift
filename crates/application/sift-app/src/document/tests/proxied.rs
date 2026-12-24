//! D-135 through the application: what the setting and the saved login do to an allowed fetch.
//!
//! The proxy is the far end of a socket pair a dialler hands out, because a listening socket is
//! forbidden even here (NFR-24).

use super::fetches::{address, allowed};
use super::*;
use crate::Credentials;
use crate::document::proxied::{IMAGE_PROXY, Network};
use crate::tests::Keys;
use sift_broker::broker::ProxyFault;
use sift_credentials::store::{CredentialStore, Item, StoreError};
use sift_foundation::identity::AccountId;
use std::io::{Read as _, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

const IMAGE: &str = "https://images.example.com/a.png";
const PROXY: &str = "http://127.0.0.1:3128";
const USER: &str = "someone-in-particular";
const PASSWORD: &str = "correct-horse-battery";
/// [`USER`] and [`PASSWORD`], as Basic authentication writes them.
const BASIC: &str = "Basic c29tZW9uZS1pbi1wYXJ0aWN1bGFyOmNvcnJlY3QtaG9yc2UtYmF0dGVyeQ==";

/// A network whose every address answers as an HTTP proxy that opens the tunnel and then hangs
/// up — or, `down`, whose every address refuses.
struct Net {
    down: bool,
    asked: Mutex<Vec<String>>,
    dialled: Mutex<Vec<String>>,
    heard: Mutex<std::sync::mpsc::Sender<Vec<u8>>>,
}

impl Net {
    fn new(down: bool) -> (Arc<Self>, Receiver<Vec<u8>>) {
        let (heard, hearing) = channel();
        let net = Self {
            down,
            asked: Mutex::default(),
            dialled: Mutex::default(),
            heard: Mutex::new(heard),
        };
        (Arc::new(net), hearing)
    }

    fn dialled(&self) -> Vec<String> {
        self.dialled.lock().expect("dialled").clone()
    }

    fn untouched(&self) -> bool {
        self.dialled().is_empty() && self.asked.lock().expect("asked").is_empty()
    }
}

impl sift_http::resolve::Resolve for Net {
    fn resolve(&self, host: &str, port: u16) -> std::io::Result<Vec<SocketAddr>> {
        self.asked.lock().expect("asked").push(host.to_owned());
        let ip = host.parse().unwrap_or([93, 184, 216, 34].into());
        Ok(vec![SocketAddr::new(ip, port)])
    }
}

impl sift_http::proxy::Dial for Net {
    fn dial(&self, address: &SocketAddr) -> std::io::Result<TcpStream> {
        self.dialled
            .lock()
            .expect("dialled")
            .push(address.to_string());
        if self.down {
            return Err(std::io::ErrorKind::ConnectionRefused.into());
        }
        let (near, mut far) = UnixStream::pair()?;
        let heard = self.heard.lock().expect("heard").clone();
        std::thread::spawn(move || {
            let mut seen = Vec::new();
            let mut byte = [0u8; 1];
            while !seen.ends_with(b"\r\n\r\n") && far.read(&mut byte).is_ok_and(|n| n == 1) {
                seen.push(byte[0]);
                // TLS, so nobody took this for a proxy. Hung up on, or the test waits it out.
                if seen[0] == 0x16 {
                    return;
                }
            }
            let _ = far.write_all(b"HTTP/1.1 200 OK\r\n\r\n");
            let _ = heard.send(seen);
        });
        Ok(TcpStream::from(OwnedFd::from(near)))
    }
}

struct Root(PathBuf);

impl Root {
    fn new(name: &str) -> Self {
        Self(std::env::temp_dir().join(format!("sift-proxied-{name}-{}", std::process::id())))
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// An application over a container of its own, a window open, dialling only `net`.
fn over(root: &Root, net: &Arc<Net>, keys: &Arc<Keys>) -> App {
    let mut app = App::new();
    app.credentials = Credentials(keys.clone());
    app.open_container(&root.0).expect("container");
    app.set_window_present(true);
    app.build_filter_engine();
    app.image_network = Network {
        dial: net.clone(),
        resolve: net.clone(),
    };
    app
}

/// Ask for a position the way the body view does, to the end.
fn load(app: &mut App, token: &str, position: usize) -> Answer {
    let grant = app
        .grant_resource(&address(token, position))
        .expect("allowed");
    fetch_resource(grant, app.image_route()).expect_err("nothing here ever serves an image")
}

#[test]
fn with_a_proxy_set_an_image_is_asked_of_the_proxy_alone() {
    let root = Root::new("alone");
    let (net, hearing) = Net::new(false);
    let mut app = over(&root, &net, &Arc::default());
    app.set_setting(IMAGE_PROXY, PROXY).expect("set");
    let token = allowed(&mut app, &[IMAGE]);

    // The tunnel opens and nothing lies beyond it, which is the image's server failing.
    assert_eq!(
        load(&mut app, &token, 0),
        Answer::Unavailable(Unavailable::NotFetchable)
    );
    assert_eq!(net.dialled(), ["127.0.0.1:3128"]);
    assert_eq!(*net.asked.lock().expect("asked"), ["127.0.0.1"]);
    assert_eq!(
        String::from_utf8(hearing.recv().expect("heard")).expect("text"),
        "CONNECT images.example.com:443 HTTP/1.1\r\nhost: images.example.com:443\r\n\r\n",
        "nothing but the host asked for"
    );
    assert!(
        app.undelivered_images(&token).is_empty(),
        "the proxy worked"
    );

    // Cleared, the next image goes direct.
    app.set_setting(IMAGE_PROXY, "").expect("cleared");
    load(&mut app, &token, 0);
    assert_eq!(net.dialled()[1..], ["93.184.216.34:443"]);
}

/// The way out is chosen when the fetch leaves, not when it was granted: D-134 can hold it for
/// longer than it takes to set a proxy.
#[test]
fn an_image_held_before_the_proxy_was_set_goes_through_it() {
    for down in [false, true] {
        let root = Root::new(if down { "held-down" } else { "held" });
        let (net, _hearing) = Net::new(down);
        let mut app = over(&root, &net, &Arc::default());
        app.image_delay_for_test = Some(std::time::Duration::from_secs(30));
        let token = allowed(&mut app, &[IMAGE]);
        let grant = app.grant_resource(&address(&token, 0)).expect("allowed");
        assert!(grant.is_held());
        let route = app.image_route();
        let load = std::thread::spawn(move || fetch_resource(grant, route).err());

        app.set_setting(IMAGE_PROXY, PROXY).expect("set");
        assert!(net.untouched(), "it left while it was held");
        assert!(app.resources.release(&token));
        load.join().expect("thread").expect("nothing is served");
        assert_eq!(net.dialled(), ["127.0.0.1:3128"], "it went direct");
        assert_eq!(app.undelivered_images(&token).len(), usize::from(down));
    }
}

#[test]
fn a_proxy_that_is_down_is_never_gone_round_and_the_reader_is_told() {
    let root = Root::new("down");
    let (net, _hearing) = Net::new(true);
    let mut app = over(&root, &net, &Arc::default());
    app.set_setting(IMAGE_PROXY, PROXY).expect("set");
    let token = allowed(&mut app, &["https://other.example.com/b.png", IMAGE]);

    assert_eq!(
        load(&mut app, &token, 1),
        Answer::Unavailable(Unavailable::Proxy(ProxyFault::Unreachable))
    );
    assert_eq!(
        net.dialled(),
        ["127.0.0.1:3128"],
        "a direct connection was attempted"
    );
    let told = app.undelivered_images(&token);
    assert_eq!(told.len(), 1);
    assert_eq!(told[0].0, 1, "named by its own position");
    assert!(told[0].1.contains("could not be reached"), "{}", told[0].1);

    // Gone with the document.
    app.close_document(&token);
    assert!(app.undelivered_images(&token).is_empty());
}

#[test]
fn what_a_message_may_not_name_stays_refused_behind_a_loopback_proxy() {
    let root = Root::new("refused");
    let (net, _hearing) = Net::new(false);
    let mut app = over(&root, &net, &Arc::default());
    app.set_setting(IMAGE_PROXY, "socks5://127.0.0.1:1080")
        .expect("set");
    let named = [
        "https://127.0.0.1/a.png",
        "https://192.168.1.1/a.png",
        "https://[::1]/a.png",
        "https://localhost/a.png",
        "https://printer.local/a.png",
        "https://router.internal/a.png",
        "https://images.example.com:1080/a.png",
        "https://someone@images.example.com/a.png",
    ];
    let token = allowed(&mut app, &named);
    for (position, url) in named.iter().enumerate() {
        assert_eq!(
            load(&mut app, &token, position),
            Answer::Unavailable(Unavailable::NotFetchable),
            "{url}"
        );
    }
    assert!(net.untouched(), "the proxy was asked for one of them");
}

#[test]
fn a_login_goes_to_the_proxy_it_was_saved_for_and_to_no_other() {
    let root = Root::new("login");
    let (net, hearing) = Net::new(false);
    let mut app = over(&root, &net, &Arc::default());
    assert!(
        App::set_image_proxy_login_held(&mut app, USER, PASSWORD).is_err(),
        "saved for no proxy at all"
    );
    app.set_setting(IMAGE_PROXY, PROXY).expect("set");
    App::set_image_proxy_login_held(&mut app, USER, PASSWORD).expect("saved");
    let token = allowed(&mut app, &[IMAGE]);
    let heard = |app: &mut App| {
        load(app, &token, 0);
        String::from_utf8(hearing.recv().expect("heard")).expect("text")
    };
    assert!(heard(&mut app).contains(BASIC));

    app.set_setting(IMAGE_PROXY, "http://127.0.0.2:3128")
        .expect("set");
    assert!(!heard(&mut app).contains("proxy-authorization"));

    app.set_setting(IMAGE_PROXY, PROXY).expect("set");
    assert!(heard(&mut app).contains(BASIC));
    App::set_image_proxy_login_held(&mut app, "", "").expect("removed");
    assert!(!heard(&mut app).contains("proxy-authorization"));
}

/// Every file under `root`, read whole.
fn files(root: &Path, into: &mut Vec<(PathBuf, Vec<u8>)>) {
    for entry in std::fs::read_dir(root).expect("a directory").flatten() {
        let path = entry.path();
        if path.is_dir() {
            files(&path, into);
        } else {
            let bytes = std::fs::read(&path).expect("a file");
            into.push((path, bytes));
        }
    }
}

#[test]
fn a_login_is_in_the_credential_store_and_in_nothing_else_sift_keeps() {
    let root = Root::new("kept");
    let (net, _hearing) = Net::new(true);
    let keys = Arc::new(Keys::default());
    let mut app = over(&root, &net, &keys);
    app.open_diagnostic_log(true).expect("log");
    // A login typed into the address is refused before anything records it.
    assert!(
        app.set_setting(
            IMAGE_PROXY,
            &format!("http://{USER}:{PASSWORD}@127.0.0.1:3128")
        )
        .is_err()
    );
    app.set_setting(IMAGE_PROXY, PROXY).expect("set");
    App::set_image_proxy_login_held(&mut app, USER, PASSWORD).expect("saved");
    let token = allowed(&mut app, &[IMAGE]);
    let answer = load(&mut app, &token, 0);

    let kept = keys
        .read(crate::container::INSTALLATION, Item::ImageProxyLogin)
        .expect("in the store");
    assert!(kept.contains(USER) && kept.contains(PASSWORD));

    // The registry is sealed, so its settings are read through it as well as its files.
    for setting in crate::settings::SETTINGS {
        let held = app.setting(setting.key).expect("a setting").as_text();
        assert!(!held.contains(USER) && !held.contains(PASSWORD), "{held}");
    }
    // What a log line or a crash report could be written from.
    let shown = format!("{answer:?} {:?} {app:?}", app.image_route());
    assert!(!shown.contains(USER) && !shown.contains(PASSWORD));
    drop(app);
    let mut on_disk = Vec::new();
    files(&root.0, &mut on_disk);
    assert!(on_disk.len() > 1, "a registry and a log, at the least");
    for (path, bytes) in on_disk {
        for secret in [USER, PASSWORD, &BASIC[6..]] {
            assert!(
                !bytes.windows(secret.len()).any(|w| w == secret.as_bytes()),
                "{} holds the login",
                path.display()
            );
        }
    }
}

/// A store that answers for the installation's secret and is locked for everything else.
struct LockedStore(Arc<Keys>);

impl CredentialStore for LockedStore {
    fn write(&self, account: AccountId, item: Item, secret: &str) -> Result<(), StoreError> {
        self.0.write(account, item, secret)
    }
    fn read(&self, account: AccountId, item: Item) -> Result<String, StoreError> {
        if item == Item::ImageProxyLogin {
            return Err(StoreError::Unavailable("locked".to_owned()));
        }
        self.0.read(account, item)
    }
    fn delete(&self, account: AccountId, item: Item) -> Result<(), StoreError> {
        self.0.delete(account, item)
    }
}

#[test]
fn a_login_that_cannot_be_read_stops_the_fetch_rather_than_going_without() {
    let root = Root::new("locked");
    let (net, _hearing) = Net::new(false);
    let mut app = over(&root, &net, &Arc::default());
    app.set_setting(IMAGE_PROXY, PROXY).expect("set");
    app.credentials = Credentials(Arc::new(LockedStore(Arc::default())));
    let token = allowed(&mut app, &[IMAGE]);
    assert_eq!(
        load(&mut app, &token, 0),
        Answer::Unavailable(Unavailable::Proxy(ProxyFault::Unreadable))
    );
    assert!(net.untouched());
}

#[test]
fn an_address_no_proxy_could_have_is_refused_when_it_is_set() {
    let root = Root::new("admit");
    let (net, _hearing) = Net::new(false);
    let mut app = over(&root, &net, &Arc::default());
    assert_eq!(
        app.setting(IMAGE_PROXY),
        Ok(crate::settings::Value::Text(String::new())),
        "no proxy is the default"
    );
    for wrong in [
        "proxy.example",
        "ftp://proxy.example:21",
        "socks5://proxy.example",
    ] {
        assert!(app.set_setting(IMAGE_PROXY, wrong).is_err(), "{wrong}");
    }
}

/// Mail, sign-in and token traffic never take the proxy, and the reason is structural: the one
/// call that can is made in one place. `sift-http`'s own tests show that every other request a
/// transport makes goes to its own host.
#[test]
fn nothing_but_a_messages_images_can_reach_the_proxy() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the crates directory");
    let mut sources = Vec::new();
    files(crates, &mut sources);
    let callers: Vec<String> = sources
        .iter()
        .filter(|(path, _)| path.extension().is_some_and(|e| e == "rs"))
        .filter(|(path, _)| !path.components().any(|c| c.as_os_str() == "sift-http"))
        .filter(|(path, _)| {
            path.file_name() != Path::new(file!()).file_name()
                || !path.components().any(|c| c.as_os_str() == "tests")
        })
        .filter(|(_, text)| {
            let text = String::from_utf8_lossy(text);
            text.contains("get_streaming_through") || text.contains("Proxy::parse")
        })
        .map(|(path, _)| {
            path.strip_prefix(crates)
                .unwrap_or(path)
                .display()
                .to_string()
        })
        .collect();
    assert_eq!(callers, ["application/sift-app/src/document/proxied.rs"]);
}
