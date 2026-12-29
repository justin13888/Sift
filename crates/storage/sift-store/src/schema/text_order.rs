//! Version 12 of the store. Its own file because `schema.rs` is at the size a file is held to.

/// Version 12 of the store: D-55's order with each message's index entry in it (#380).
///
/// A search knows its matches by the numbers the full-text index gives them, and shows them in
/// received order. `message_order` holds that order without the numbers, so joining the two meant
/// naming every match first, which for a common prefix is most of the mailbox. This holds both,
/// so a walk of the order knows a match as it passes it.
///
/// A table rather than an index on `message`, whose rows know nothing of the numbers. The engine
/// keeps it with the message and its entry, in the transaction of whatever changed them. The two
/// tables it reads are written in one order and removed in the other, so an insertion is made
/// from the key's row, when both are there, and a deletion from the message's.
///
/// **What an account already held is not entered here.** That reads the account's whole index,
/// which an open must not wait for, so [`crate::text::rebuild_step`] enters it in the same
/// steps that declare the index as this build does. Until it has, [`crate::text::declared`]
/// says no and a search names its matches the longer way.
pub const STORE_MIGRATION_V12: &str = r"
CREATE TABLE message_text_order (
    received_at_millis  INTEGER NOT NULL,
    message_id          BLOB NOT NULL,
    docid               INTEGER NOT NULL,
    PRIMARY KEY (received_at_millis DESC, message_id DESC)
) STRICT, WITHOUT ROWID;

CREATE TRIGGER message_text_order_insert AFTER INSERT ON message_text_key BEGIN
    INSERT OR IGNORE INTO message_text_order (received_at_millis, message_id, docid)
        SELECT received_at_millis, new.message_id, new.docid
        FROM message WHERE id = new.message_id;
END;

CREATE TRIGGER message_text_order_moved AFTER UPDATE OF received_at_millis ON message
    WHEN old.received_at_millis <> new.received_at_millis
BEGIN
    UPDATE message_text_order SET received_at_millis = new.received_at_millis
        WHERE received_at_millis = old.received_at_millis AND message_id = old.id;
END;

CREATE TRIGGER message_text_order_delete AFTER DELETE ON message BEGIN
    DELETE FROM message_text_order
        WHERE received_at_millis = old.received_at_millis AND message_id = old.id;
END;
";
