//! D-42's page encryption, as a SQLite VFS.
//!
//! # Why a VFS and not something simpler
//!
//! SQLite removed `SQLITE_HAS_CODEC` in 3.32, so the in-tree hook that page-level encryption
//! used to attach to no longer exists. SQLCipher is a *fork* of SQLite, and adopting it would
//! defeat D-21's reason for bundling the engine in the first place. A VFS is what is left, and
//! it is enough: every byte the engine reads or writes passes through `xRead` and `xWrite`.
//!
//! # The layout
//!
//! ```text
//! offset 0    64 bytes   the crypto header: magic, format version, key id, counter high-water,
//!                        the retiring generation while a key rotation is in progress, and the
//!                        file's salt
//! offset 64  88 bytes   the sealed meta block: the file's exact logical length
//! offset 152  4120 each  sealed blocks, one per 4096 bytes of logical file
//! ```
//!
//! A sealed block is `counter ‖ ciphertext(4096) ‖ tag` — 8 + 4096 + 16.
//!
//! **The length is sealed rather than stored in the clear.** It has to be stored: the write-ahead
//! log's header is 32 bytes, and a file whose length is rounded up to the block size reports 4096
//! for it, which breaks log recovery outright. Storing it in the clear would leave one field an
//! attacker could edit to truncate a database without failing authentication — so it is sealed as
//! its own page, under a page number no data block can use.
//!
//! # Why the counter is reserved ahead of use
//!
//! D-76 derives the nonce from `page ‖ counter`, and the counter lives in the header. A run that
//! resumed the counter from the last *written* header would reissue every counter used since that
//! header was written, and reissuing a counter under one key is nonce reuse — which costs
//! confidentiality and authenticity both, and which `page.rs` warns "does not fail a test, does
//! not corrupt a file, and nothing observable goes wrong".
//!
//! So a run reserves a window of counters, records the top of it, and syncs that record **before
//! issuing any of them**. A crash then leaves the mark ahead of reality, which wastes counters;
//! the alternative leaves it behind, which reuses them.
//!
//! # Key rotation is lazy, per file
//!
//! D-22: a rotation installs a new key and pages are re-sealed under it as they are next written.
//! [`present_rotating_key`] lends both generations; a file still under the old key starts its
//! rotation at its next header write, recording the counter through which the old key sealed.
//! Because the counter only rises, that one number places every page in its generation — see
//! `sift_crypto::page::Retiring`. [`generations`] counts, from disk and without a key, how many
//! pages each generation still carries, and [`forget_retired`] strikes the old generation from
//! the header once it carries none — the step before its key is destroyed.
//!
//! # Three pragmas are load-bearing rather than advisory
//!
//! - `locking_mode=EXCLUSIVE`, because it is what removes the `-shm` file. In shared mode the
//!   write-ahead index is a memory-mapped file this layer does not see, and the pages of a
//!   database would be sealed while the index describing them sat in the clear beside it.
//! - `mmap_size=0`, because a memory-mapped read bypasses `xRead` entirely and would hand the
//!   pager ciphertext.
//! - `temp_store=MEMORY`, because a spill file has no key and would be plaintext.
//!
//! [`assert_pragmas`] checks all three against a live connection rather than trusting that
//! somebody set them, because each one fails silently and none of them fails a test.

use rusqlite::ffi;
use sift_crypto::derive::{Part, part_key};
use sift_crypto::page::{Header, KeyId, PageCipher, PageKey, Retiring};
use std::collections::{BTreeMap, HashMap};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// The logical page. Matched by `pragma page_size` so that one engine page is one sealed block.
pub const LOGICAL_BLOCK: usize = 4096;
/// `counter ‖ ciphertext ‖ tag`.
pub const SEALED_BLOCK: usize = 8 + LOGICAL_BLOCK + 16;
/// The crypto header.
const CRYPTO_HEADER: i64 = sift_crypto::page::HEADER_LEN as i64;
/// The sealed meta block: 8 counter + 64 payload + 16 tag.
const META_BLOCK: i64 = 8 + 64 + 16;
/// Where block zero starts.
const DATA_START: i64 = CRYPTO_HEADER + META_BLOCK;
/// The page number the meta block is sealed under. No data block can reach it: a database of
/// 2^32 - 1 blocks is 16 TiB, far above L-3.
const META_PAGE: u32 = u32::MAX;
/// How many counters a run reserves at a time.
///
/// Large enough that extending is rare, small enough that a crash wastes an irrelevant slice of
/// a 64-bit space. At one counter per page write, this is roughly four gigabytes of writes.
const RESERVATION: u64 = 1 << 20;

/// The VFS's name, as SQLite knows it.
pub const VFS_NAME: &str = "sift-sealed";

mod inspect;
mod keys;
mod methods;

pub use inspect::*;
pub use keys::*;
pub use methods::*;
