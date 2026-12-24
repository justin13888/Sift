//! Key presentation: which key each database's files seal under, and the header a new file
//! starts with.

use super::*;

/// What one database was presented with: its current key, and — part-way through D-22's
/// rotation — the key being retired.
struct Presented {
    key: PageKey,
    key_id: KeyId,
    retiring: Option<(PageKey, KeyId)>,
}

/// Keys, by the path of the database they belong to.
///
/// A URI parameter would be the obvious channel and is the wrong one: it puts key material in a
/// connection string, which is the kind of value that ends up in a log or a crash dump — and
/// NFR-23 keeps credentials out of both.
static KEYS: OnceLock<Mutex<HashMap<PathBuf, Presented>>> = OnceLock::new();

fn keys() -> &'static Mutex<HashMap<PathBuf, Presented>> {
    KEYS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Lend a key to the VFS for the duration of an open.
///
/// The write-ahead log and the rollback journal are named by adding a suffix to the database's
/// own path, so one entry covers all three files — but no file is sealed under this key itself.
/// Each file seals under a key derived from it for that file's part and that file's salt
/// (D-106, `sift_crypto::derive::part_key`), because each file keeps a counter of its own and
/// one key over two counters is nonce reuse.
///
/// The identifier travels with the key rather than being derived here, because D-106 derives
/// both from the account key together and a second derivation is a second answer.
pub fn present_key(database: &Path, key: PageKey, key_id: KeyId) {
    present(database, key, key_id, None);
}

/// Lend both generations of a rotating key to the VFS for the duration of an open.
///
/// D-22's rotation is lazy. A file still wholly under the retiring key starts its rotation at
/// its first write: from then on every page is sealed under `key`, and the header records the
/// counter through which the retiring key sealed, so both generations stay readable while any
/// page carries the old identifier. A file already rotating opens its old pages under
/// `retiring`.
///
/// A file whose previous rotation has not been retired — whose header already names a retiring
/// generation that still has pages — is refused rather than given a third: the header has room
/// for two generations, and a page under the oldest would become unreadable.
pub fn present_rotating_key(
    database: &Path,
    key: PageKey,
    key_id: KeyId,
    retiring: PageKey,
    retiring_id: KeyId,
) {
    present(database, key, key_id, Some((retiring, retiring_id)));
}

fn present(database: &Path, key: PageKey, key_id: KeyId, retiring: Option<(PageKey, KeyId)>) {
    if let Ok(mut map) = keys().lock() {
        map.insert(
            canonical(database),
            Presented {
                key,
                key_id,
                retiring,
            },
        );
    }
}

/// Withdraw a key. The files stay sealed; nothing new can be opened against them.
///
/// The key is dropped here, and `PageKey`'s drop zeroes it — which is the point of doing this
/// rather than leaving the registry to grow for the life of the process.
pub fn withdraw_key(database: &Path) {
    if let Ok(mut map) = keys().lock() {
        map.remove(&canonical(database));
    }
}

/// The path both sides of the registry agree on.
///
/// **This is not tidiness, and it is not theoretical.** SQLite resolves a filename through
/// `xFullPathname` before it opens anything, and on macOS the temporary directory every test
/// and every sandboxed container starts from is `/var/folders/…`, which is a symlink to
/// `/private/var/folders/…`. A registry keyed on the caller's spelling therefore misses on the
/// engine's spelling — and a miss here is not an error. It is a file that quietly opens
/// **unsealed**, writes the user's mail to disk in the clear, and reads back perfectly. Every
/// round-trip test passes; the only one that fails is the one that looks at the bytes.
///
/// The parent is canonicalized rather than the whole path, because the file itself does not
/// exist yet on the open that creates it.
fn canonical(path: &Path) -> PathBuf {
    let Some(parent) = path.parent() else {
        return path.to_path_buf();
    };
    let Some(name) = path.file_name() else {
        return path.to_path_buf();
    };
    parent
        .canonicalize()
        .map_or_else(|_| path.to_path_buf(), |p| p.join(name))
}

/// The database a file belongs to, by stripping the suffix SQLite derived.
pub(super) fn database_of(name: &Path) -> PathBuf {
    let text = name.to_string_lossy().into_owned();
    let base = ["-wal", "-journal", "-shm"]
        .iter()
        .find_map(|s| text.strip_suffix(s))
        .unwrap_or(&text);
    canonical(Path::new(base))
}

/// The identifiers a database is registered under — current, and retiring if any — or `None`
/// if it is not registered.
pub(super) fn key_ids_of(database: &Path) -> Option<(KeyId, Option<KeyId>)> {
    keys()
        .lock()
        .ok()?
        .get(database)
        .map(|p| (p.key_id, p.retiring.as_ref().map(|(_, id)| *id)))
}

/// Build the cipher **without the key leaving the registry**.
///
/// [`PageKey`] is deliberately neither `Copy` nor `Clone` and zeroes itself on drop: key
/// material that can be copied freely is key material that ends up somewhere NFR-23 forbids.
/// So the cipher is constructed under the lock, from a borrow, and only the cipher travels.
///
/// `header` names the current key and any retiring generation. The retiring key is lent to the
/// cipher only where the header's retiring generation is the one this database was presented
/// with; otherwise the cipher recognises that generation's pages and refuses them.
///
/// Neither registered key is used as it stands: both generations are narrowed to this file's
/// `part` and its header's salt, so no two files — and no two incarnations of one file — share
/// a key. See `sift_crypto::derive::part_key`.
pub(super) fn cipher_for(database: &Path, header: &Header, part: Part) -> Option<PageCipher> {
    let map = keys().lock().ok()?;
    let presented = map.get(database)?;
    let current = part_key(&presented.key, part, &header.salt);
    let retiring = match (&presented.retiring, header.retiring) {
        (Some((key, id)), Some(r)) if *id == r.key_id => Some(part_key(key, part, &header.salt)),
        _ => None,
    };
    Some(match retiring {
        Some(old) => PageCipher::with_retiring(&current, header, &old),
        None => PageCipher::new(&current, header),
    })
}

/// Which of a database's files SQLite is opening, from the flags it opens it with.
pub(super) fn part_of(flags: c_int) -> Option<Part> {
    if flags & ffi::SQLITE_OPEN_MAIN_DB != 0 {
        Some(Part::Database)
    } else if flags & ffi::SQLITE_OPEN_WAL != 0 {
        Some(Part::WriteAheadLog)
    } else if flags & ffi::SQLITE_OPEN_MAIN_JOURNAL != 0 {
        Some(Part::RollbackJournal)
    } else {
        None
    }
}

/// `N` bytes from SQLite's own generator, which the default VFS seeds from the operating
/// system's randomness. No second generator, and no new dependency, for a value whose job is to
/// be unique rather than secret.
fn random<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    // SAFETY: `out` is `N` writable bytes, and SQLite writes exactly the count it is given.
    unsafe {
        ffi::sqlite3_randomness(
            c_int::try_from(N).unwrap_or(0),
            out.as_mut_ptr().cast::<c_void>(),
        );
    }
    out
}

/// The header a file starts its life with: a fresh salt, and a counter that starts at a random
/// point rather than at zero.
///
/// The salt makes a new incarnation of a file a new key. The random start is the margin on top
/// of it: the salt is six bytes, because that is what the header had left, and a rollback
/// journal is created and deleted once per transaction. For two incarnations to reissue a nonce
/// they would have to draw the same salt **and** counter windows that overlap somewhere in
/// 2^62. The counter still only rises from there, and the nonce is still `page ‖ counter` —
/// D-76's rule is unchanged; only where a new file's counter begins is.
pub(super) fn fresh_header(key_id: KeyId) -> Header {
    Header {
        salt: random(),
        counter_high_water: u64::from_be_bytes(random()) >> 2,
        ..Header::new(key_id)
    }
}
