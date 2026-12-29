import Foundation
import CSift

/// One list row, copied out of the layer's borrowed record.
///
/// D-66 lends every string for the duration of the delivery only: *"a shell that needs a
/// value beyond the callback copies it."* This is that copy, and it happens once per row per
/// delivery rather than per field per draw — which is the arithmetic D-66 used to reject an
/// opaque row handle with per-field accessors, at FR-6's ten fields against NFR-6's
/// 10,000-row fling.
struct MessageRow: Equatable {
    let id: SiftId
    let account: SiftId
    /// D-55's sort key. Server-assigned, and what the list is ordered by.
    let receivedMillis: UInt64
    /// The sender's `Date` header. **Displayed only** — it is the sender's claim.
    let originationMillis: UInt64
    let sender: String
    let subject: String
    let snippet: String
    let unread: Bool
    let flagged: Bool
    let hasAttachments: Bool
    /// D-4: marked rather than joined.
    let duplicateAcrossAccounts: Bool
    let threadCount: UInt32
    /// D-38 (#334): the provider refused one of Sift's own changes to this message and the row
    /// is back where the server has it. Set until the reader has rendered the message.
    let corrected: Bool
    /// FR-21: only the provider's own search found it — a search result, never a list row.
    let fromServer: Bool
    /// D-54: drawn beneath an expanded thread's row as one of its messages (#199). The list's
    /// own presentation, set by the list rather than by the layer.
    var threadMember = false

    init(_ raw: SiftMessageRow, source: RowSource = .local) {
        switch source {
        case .local: fromServer = false
        case .server: fromServer = true
        }
        id = raw.id
        account = raw.account
        receivedMillis = raw.received_millis
        originationMillis = raw.origination_millis
        sender = MessageRow.string(raw.sender)
        subject = MessageRow.string(raw.subject)
        snippet = MessageRow.string(raw.snippet)
        unread = raw.unread != 0
        flagged = raw.flagged != 0
        hasAttachments = raw.has_attachments != 0
        duplicateAcrossAccounts = raw.duplicate_across_accounts != 0
        threadCount = raw.thread_count
        corrected = raw.corrected != 0
    }

    /// A borrowed UTF-8 pointer-and-length, copied.
    ///
    /// **Never NUL-terminated**, so the length is authoritative and `String(cString:)` would
    /// read past the end of the value into whatever the layer put next to it.
    private static func string(_ s: SiftStr) -> String {
        guard let ptr = s.ptr, s.len > 0 else { return "" }
        return String(decoding: UnsafeBufferPointer(start: ptr, count: s.len), as: UTF8.self)
    }

    static func == (a: MessageRow, b: MessageRow) -> Bool { a.id.same(as: b.id) }
}

extension SiftId {
    /// Sixteen bytes, compared as sixteen bytes.
    ///
    /// **A method rather than `Equatable`.** Conforming an imported C type to a protocol it
    /// does not declare is a conformance that breaks the day the header grows its own, and
    /// this is a shell rather than the owner of that header. Comparing the hex key instead
    /// would allocate two strings to answer a question about memory.
    func same(as other: SiftId) -> Bool {
        withUnsafeBytes(of: bytes) { l in
            withUnsafeBytes(of: other.bytes) { r in l.elementsEqual(r) }
        }
    }

    /// A stable key for a dictionary or a selection set.
    var key: String {
        withUnsafeBytes(of: bytes) { raw in
            raw.map { String(format: "%02x", $0) }.joined()
        }
    }

    /// The same bytes as something a set can hold without a string for each — a selection is as
    /// long as a search is.
    var words: SIMD2<UInt64> {
        withUnsafeBytes(of: bytes) { $0.loadUnaligned(as: SIMD2<UInt64>.self) }
    }

    static var zero: SiftId {
        SiftId(bytes: (0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0))
    }
}
