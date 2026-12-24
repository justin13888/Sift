//! D-134 — the delay before a message's images are asked for.
//!
//! Off unless [`IMAGE_DELAY`] is set. Where it is, a document's first allowed request draws one
//! number between nothing and [`L49_IMAGE_DELAY`], and every fetch the document makes waits for
//! the same moment. One draw rather than one per image, because images leaving a message at
//! independent moments still tell the host when the first of them was asked for.
//!
//! **The timer is the wheel's**, a one-shot [`Work::ImageRelease`]. It fires late by up to L-31
//! and never early. The broker holds the fetches and lets them go at [`HELD_AT_MOST`] whatever
//! the wheel is doing, so what the reader is told is true behind a long sync too.

use core::time::Duration;
use sift_foundation::limits::{L31_WHEEL_SLACK, L49_IMAGE_DELAY};
use sift_scheduler::wheel::{TimerId, Work};

use crate::App;

/// The setting D-101 gives D-134's delay.
pub const IMAGE_DELAY: &str = "privacy.image-delay";

/// The longest a message's images are held: the largest draw, and the wheel's slack on top.
/// What the reader's chrome says.
pub const HELD_AT_MOST: Duration = L49_IMAGE_DELAY.saturating_add(L31_WHEEL_SLACK);

impl App {
    /// Whether D-134's delay is on.
    ///
    /// **A setting that cannot be read is on.** The registry refusing for a moment is not the
    /// person changing their mind, and of the two mistakes only one tells an image host when a
    /// message was opened.
    #[must_use]
    pub fn delays_images(&self) -> bool {
        #[cfg(test)]
        if self.image_delay_for_test.is_some() {
            return true;
        }
        match self.container.as_ref().map(|c| c.setting(IMAGE_DELAY)) {
            None | Some(Ok(None)) => false,
            Some(Ok(Some(text))) => {
                crate::settings::Value::Flag(false).parse_like(&text)
                    == Some(crate::settings::Value::Flag(true))
            }
            Some(Err(_)) => true,
        }
    }

    /// Decide the delay of the document `url` belongs to, at its first allowed request: draw
    /// one and arm the wheel for its end, or hold nothing.
    pub(super) fn delay_images(&mut self, url: &str) {
        let Some(token) = sift_broker::Address::parse(url).map(|a| a.token) else {
            return;
        };
        if !self.resources.awaits_delay(token.as_str()) {
            return;
        }
        if !self.delays_images() {
            self.resources.delay(token.as_str(), None);
            return;
        }
        let delay = self.draw_delay();
        self.resources.delay(token.as_str(), Some(HELD_AT_MOST));
        let timer = self.wheel.arm(
            self.clock.monotonic().after(delay),
            None,
            Work::ImageRelease,
        );
        self.image_releases.insert(timer, token.as_str().to_owned());
    }

    /// One uniform draw, to the millisecond. Where the platform has no randomness to give, the
    /// longest delay: a constant one would be known, and none at all is what was turned off.
    fn draw_delay(&self) -> Duration {
        #[cfg(test)]
        if let Some(drawn) = self.image_delay_for_test {
            return drawn;
        }
        drawn_delay()
    }

    /// The wheel fired a [`Work::ImageRelease`]: let that document's images leave.
    pub(crate) fn release_images(&mut self, timer: TimerId) {
        if let Some(token) = self.image_releases.remove(&timer) {
            self.resources.release(&token);
        }
    }

    /// Cancel the timers of documents that are gone, so nothing wakes for them.
    pub(crate) fn forget_dead_releases(&mut self) {
        let Self {
            image_releases,
            resources,
            wheel,
            ..
        } = self;
        image_releases.retain(|timer, token| {
            let live = resources.is_live(token);
            if !live {
                wheel.cancel(*timer);
            }
            live
        });
    }
}

fn drawn_delay() -> Duration {
    let mut bytes = [0u8; 8];
    if getrandom::fill(&mut bytes).is_err() {
        return L49_IMAGE_DELAY;
    }
    // Over 2^64 values the remainder's bias is far below anything the wheel's slack leaves.
    let bound = u64::try_from(L49_IMAGE_DELAY.as_millis()).unwrap_or(u64::MAX - 1);
    Duration::from_millis(u64::from_ne_bytes(bytes) % (bound + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_draw_covers_its_range_and_never_leaves_it() {
        let drawn: Vec<Duration> = (0..2_000).map(|_| drawn_delay()).collect();
        assert!(drawn.iter().all(|d| *d <= L49_IMAGE_DELAY));
        // Each tenth of the range is missed by 2,000 uniform draws once in e^-200 or so.
        for tenth in 0..10 {
            let (from, to) = (
                L49_IMAGE_DELAY / 10 * tenth,
                L49_IMAGE_DELAY / 10 * (tenth + 1),
            );
            assert!(
                drawn.iter().any(|d| (from..to).contains(d)),
                "nothing drawn between {from:?} and {to:?}"
            );
        }
    }
}
