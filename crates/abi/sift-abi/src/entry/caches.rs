use super::*;

/// One declared in-memory cache, as FR-34's panel shows it.
///
/// The budget beside the live size, because either without the other says nothing: a cache is
/// within its bound or it is not, and a reader of the panel is who checks.
#[derive(Debug)]
#[repr(C)]
pub struct SiftCache<'a> {
    pub name: SiftStr<'a>,
    /// Bytes held now.
    pub live_bytes: u64,
    /// The explicit byte budget. Never zero: a cache with none is not declared.
    pub budget_bytes: u64,
    pub entries: u64,
    pub hits: u64,
    pub misses: u64,
    /// Entries given up before they were finished with — the eviction policy at work.
    pub evictions: u64,
}

/// FR-34's *every cache's statistics*: each cache the layer holds in memory, with the budget it
/// declared.
///
/// Fast: nothing is read from disk that is not already counted. The rows are the layer's and
/// are replaced by the next call.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_caches(
    app: *mut SiftApp,
    out: *mut SiftRows<'static, SiftCache<'static>>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let layer = layer(app).ok_or(())?;
            let declared = {
                let session = layer.session.lock().map_err(|_| ())?;
                session.app().declared_caches()
            };
            let mut table = layer.cache_rows.lock().map_err(|_| ())?;
            *table = declared
                .reports()
                .iter()
                .map(|cache| SiftCache {
                    name: SiftStr::new(cache.name),
                    live_bytes: cache.live_bytes,
                    budget_bytes: cache.capacity_bytes,
                    entries: cache.entries,
                    hits: cache.hits,
                    misses: cache.misses,
                    evictions: cache.evictions,
                })
                .collect();
            Ok(SiftRows::new(extend_rows(&table)))
        })
    }
}
