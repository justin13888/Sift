//! D-17/D-66: the C entry points. A leaf; nothing in the core depends on it.

pub mod barrier;
pub mod change;
pub mod entry;
pub mod host;
pub mod layer;
pub mod repr;

/// D-24's tagging allocator, installed in the library a shell links — which is the only place
/// in a shipped build it can be installed. `#[global_allocator]` is per final artifact, and the
/// macOS bundle's one Rust artifact is this crate's static library; without the declaration
/// every allocation goes straight to the system allocator, the counters FR-34's panel and
/// D-35's crash report read stay at zero for the life of the process, and both report an
/// honest-looking nothing. NFR-44 is what makes leaving it on in release acceptable.
///
/// It wraps the system allocator, as the harness and the soak do. D-20 chooses mimalloc
/// beneath it, and that choice is not yet a dependency of the workspace; swapping it in
/// changes the type parameter here and nothing else. Nothing may depend on this crate's rlib
/// (`cargo xtask arch` holds it a leaf), so no second declaration can meet this one in a link.
#[global_allocator]
static ALLOC: sift_alloc::Tagging<std::alloc::System> = sift_alloc::Tagging(std::alloc::System);

#[cfg(test)]
mod tests {
    use sift_subsystem::Subsystem;

    /// FR-34 and D-35 through the boundary: a buffer held under a tag shows up in the
    /// counters the crash-report entry point writes. Before the allocator was installed here,
    /// every line read zero.
    #[test]
    fn bytes_held_under_a_tag_reach_the_counters_across_the_boundary() {
        let held = sift_alloc::tagged(Subsystem::Index, || vec![1u8; 1 << 20]);
        let mut out = [0u8; 4096];
        // SAFETY: `out` is valid for its whole length.
        let written = unsafe { crate::entry::sift_crash_counters(out.as_mut_ptr(), out.len()) };
        let text = core::str::from_utf8(&out[..written]).expect("the counters are ASCII");
        let read = |name: &str| -> i64 {
            text.lines()
                .find_map(|l| l.strip_prefix(name)?.strip_prefix(' ')?.parse().ok())
                .unwrap_or_else(|| panic!("no `{name}` line in {text:?}"))
        };
        let index = read(Subsystem::Index.name());
        assert!(
            index >= 1 << 20,
            "a megabyte held under the Index tag read {index} across the boundary"
        );
        assert_ne!(read("attributed"), 0, "{text}");
        drop(held);
    }
}
