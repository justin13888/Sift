//! D-135 — a message's images fetched through the proxy the person set, or not at all.
//!
//! The address is an installation setting and the login is a credential item under the
//! installation's own identity. Neither is ever handed to a shell to use: this is where a fetch
//! is routed, and it is the only code that names a proxy.
//!
//! **Fail closed, everywhere.** A setting that cannot be read, an address that cannot be
//! understood and a login that cannot be fetched from the credential store each end the fetch
//! as *unavailable*. The person asked for the proxy so that an image host would not see their
//! address, and a direct fetch is the one mistake that cannot be taken back.

use sift_broker::broker::{ProxyFault, Unavailable};
use sift_credentials::store::{CredentialStore as _, Item, StoreError};
use sift_foundation::shell_loop::assert_off;
use sift_http::proxy::{Dial, Failure, Fault, Login, Proxy};
use sift_http::resolve::Resolve;
use sift_http::{Https, Streamed};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::fetch::{fetched_target, remote_headers};
use crate::container::INSTALLATION;
use crate::{App, Credentials, Locked};

/// The setting D-101 gives the proxy's address: empty for none.
pub const IMAGE_PROXY: &str = "network.image-proxy";

/// Which way granted fetches leave the machine. Taken with the grant and **read when the fetch
/// leaves**: a grant can wait out D-134's delay and L-29's queue, and a proxy set meanwhile is
/// in force for it.
///
/// Opaque: a caller can neither read a proxy out of it nor make one.
#[derive(Debug, Clone)]
pub struct ImageRoute {
    current: CurrentRoute,
    network: Network,
}

/// The route as the setting last had it, shared by the application and every grant it handed
/// out, so that a fetch reads it with nothing of the application's held.
#[derive(Debug, Clone, Default)]
pub(crate) struct CurrentRoute(Arc<Mutex<Route>>);

impl CurrentRoute {
    /// The route, whether or not a holder panicked: it is replaced whole, so it is never half
    /// written.
    fn lock(&self) -> MutexGuard<'_, Route> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Debug, Clone, Default)]
enum Route {
    /// No proxy is set.
    #[default]
    Direct,
    /// The proxy, and the store its login is read from when the fetch is made — off the
    /// session, because the store has a latency of its own.
    Through(Proxy, Credentials),
    /// One is set and cannot be read. Nothing leaves.
    Closed,
}

/// What a fetch dials and resolves with: the platform's, everywhere but this crate's own unit
/// tests, which can reach no network and may not listen on one (NFR-24).
#[derive(Clone)]
pub(crate) struct Network {
    pub(crate) dial: Arc<dyn Dial>,
    pub(crate) resolve: Arc<dyn Resolve>,
}

impl Default for Network {
    fn default() -> Self {
        Self {
            dial: Arc::new(sift_http::proxy::System),
            resolve: Arc::new(sift_http::resolve::System),
        }
    }
}

impl core::fmt::Debug for Network {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Network")
    }
}

impl App {
    /// Which way a fetch granted now leaves, for [`super::fetch_resource`].
    #[must_use]
    pub fn image_route(&self) -> ImageRoute {
        self.reroute_images();
        ImageRoute {
            current: self.current_image_route.clone(),
            network: self.image_network.clone(),
        }
    }

    /// Read the setting again, for the fetches already granted that have not left. Called
    /// wherever it is written.
    pub(crate) fn reroute_images(&self) {
        *self.current_image_route.lock() = self.route();
    }

    /// The registry is read directly rather than through [`App::setting`], which answers the
    /// default for a value it could not read — and the default is no proxy.
    fn route(&self) -> Route {
        match self.container.as_ref().map(|c| c.setting(IMAGE_PROXY)) {
            None | Some(Ok(None)) => Route::Direct,
            Some(Ok(Some(text))) if text.trim().is_empty() => Route::Direct,
            Some(Ok(Some(text))) => match Proxy::parse(&text) {
                Ok(proxy) => Route::Through(proxy, self.credentials.clone()),
                Err(_) => Route::Closed,
            },
            Some(Err(_)) => Route::Closed,
        }
    }

    /// Save the login for the proxy now set, or — both empty — remove the one saved.
    ///
    /// **Written for that one address.** The item names the proxy it belongs to, so a person who
    /// later sets a different proxy does not send it the last one's password.
    ///
    /// # Errors
    /// No proxy is set, the login is one no proxy could be sent, there is no container, or the
    /// credential store refused.
    ///
    /// # Panics
    /// In a debug build, on the shell's loop (#262).
    pub fn set_image_proxy_login_held<L: Locked + ?Sized>(
        lock: &mut L,
        user: &str,
        password: &str,
    ) -> Result<(), String> {
        assert_off("a credential store write");
        let (route, store) = lock
            .with(|app| {
                app.container
                    .is_some()
                    .then(|| (app.route(), app.credentials.clone()))
            })
            .flatten()
            .ok_or("no container is open")?;
        if user.is_empty() && password.is_empty() {
            return store
                .delete(INSTALLATION, Item::ImageProxyLogin)
                .map_err(|e| e.to_string());
        }
        let Route::Through(proxy, _) = route else {
            return Err("no proxy is set for the login to belong to".to_owned());
        };
        let login = Login::new(user, password)?;
        store
            .write(
                INSTALLATION,
                Item::ImageProxyLogin,
                &format!("{proxy}\n{}\n{}", login.user(), login.password()),
            )
            .map_err(|e| e.to_string())
    }

    /// The images of an open document that were allowed and that the proxy did not deliver, by
    /// position, each with why in the reader's words.
    #[must_use]
    pub fn undelivered_images(&self, token: &str) -> Vec<(usize, &'static str)> {
        self.resources
            .undelivered(token)
            .into_iter()
            .map(|(position, fault)| (position, words(fault)))
            .collect()
    }
}

/// Why, as the disclosure says it. Each names where to put it right, because each is the
/// person's own setting rather than the sender's doing.
const fn words(fault: ProxyFault) -> &'static str {
    match fault {
        ProxyFault::Unreachable => {
            "the image proxy set in Network settings could not be reached, and Sift never loads an image without it"
        }
        ProxyFault::Login => {
            "the image proxy set in Network settings did not accept the login saved for it"
        }
        ProxyFault::Refused => "the image proxy set in Network settings refused to load it",
        ProxyFault::Unreadable => {
            "the image proxy set in Network settings, or its login, could not be read"
        }
    }
}

/// The login saved for `proxy`, or `None` where there is none or it belongs to another proxy.
fn saved_login(credentials: &Credentials, proxy: &Proxy) -> Result<Option<Login>, ProxyFault> {
    let text = match credentials.read(INSTALLATION, Item::ImageProxyLogin) {
        Ok(text) => text,
        Err(StoreError::NotFound) => return Ok(None),
        Err(StoreError::Unavailable(_)) => return Err(ProxyFault::Unreadable),
    };
    let mut parts = text.splitn(3, '\n');
    let (Some(address), Some(user), Some(password)) = (parts.next(), parts.next(), parts.next())
    else {
        return Err(ProxyFault::Unreadable);
    };
    if address != proxy.to_string() {
        return Ok(None);
    }
    Login::new(user, password)
        .map(Some)
        .map_err(|_| ProxyFault::Unreadable)
}

impl ImageRoute {
    /// Ask for one image, this way and no other.
    ///
    /// The address is judged first and the same way whatever the route: a literal, a local name
    /// or another port in a *message* is refused before a proxy is thought of, even where the
    /// proxy itself is on this machine.
    pub(super) fn ask(&self, url: &str) -> Result<Streamed, Unavailable> {
        let (host, target) = fetched_target(url).ok_or(Unavailable::NotFetchable)?;
        let mut https = Https::to(&host)
            .map_err(|_| Unavailable::NotFetchable)?
            .over(self.network.dial.clone(), self.network.resolve.clone());
        // Now, and not when the request was granted. Copied out, so a slow login or connection
        // holds up nobody who is setting a proxy.
        let route = self.current.lock().clone();
        match &route {
            Route::Direct => https
                .get_streaming(&target, &remote_headers())
                .map_err(|_| Unavailable::NotFetchable),
            Route::Closed => Err(Unavailable::Proxy(ProxyFault::Unreadable)),
            Route::Through(proxy, credentials) => {
                let login = saved_login(credentials, proxy).map_err(Unavailable::Proxy)?;
                https
                    .get_streaming_through(proxy, login.as_ref(), &target, &remote_headers())
                    .map_err(|failure| match failure {
                        Failure::Proxy(Fault::Unreachable) => {
                            Unavailable::Proxy(ProxyFault::Unreachable)
                        }
                        Failure::Proxy(Fault::Login) => Unavailable::Proxy(ProxyFault::Login),
                        Failure::Proxy(Fault::Refused) => Unavailable::Proxy(ProxyFault::Refused),
                        Failure::Target(_) => Unavailable::NotFetchable,
                    })
            }
        }
    }
}

/// Refuse an address no fetch could use, at the moment it is set. Empty is no proxy.
///
/// # Errors
/// What is wrong with it, in words a settings surface can show.
pub(crate) fn admit(text: &str) -> Result<(), String> {
    if text.trim().is_empty() {
        return Ok(());
    }
    Proxy::parse(text).map(|_| ()).map_err(str::to_owned)
}
