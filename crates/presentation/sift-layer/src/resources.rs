//! D-28's resource loads: the broker's answer for one address, and the stream behind it.

use sift_app::document::ResourceStream;
use sift_app::document::proxied::ImageRoute;
use sift_broker::broker::{Answer, Grant};

use crate::Failed;
use crate::layer::Layer;
use crate::post::hasten_timer;

/// The broker's answer, as the engine's scheme handler acts on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceAnswer {
    /// There are bytes to load.
    Bytes,
    /// Policy refused it. Drawn as withheld.
    Blocked,
    /// Nothing refused it and there is nothing to load.
    Unavailable,
}

impl ResourceAnswer {
    const fn of(answer: &Answer) -> Self {
        match answer {
            Answer::Bytes { .. } => Self::Bytes,
            Answer::Blocked(_) => Self::Blocked,
            Answer::Unavailable(_) => Self::Unavailable,
        }
    }
}

/// How many loads one document may have out at once — L-29. The shell's pool is this wide.
#[must_use]
pub fn resource_concurrency() -> u32 {
    u32::try_from(sift_foundation::limits::L29_DOC_CONCURRENCY).unwrap_or(u32::MAX)
}

/// One granted load, between the grant and the last byte.
///
/// **It holds nothing of the layer**, so it may be begun, read and dropped on any thread, and
/// dropping it is how a load is abandoned — which frees its connection and its place under
/// L-29.
#[derive(Debug)]
pub struct ResourceLoad(pub(crate) Fetching);

#[derive(Debug)]
pub(crate) enum Fetching {
    /// Decided and granted, with where to read which way it leaves when it does (D-135);
    /// nothing is on the wire yet.
    Granted(Grant, ImageRoute),
    Open(Box<ResourceStream>),
    Finished,
}

impl ResourceLoad {
    /// Connect, and answer the media type the content was sniffed as. **Blocking**, D-134's
    /// delay included, so never on the shell's loop (#262).
    ///
    /// # Errors
    /// The load was already begun, or the far side refused or could not be reached.
    ///
    /// # Panics
    /// In a debug build, on the shell's loop.
    pub fn begin(&mut self) -> Result<&'static str, Failed> {
        sift_foundation::shell_loop::assert_off("ResourceLoad::begin");
        let Fetching::Granted(grant, route) = core::mem::replace(&mut self.0, Fetching::Finished)
        else {
            return Err(Failed);
        };
        let open = sift_app::document::fetch_resource(grant, route).map_err(|_| Failed)?;
        let mime = open.format().mime();
        self.0 = Fetching::Open(Box::new(open));
        Ok(mime)
    }

    /// Read into `buf`, and answer how many bytes; zero is the end. **Blocking**, as
    /// [`ResourceLoad::begin`] is.
    ///
    /// # Errors
    /// The load was not begun or has ended, `buf` is empty, or the stream failed or was
    /// revoked.
    ///
    /// # Panics
    /// In a debug build, on the shell's loop.
    pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, Failed> {
        sift_foundation::shell_loop::assert_off("ResourceLoad::read");
        if buf.is_empty() {
            return Err(Failed);
        }
        let Fetching::Open(open) = &mut self.0 else {
            return Err(Failed);
        };
        let read = open.read(buf).map_err(|_| Failed);
        if matches!(read, Ok(0) | Err(_)) {
            // Ended: the connection and the slot go now, not when the load is dropped.
            self.0 = Fetching::Finished;
        }
        read
    }
}

impl Layer {
    /// What the broker says of an address, loading nothing.
    ///
    /// # Errors
    /// The session is poisoned.
    pub fn resolve_resource(&self, address: &str) -> Result<ResourceAnswer, Failed> {
        let answer = self.locked()?.app_mut().resolve_resource(address, None);
        Ok(ResourceAnswer::of(&answer))
    }

    /// Ask the broker to load an address: a load to begin on another thread, or its refusal.
    ///
    /// # Errors
    /// The session is poisoned.
    pub fn open_resource(
        &self,
        address: &str,
    ) -> Result<Result<ResourceLoad, ResourceAnswer>, Failed> {
        let granted = {
            let mut session = self.locked()?;
            let app = session.app_mut();
            app.grant_resource(address)
                .map(|grant| (grant, app.image_route()))
        };
        Ok(match granted {
            Ok((grant, route)) => {
                if grant.is_held() {
                    // D-134: the end of the delay may be sooner than the next poll.
                    hasten_timer(self);
                }
                Ok(ResourceLoad(Fetching::Granted(grant, route)))
            }
            Err(refused) => Err(ResourceAnswer::of(&refused)),
        })
    }
}
