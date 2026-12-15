//! Rotation, read from a closed database's files on disk.

use super::*;

// ---------------------------------------------------------------------------------------
// Rotation, read from disk.
//
// These read the files directly, without any key and without the engine: which generation
// sealed a page is its counter's business, and the counter is in the clear. They are for a
// database that is **closed** — the moment D-22's retirement is decided — so that what they
// read is what the engine left on disk rather than a page it is part-way through rewriting.
// ---------------------------------------------------------------------------------------

/// The files one database is sealed across: itself, its write-ahead log, its rollback journal.
fn files_of(database: &Path) -> [PathBuf; 3] {
    let with = |suffix: &str| {
        let mut p = database.as_os_str().to_owned();
        p.push(suffix);
        PathBuf::from(p)
    };
    [database.to_path_buf(), with("-wal"), with("-journal")]
}

/// One sealed file's header, or `None` where the file does not exist or holds no header yet —
/// a file SQLite opened and never wrote to.
fn header_of(file: &std::fs::File) -> std::io::Result<Option<Header>> {
    use std::os::unix::fs::FileExt as _;
    let len = file.metadata()?.len();
    if len < sift_crypto::page::HEADER_LEN as u64 {
        return Ok(None);
    }
    let mut bytes = [0u8; sift_crypto::page::HEADER_LEN];
    file.read_exact_at(&mut bytes, 0)?;
    Header::decode(&bytes).map(Some).map_err(|e| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("not a sealed file: {e:?}"),
        )
    })
}

fn open_if_present(path: &Path) -> std::io::Result<Option<std::fs::File>> {
    match std::fs::File::open(path) {
        Ok(f) => Ok(Some(f)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// The headers of a database's sealed files, read without a key.
///
/// Cheap — one read per file — which is why an open consults this first and pays for
/// [`generations`] only when a header names a key it was not given.
///
/// # Errors
/// A file could not be read, or is not a sealed file.
pub fn headers(database: &Path) -> std::io::Result<Vec<Header>> {
    let mut out = Vec::new();
    for path in files_of(database) {
        if let Some(file) = open_if_present(&path)?
            && let Some(header) = header_of(&file)?
        {
            out.push(header);
        }
    }
    Ok(out)
}

/// How many sealed units — each file's meta block and every data block — each key generation
/// carries, across a database's files.
///
/// **This is the count D-22's retirement waits on**: a key is destroyed only once it carries
/// none. Each file is synced before it is read, so a count of zero describes what is durable
/// rather than what is in a cache a power cut could discard.
///
/// It reads every block's counter — eight bytes per block — so it costs a pass over the file's
/// block index, never a decryption. The database MUST be closed; see the section comment.
///
/// # Errors
/// A file could not be synced or read, or is not a sealed file.
pub fn generations(database: &Path) -> std::io::Result<BTreeMap<KeyId, u64>> {
    use std::os::unix::fs::FileExt as _;
    let mut out = BTreeMap::new();
    for path in files_of(database) {
        let Some(file) = open_if_present(&path)? else {
            continue;
        };
        let Some(header) = header_of(&file)? else {
            continue;
        };
        file.sync_all()?;
        let size = i64::try_from(file.metadata()?.len()).unwrap_or(i64::MAX);
        let mut at = CRYPTO_HEADER;
        while at + 8 <= size {
            let mut counter = [0u8; 8];
            file.read_exact_at(&mut counter, u64::try_from(at).unwrap_or(0))?;
            if let Some(id) = header.generation_of(u64::from_be_bytes(counter)) {
                *out.entry(id).or_insert(0) += 1;
            }
            at = if at == CRYPTO_HEADER {
                DATA_START
            } else {
                at + SEALED_BLOCK as i64
            };
        }
    }
    Ok(out)
}

/// Strike a retired generation from the headers of a database's files, once no page carries it.
///
/// The last step of D-22's rotation before the key itself is destroyed: after this, the files
/// name only their current key, so the next rotation starts from one generation rather than
/// being refused as a third. It is also the step that must come **before** destroying the key
/// — a crash between the two leaves a key nothing needs, never a header naming a key nothing
/// holds.
///
/// Rewrites only the clear header, which carries no secret; no key is needed.
///
/// # Errors
/// [`std::io::ErrorKind::InvalidInput`] where a page still carries `retired`, and any failure to
/// read, write or sync a file. The database MUST be closed.
pub fn forget_retired(database: &Path, retired: KeyId) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt as _;
    let left = generations(database)?.get(&retired).copied().unwrap_or(0);
    if left > 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("{left} sealed units still carry the retiring key"),
        ));
    }
    for path in files_of(database) {
        let file = match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
        {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        let Some(mut header) = header_of(&file)? else {
            continue;
        };
        if header.retiring.map(|r| r.key_id) != Some(retired) {
            continue;
        }
        header.retiring = None;
        file.write_all_at(&header.encode(), 0)?;
        file.sync_all()?;
    }
    Ok(())
}
