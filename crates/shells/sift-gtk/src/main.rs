//! The Linux binary. D-61 puts it under Cargo, and the Flatpak manifest wraps it.

/// D-24's tagging allocator, installed in the one artifact a Linux user runs. Without it
/// every per-subsystem byte count FR-34 reports reads zero. It wraps the system allocator,
/// as the macOS library does, until D-20's mimalloc is a dependency of the workspace.
#[global_allocator]
static ALLOC: sift_alloc::Tagging<std::alloc::System> = sift_alloc::Tagging(std::alloc::System);

fn main() {
    #[cfg(all(target_os = "linux", feature = "toolkit"))]
    {
        sift_gtk::shell::run();
    }
    #[cfg(not(all(target_os = "linux", feature = "toolkit")))]
    {
        sift_gtk::shell::explain_why_this_is_not_the_binary_you_want();
    }
}
