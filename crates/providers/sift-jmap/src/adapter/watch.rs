//! The contract's doorbell: one hold of the session's change stream (#176).

use super::*;
use sift_foundation::limits::L40_STREAM_HOLD;

impl<T: Transport> Jmap<T> {
    /// Hold the change stream once: ask for it, wait up to L-40 for it to report a change, and
    /// answer whether it did.
    ///
    /// **Blocks for as long as the server withholds its answer**, so it is called on an adapter
    /// that does nothing else — its own transport, and so its own connection — never on the one
    /// a sync is lent: a sync waiting half an hour behind a stream is a stalled account.
    ///
    /// `Ok(())` is a change reported. Anything else is an `Err`: a session that names no
    /// stream (`Unsupported`, settled), a refusal, the hold running out with nothing reported
    /// (the transport's unknown outcome), or a stream that ended without a change (malformed,
    /// transient). The caller polls either way; a stream is never the only way mail arrives.
    pub(super) fn hold_stream(&self) -> Result<(), JmapError> {
        let session = self.session()?;
        let Some(template) = session.event_source.as_deref() else {
            return Err(JmapError::Unsupported(
                "the session names no change stream on this origin",
            ));
        };
        let response = self.send(
            Request::new("GET", &wire::event_target(template))
                .header("accept", "text/event-stream")
                .held(L40_STREAM_HOLD),
        )?;
        if !response.is_success() {
            return Err(wire::refusal(response.status, &response.body).into());
        }
        if wire::rang(&response.body) {
            Ok(())
        } else {
            Err(Refusal::Malformed("the change stream ended without reporting a change").into())
        }
    }
}
