import Foundation

// Foundation only (#361), so the `SiftShellTests` bundle compiles this file alone and tests
// which layer a stale answer's document is closed against, with no window, no core library and
// no running application. `ReaderViewController.documentArrived` hands in the token, the two
// layers it knows of and `ReaderViewController.close`, which is the call into the core.
//
// **Gap, stated rather than closed.** The tests prove the choice made here. They do not prove
// that `documentArrived` calls it on every answer it drops: that method lives in a file that
// imports AppKit and `CSift`, which the test bundle links neither of, so a change there that
// stopped calling `StaleAnswer.close` would pass them. Reading `documentArrived` is what covers
// that, until the reader itself can be built without the core.

/// The document of an answer the reader moved on from — the selection changed, the message was
/// asked for again, or `show(nil)` emptied the reader while it was fetched — closed at once, so
/// no token outlives a render nobody sees (#98).
enum StaleAnswer {
    /// Close `token`, where an answer carried one, against the layer the request went to.
    ///
    /// **The reader's layer while it has one, otherwise the relay's.** `show(nil)` clears the
    /// reader's `openApp` before the answer to a request made under it arrives, and a token
    /// closed against no layer is never closed. The relay records the layer of the last request
    /// it carried, so it still names that one.
    static func close(
        token: String?, openApp: OpaquePointer?, relayApp: OpaquePointer?,
        using close: (String, OpaquePointer?) -> Void
    ) {
        guard let token else { return }
        close(token, openApp ?? relayApp)
    }
}
