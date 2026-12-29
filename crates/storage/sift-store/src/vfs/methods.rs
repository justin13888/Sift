//! The sealed VFS itself: registration, the pragma check, and SQLite's file methods.

use super::*;

/// What this layer keeps for one open file.
struct Sealed {
    cipher: PageCipher,
    /// The top of the reserved counter window, as recorded in the header on disk.
    reserved: u64,
    /// The file's exact logical length.
    logical: i64,
    /// Whether the header and meta block have been written at least once.
    initialized: bool,
}

/// Our `sqlite3_file`. The base must be first: SQLite casts between the two.
#[repr(C)]
struct File {
    base: ffi::sqlite3_file,
    /// The delegate's file object, allocated separately so its size is the delegate's business.
    inner: *mut ffi::sqlite3_file,
    /// `None` for a file this layer passes through — which, with `temp_store=MEMORY`, is only
    /// the write-ahead index that `locking_mode=EXCLUSIVE` prevents existing at all.
    state: *mut Sealed,
}

// The methods table. One instance, shared by every open file.
static METHODS: ffi::sqlite3_io_methods = ffi::sqlite3_io_methods {
    iVersion: 1,
    xClose: Some(x_close),
    xRead: Some(x_read),
    xWrite: Some(x_write),
    xTruncate: Some(x_truncate),
    xSync: Some(x_sync),
    xFileSize: Some(x_file_size),
    xLock: Some(x_lock),
    xUnlock: Some(x_unlock),
    xCheckReservedLock: Some(x_check_reserved_lock),
    xFileControl: Some(x_file_control),
    xSectorSize: Some(x_sector_size),
    xDeviceCharacteristics: Some(x_device_characteristics),
    xShmMap: None,
    xShmLock: None,
    xShmBarrier: None,
    xShmUnmap: None,
    xFetch: None,
    xUnfetch: None,
};

/// Register the VFS. Idempotent, and never the default — a plaintext database is still a
/// legitimate thing for a test to open, and making this the default would seal one by accident.
pub fn register() -> Result<(), String> {
    static REGISTERED: OnceLock<Result<(), String>> = OnceLock::new();
    REGISTERED
        .get_or_init(|| {
            // SAFETY: `sqlite3_vfs_find(null)` returns the default VFS, which lives for the
            // life of the process.
            let default = unsafe { ffi::sqlite3_vfs_find(std::ptr::null()) };
            if default.is_null() {
                return Err("SQLite has no default VFS".to_owned());
            }
            let name = CString::new(VFS_NAME).map_err(|_| "the VFS name has a NUL")?;
            // Leaked deliberately: SQLite keeps the pointer for the life of the process, and
            // the registration is never undone.
            let name = Box::leak(name.into_boxed_c_str());
            // SAFETY: read of a live VFS record.
            let inner = unsafe { &*default };
            let vfs = Box::leak(Box::new(ffi::sqlite3_vfs {
                iVersion: 1,
                // Our file, plus room for the delegate's — allocated separately, so only ours.
                szOsFile: i32::try_from(size_of::<File>()).unwrap_or(i32::MAX),
                mxPathname: inner.mxPathname,
                pNext: std::ptr::null_mut(),
                zName: name.as_ptr(),
                pAppData: default.cast::<c_void>(),
                xOpen: Some(x_open),
                xDelete: inner.xDelete,
                xAccess: inner.xAccess,
                xFullPathname: inner.xFullPathname,
                xDlOpen: inner.xDlOpen,
                xDlError: inner.xDlError,
                xDlSym: inner.xDlSym,
                xDlClose: inner.xDlClose,
                xRandomness: inner.xRandomness,
                xSleep: inner.xSleep,
                xCurrentTime: inner.xCurrentTime,
                xGetLastError: inner.xGetLastError,
                xCurrentTimeInt64: inner.xCurrentTimeInt64,
                xSetSystemCall: None,
                xGetSystemCall: None,
                xNextSystemCall: None,
            }));
            // SAFETY: the record is leaked, so it outlives the registration.
            let rc = unsafe { ffi::sqlite3_vfs_register(vfs, 0) };
            if rc == ffi::SQLITE_OK {
                Ok(())
            } else {
                Err(format!("sqlite3_vfs_register returned {rc}"))
            }
        })
        .clone()
}

/// The three pragmas this layer cannot work without, checked against a live connection.
///
/// Each fails silently. A memory-mapped read that bypassed `xRead` would hand the pager
/// ciphertext and look like corruption; a shared-mode write-ahead index would sit in the clear
/// beside a sealed database and look like nothing at all.
///
/// # Errors
/// Any of the three not holding.
pub fn assert_pragmas(conn: &rusqlite::Connection) -> Result<(), String> {
    let locking: String = conn
        .query_row("PRAGMA locking_mode", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if !locking.eq_ignore_ascii_case("exclusive") {
        return Err(format!(
            "locking_mode is `{locking}`, so the write-ahead index is a file this layer does \
             not see — the pages would be sealed and the index describing them would not"
        ));
    }
    let mmap: i64 = conn
        .query_row("PRAGMA mmap_size", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if mmap != 0 {
        return Err(format!(
            "mmap_size is {mmap}; a memory-mapped read bypasses this layer and hands the pager \
             ciphertext"
        ));
    }
    let temp: i64 = conn
        .query_row("PRAGMA temp_store", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if temp != 2 {
        return Err(format!(
            "temp_store is {temp} rather than MEMORY; a spill file has no key and would be \
             written in the clear"
        ));
    }
    let page: i64 = conn
        .query_row("PRAGMA page_size", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if page != LOGICAL_BLOCK as i64 {
        return Err(format!(
            "page_size is {page} rather than {LOGICAL_BLOCK}; one engine page must be one \
             sealed block or every write is a read-modify-write of two"
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------
// The VFS methods.
// ---------------------------------------------------------------------------------------

unsafe extern "C" fn x_open(
    vfs: *mut ffi::sqlite3_vfs,
    name: ffi::sqlite3_filename,
    file: *mut ffi::sqlite3_file,
    flags: c_int,
    out_flags: *mut c_int,
) -> c_int {
    unsafe {
        let default = (*vfs).pAppData.cast::<ffi::sqlite3_vfs>();
        let inner_size = usize::try_from((*default).szOsFile).unwrap_or(0);
        // Zeroed rather than uninitialised: SQLite reads `pMethods` before anything else and a
        // stale value there is a jump through garbage.
        let inner = ffi::sqlite3_malloc(i32::try_from(inner_size).unwrap_or(0)).cast::<u8>();
        if inner.is_null() {
            return ffi::SQLITE_NOMEM;
        }
        std::ptr::write_bytes(inner, 0, inner_size);
        let inner = inner.cast::<ffi::sqlite3_file>();

        let rc = ((*default).xOpen.expect("the default VFS opens files"))(
            default, name, inner, flags, out_flags,
        );
        if rc != ffi::SQLITE_OK {
            ffi::sqlite3_free(inner.cast::<c_void>());
            return rc;
        }

        let sealed = sealed_state(name, inner, flags);
        let state = match sealed {
            Ok(s) => s,
            Err(rc) => {
                if let Some(close) = (*(*inner).pMethods).xClose {
                    close(inner);
                }
                ffi::sqlite3_free(inner.cast::<c_void>());
                return rc;
            }
        };

        let f = file.cast::<File>();
        (*f).base.pMethods = &raw const METHODS;
        (*f).inner = inner;
        (*f).state = state;
        ffi::SQLITE_OK
    }
}

/// Decide whether this file is sealed, and set it up if so.
///
/// A file with no key is passed through. That is not a hole: with `temp_store=MEMORY` and
/// `locking_mode=EXCLUSIVE` the only files SQLite opens for an account are the database, its
/// write-ahead log and its rollback journal, and all three resolve to the same registry entry —
/// each then sealing under its own key derived from it.
unsafe fn sealed_state(
    name: ffi::sqlite3_filename,
    inner: *mut ffi::sqlite3_file,
    flags: c_int,
) -> Result<*mut Sealed, c_int> {
    let Some(part) = part_of(flags) else {
        return Ok(std::ptr::null_mut());
    };
    if name.is_null() {
        return Ok(std::ptr::null_mut());
    }
    // SAFETY: SQLite hands a NUL-terminated path for every named open.
    let path = unsafe { CStr::from_ptr(name.cast::<c_char>()) };
    let Ok(path) = path.to_str() else {
        return Ok(std::ptr::null_mut());
    };
    let database = database_of(Path::new(path));
    let Some((key_id, retiring_id)) = key_ids_of(&database) else {
        return Ok(std::ptr::null_mut());
    };

    // SAFETY: the delegate opened successfully, so its methods are live.
    let size = unsafe { raw_size(inner) }.map_err(|_| ffi::SQLITE_IOERR_FSTAT)?;

    let state = if size == 0 {
        // A new file. Nothing is written yet — the header lands with the first write, so that
        // a file SQLite opens and never writes to is not left as a Sift store with no content.
        // A key identifier derived from the key rather than zeroed, so that D-22's rotation
        // and FR-4's "recognisable rather than merely unreadable" both hold from the first
        // write. The caller registered the key under this path, so the two agree.
        //
        // A fresh salt, whatever was at this path before: a write-ahead log deleted on close
        // and created again here on the next open is a new file, and must be a new key.
        let header = fresh_header(key_id);
        Sealed {
            cipher: cipher_for(&database, &header, part).ok_or(ffi::SQLITE_NOTADB)?,
            reserved: 0,
            logical: 0,
            initialized: false,
        }
    } else {
        let mut bytes = [0u8; sift_crypto::page::HEADER_LEN];
        // SAFETY: as above.
        unsafe { raw_read(inner, &mut bytes, 0) }.map_err(|_| ffi::SQLITE_IOERR_READ)?;
        let on_disk = Header::decode(&bytes).map_err(|_| ffi::SQLITE_NOTADB)?;
        // SAFETY: as above.
        let header = unsafe { rotate(inner, on_disk, key_id, retiring_id, size) }?;
        let cipher = cipher_for(&database, &header, part).ok_or(ffi::SQLITE_NOTADB)?;

        let mut meta = vec![0u8; META_BLOCK as usize];
        // SAFETY: as above.
        unsafe { raw_read(inner, &mut meta, CRYPTO_HEADER) }.map_err(|_| ffi::SQLITE_IOERR_READ)?;
        // **The one place a wrong key is caught.** A file that fails to authenticate is
        // discarded and never repaired, per D-73 — so this is a refusal rather than a fallback.
        let plain = cipher
            .open(META_PAGE, &meta)
            .map_err(|_| ffi::SQLITE_NOTADB)?;
        let mut logical = [0u8; 8];
        logical.copy_from_slice(&plain[..8]);

        Sealed {
            cipher,
            reserved: header.counter_high_water,
            logical: i64::from_be_bytes(logical),
            initialized: true,
        }
    };
    Ok(Box::into_raw(Box::new(state)))
}

/// Which generations an existing file opens under, given the header on disk and the keys it
/// was presented with.
///
/// - **Under the current key:** opens as it is, including any rotation already in progress.
/// - **Under the key being retired:** D-22's rotation begins. The header now names the current
///   key and records the on-disk high-water mark as the retiring key's boundary. Nothing is
///   written here: the next header write carries it, and [`reserve`] syncs that header before
///   the first counter above the boundary is issued, so no page is ever sealed under the new
///   key while the disk still says the old one.
/// - **Under neither:** refused. A file under a key it was not presented with would fail
///   authentication at the meta block anyway; refusing on the identifier says why.
unsafe fn rotate(
    inner: *mut ffi::sqlite3_file,
    on_disk: Header,
    key_id: KeyId,
    retiring_id: Option<KeyId>,
    size: i64,
) -> Result<Header, c_int> {
    if on_disk.key_id == key_id {
        return Ok(on_disk);
    }
    if Some(on_disk.key_id) != retiring_id {
        return Err(ffi::SQLITE_NOTADB);
    }
    // A third generation would leave pages under the oldest with nowhere to be opened from.
    // Allowed only where that generation no longer carries any page.
    if let Some(previous) = on_disk.retiring {
        let mut left = 0u64;
        // SAFETY: the caller's delegate is live.
        unsafe {
            each_counter(inner, size, |counter| {
                if on_disk.generation_of(counter) == Some(previous.key_id) {
                    left += 1;
                }
            })
        }?;
        if left > 0 {
            return Err(ffi::SQLITE_NOTADB);
        }
    }
    Ok(Header {
        key_id,
        retiring: Some(Retiring {
            key_id: on_disk.key_id,
            through: on_disk.counter_high_water,
        }),
        ..on_disk
    })
}

/// Every sealed unit's stored counter — the meta block's, then each block's — read through the
/// delegate without a key. The counter is in the clear by design; see [`Retiring`].
unsafe fn each_counter(
    inner: *mut ffi::sqlite3_file,
    size: i64,
    mut visit: impl FnMut(u64),
) -> Result<(), c_int> {
    let mut at = CRYPTO_HEADER;
    while at + 8 <= size {
        let mut counter = [0u8; 8];
        // SAFETY: the delegate is live, and the read is within the file.
        unsafe { raw_read(inner, &mut counter, at) }.map_err(|_| ffi::SQLITE_IOERR_READ)?;
        visit(u64::from_be_bytes(counter));
        at = if at == CRYPTO_HEADER {
            DATA_START
        } else {
            at + SEALED_BLOCK as i64
        };
    }
    Ok(())
}

unsafe extern "C" fn x_close(file: *mut ffi::sqlite3_file) -> c_int {
    unsafe {
        let f = file.cast::<File>();
        let mut rc = ffi::SQLITE_OK;
        if !(*f).state.is_null() {
            let state = &mut *(*f).state;
            if state.initialized && flush_meta((*f).inner, state).is_err() {
                rc = ffi::SQLITE_IOERR_WRITE;
            }
            drop(Box::from_raw((*f).state));
            (*f).state = std::ptr::null_mut();
        }
        let inner = (*f).inner;
        if !inner.is_null() {
            if let Some(close) = (*(*inner).pMethods).xClose {
                let r = close(inner);
                if rc == ffi::SQLITE_OK {
                    rc = r;
                }
            }
            ffi::sqlite3_free(inner.cast::<c_void>());
            (*f).inner = std::ptr::null_mut();
        }
        rc
    }
}

unsafe extern "C" fn x_read(
    file: *mut ffi::sqlite3_file,
    buf: *mut c_void,
    amt: c_int,
    offset: i64,
) -> c_int {
    unsafe {
        let f = file.cast::<File>();
        if (*f).state.is_null() {
            return ((*(*(*f).inner).pMethods).xRead.expect("xRead"))((*f).inner, buf, amt, offset);
        }
        let state = &mut *(*f).state;
        let amt = usize::try_from(amt).unwrap_or(0);
        let out = std::slice::from_raw_parts_mut(buf.cast::<u8>(), amt);

        // Past the end is a short read, and SQLite requires the tail be zeroed rather than
        // left as whatever the buffer held.
        if offset >= state.logical {
            out.fill(0);
            return ffi::SQLITE_IOERR_SHORT_READ;
        }
        let available = usize::try_from(state.logical - offset).unwrap_or(0);
        let readable = available.min(amt);

        let mut done = 0usize;
        while done < readable {
            let at = offset + done as i64;
            let block = at / LOGICAL_BLOCK as i64;
            let within = usize::try_from(at % LOGICAL_BLOCK as i64).unwrap_or(0);
            let plain = match read_block(&mut *(*f).inner, state, block) {
                Ok(p) => p,
                Err(rc) => return rc,
            };
            let take = (LOGICAL_BLOCK - within).min(readable - done);
            out[done..done + take].copy_from_slice(&plain[within..within + take]);
            done += take;
        }
        if done < amt {
            out[done..].fill(0);
            return ffi::SQLITE_IOERR_SHORT_READ;
        }
        ffi::SQLITE_OK
    }
}

unsafe extern "C" fn x_write(
    file: *mut ffi::sqlite3_file,
    buf: *const c_void,
    amt: c_int,
    offset: i64,
) -> c_int {
    unsafe {
        let f = file.cast::<File>();
        if (*f).state.is_null() {
            return ((*(*(*f).inner).pMethods).xWrite.expect("xWrite"))(
                (*f).inner,
                buf,
                amt,
                offset,
            );
        }
        let state = &mut *(*f).state;
        let amt = usize::try_from(amt).unwrap_or(0);
        let src = std::slice::from_raw_parts(buf.cast::<u8>(), amt);

        let mut done = 0usize;
        while done < amt {
            let at = offset + done as i64;
            let block = at / LOGICAL_BLOCK as i64;
            let within = usize::try_from(at % LOGICAL_BLOCK as i64).unwrap_or(0);
            let take = (LOGICAL_BLOCK - within).min(amt - done);

            // A partial block is read-modify-write. The engine writes whole pages to the
            // database, so this is the log and the journal — and they write at offsets that
            // are not block-aligned, which is the whole reason this layer is byte-oriented.
            let mut plain = if within != 0 || take != LOGICAL_BLOCK {
                match read_block(&mut *(*f).inner, state, block) {
                    Ok(p) => p,
                    Err(rc) => return rc,
                }
            } else {
                vec![0u8; LOGICAL_BLOCK]
            };
            plain[within..within + take].copy_from_slice(&src[done..done + take]);

            if let Err(rc) = write_block(&mut *(*f).inner, state, block, &plain) {
                return rc;
            }
            done += take;
        }

        let end = offset + amt as i64;
        if end > state.logical {
            state.logical = end;
        }
        state.initialized = true;
        if flush_meta((*f).inner, state).is_err() {
            return ffi::SQLITE_IOERR_WRITE;
        }
        ffi::SQLITE_OK
    }
}

unsafe extern "C" fn x_truncate(file: *mut ffi::sqlite3_file, size: i64) -> c_int {
    unsafe {
        let f = file.cast::<File>();
        if (*f).state.is_null() {
            return ((*(*(*f).inner).pMethods).xTruncate.expect("xTruncate"))((*f).inner, size);
        }
        let state = &mut *(*f).state;
        state.logical = size.min(state.logical);
        // Rounded up without `div_ceil`, which is not stable on the 1.88 floor.
        let blocks = (size + LOGICAL_BLOCK as i64 - 1) / LOGICAL_BLOCK as i64;
        let physical = DATA_START + blocks * SEALED_BLOCK as i64;
        let rc = ((*(*(*f).inner).pMethods).xTruncate.expect("xTruncate"))((*f).inner, physical);
        if rc != ffi::SQLITE_OK {
            return rc;
        }
        if flush_meta((*f).inner, state).is_err() {
            return ffi::SQLITE_IOERR_WRITE;
        }
        ffi::SQLITE_OK
    }
}

unsafe extern "C" fn x_sync(file: *mut ffi::sqlite3_file, flags: c_int) -> c_int {
    unsafe {
        let f = file.cast::<File>();
        if !(*f).state.is_null() {
            let state = &mut *(*f).state;
            if state.initialized && flush_meta((*f).inner, state).is_err() {
                return ffi::SQLITE_IOERR_WRITE;
            }
        }
        ((*(*(*f).inner).pMethods).xSync.expect("xSync"))((*f).inner, flags)
    }
}

unsafe extern "C" fn x_file_size(file: *mut ffi::sqlite3_file, size: *mut i64) -> c_int {
    unsafe {
        let f = file.cast::<File>();
        if (*f).state.is_null() {
            return ((*(*(*f).inner).pMethods).xFileSize.expect("xFileSize"))((*f).inner, size);
        }
        // The **logical** length. Rounding up to the block would report 4096 for a 32-byte
        // write-ahead log header, and recovery would read past the end of what was written.
        *size = (*(*f).state).logical;
        ffi::SQLITE_OK
    }
}

unsafe extern "C" fn x_lock(file: *mut ffi::sqlite3_file, level: c_int) -> c_int {
    unsafe {
        let f = file.cast::<File>();
        ((*(*(*f).inner).pMethods).xLock.expect("xLock"))((*f).inner, level)
    }
}

unsafe extern "C" fn x_unlock(file: *mut ffi::sqlite3_file, level: c_int) -> c_int {
    unsafe {
        let f = file.cast::<File>();
        ((*(*(*f).inner).pMethods).xUnlock.expect("xUnlock"))((*f).inner, level)
    }
}

unsafe extern "C" fn x_check_reserved_lock(file: *mut ffi::sqlite3_file, out: *mut c_int) -> c_int {
    unsafe {
        let f = file.cast::<File>();
        ((*(*(*f).inner).pMethods)
            .xCheckReservedLock
            .expect("xCheckReservedLock"))((*f).inner, out)
    }
}

unsafe extern "C" fn x_file_control(
    file: *mut ffi::sqlite3_file,
    op: c_int,
    arg: *mut c_void,
) -> c_int {
    unsafe {
        let f = file.cast::<File>();
        ((*(*(*f).inner).pMethods)
            .xFileControl
            .expect("xFileControl"))((*f).inner, op, arg)
    }
}

unsafe extern "C" fn x_sector_size(_file: *mut ffi::sqlite3_file) -> c_int {
    // The block, not the device's sector. What this layer writes atomically — if it writes
    // anything atomically at all — is a sealed block.
    i32::try_from(SEALED_BLOCK).unwrap_or(4096)
}

unsafe extern "C" fn x_device_characteristics(_file: *mut ffi::sqlite3_file) -> c_int {
    // **Zero, deliberately.** The delegate's answer would be about the device's raw sectors,
    // and a sealed block is not one: a page write here is a read, an AEAD seal and a write of
    // 4120 bytes at an offset the device knows nothing about. Passing through a claim of
    // atomic write, safe append or powersafe overwrite would let SQLite skip protection it
    // needs, and the loss would appear as corruption after a power cut — the failure mode
    // that is hardest to attribute and impossible to reproduce on demand.
    0
}

// ---------------------------------------------------------------------------------------
// Block translation.
// ---------------------------------------------------------------------------------------

unsafe fn raw_size(inner: *mut ffi::sqlite3_file) -> Result<i64, c_int> {
    unsafe {
        let mut size = 0i64;
        let rc = ((*(*inner).pMethods).xFileSize.ok_or(ffi::SQLITE_IOERR)?)(inner, &raw mut size);
        if rc == ffi::SQLITE_OK {
            Ok(size)
        } else {
            Err(rc)
        }
    }
}

unsafe fn raw_read(inner: *mut ffi::sqlite3_file, into: &mut [u8], at: i64) -> Result<(), c_int> {
    unsafe {
        let rc = ((*(*inner).pMethods).xRead.ok_or(ffi::SQLITE_IOERR)?)(
            inner,
            into.as_mut_ptr().cast::<c_void>(),
            i32::try_from(into.len()).unwrap_or(0),
            at,
        );
        if rc == ffi::SQLITE_OK {
            Ok(())
        } else {
            Err(rc)
        }
    }
}

unsafe fn raw_write(inner: *mut ffi::sqlite3_file, from: &[u8], at: i64) -> Result<(), c_int> {
    unsafe {
        let rc = ((*(*inner).pMethods).xWrite.ok_or(ffi::SQLITE_IOERR)?)(
            inner,
            from.as_ptr().cast::<c_void>(),
            i32::try_from(from.len()).unwrap_or(0),
            at,
        );
        if rc == ffi::SQLITE_OK {
            Ok(())
        } else {
            Err(rc)
        }
    }
}

/// One block, decrypted. A block past the end of the file reads as zeroes, which is what a
/// sparse region of an ordinary file does.
unsafe fn read_block(
    inner: *mut ffi::sqlite3_file,
    state: &Sealed,
    block: i64,
) -> Result<Vec<u8>, c_int> {
    let at = DATA_START + block * SEALED_BLOCK as i64;
    let mut sealed = vec![0u8; SEALED_BLOCK];
    // SAFETY: the delegate is live for the life of the file.
    match unsafe { raw_read(inner, &mut sealed, at) } {
        Ok(()) => {}
        // The read says the file ends before the block does. Asking for the size first said the
        // same at the price of a system call for every page a search reads (#380).
        Err(ffi::SQLITE_IOERR_SHORT_READ) => return Ok(vec![0u8; LOGICAL_BLOCK]),
        Err(rc) => return Err(rc),
    }
    let number = u32::try_from(block).map_err(|_| ffi::SQLITE_IOERR_READ)?;
    // A block that does not authenticate is not repaired. D-73: a file that fails to
    // authenticate is discarded, and reporting it as an I/O error is what makes the engine
    // stop rather than carry on with something it invented.
    state
        .cipher
        .open(number, &sealed)
        .map_err(|_| ffi::SQLITE_IOERR_READ)
}

unsafe fn write_block(
    inner: *mut ffi::sqlite3_file,
    state: &mut Sealed,
    block: i64,
    plain: &[u8],
) -> Result<(), c_int> {
    // SAFETY: the delegate is live for the life of the file.
    unsafe { reserve(inner, state) }?;
    let number = u32::try_from(block).map_err(|_| ffi::SQLITE_IOERR_WRITE)?;
    let sealed = state
        .cipher
        .seal(number, plain)
        .map_err(|_| ffi::SQLITE_IOERR_WRITE)?;
    let at = DATA_START + block * SEALED_BLOCK as i64;
    // SAFETY: the delegate is live for the life of the file.
    unsafe { raw_write(inner, &sealed, at) }
}

/// Make sure the counter about to be issued is below a mark that is already on disk.
///
/// This is the whole of the nonce-reuse defence across a crash, and the order is the point: the
/// mark is written and synced **before** the counters it covers are used. A run that recorded
/// the mark afterwards would, after a crash, resume below counters it had already issued.
unsafe fn reserve(inner: *mut ffi::sqlite3_file, state: &mut Sealed) -> Result<(), c_int> {
    if state.cipher.high_water() + 1 < state.reserved {
        return Ok(());
    }
    let next = state.reserved.max(state.cipher.high_water()) + RESERVATION;
    // From the cipher, so the retiring generation is carried into every header written: one
    // written without it would, after a restart, route every old page to the new key.
    let header = state.cipher.header(next);
    // SAFETY: the delegate is live for the life of the file.
    unsafe { raw_write(inner, &header.encode(), 0) }?;
    // SAFETY: as above. Synced, because a mark in the page cache is a mark that is not on disk
    // — and this whole mechanism is about what survives a power cut.
    unsafe {
        let rc =
            ((*(*inner).pMethods).xSync.ok_or(ffi::SQLITE_IOERR)?)(inner, ffi::SQLITE_SYNC_NORMAL);
        if rc != ffi::SQLITE_OK {
            return Err(rc);
        }
    }
    state.reserved = next;
    Ok(())
}

/// Write the header and the sealed length.
unsafe fn flush_meta(inner: *mut ffi::sqlite3_file, state: &mut Sealed) -> Result<(), c_int> {
    // SAFETY: the delegate is live for the life of the file.
    unsafe { reserve(inner, state) }?;

    let header = state.cipher.header(state.reserved);
    // SAFETY: as above.
    unsafe { raw_write(inner, &header.encode(), 0) }?;

    let mut payload = [0u8; 64];
    payload[..8].copy_from_slice(&state.logical.to_be_bytes());
    let sealed = state
        .cipher
        .seal(META_PAGE, &payload)
        .map_err(|_| ffi::SQLITE_IOERR_WRITE)?;
    // SAFETY: as above.
    unsafe { raw_write(inner, &sealed, CRYPTO_HEADER) }
}
