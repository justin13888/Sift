use super::*;

use sift_provider::capability::JunkReporting;

/// D-40's junk-reporting capability, as a shell words the junk affordance from it (#313).
///
/// A declared capability, never a provider name: a shell words *native report* as a report and
/// *folder move only* as a move, and offers neither for *none*.
///
/// A `#[repr(transparent)]` newtype with constants rather than a C enum, because cbindgen
/// emits an enum as both a tagged type and a typedef and Swift then sees the name twice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct SiftJunkReporting(pub u32);

impl SiftJunkReporting {
    /// A report distinct from moving to the junk folder, which trains the provider's
    /// classifier. Worded as a report.
    pub const NATIVE_REPORT: Self = Self(0);
    /// Only a move to the junk folder. Worded as a move, and never as a report (FR-39).
    pub const FOLDER_MOVE_ONLY: Self = Self(1);
    /// Neither: the junk actions are absent (FR-39).
    pub const NONE: Self = Self(2);

    pub(super) const fn of(junk: JunkReporting) -> Self {
        match junk {
            JunkReporting::NativeReport => Self::NATIVE_REPORT,
            JunkReporting::FolderMoveOnly => Self::FOLDER_MOVE_ONLY,
            JunkReporting::None => Self::NONE,
        }
    }
}

/// D-40 — the junk-reporting capability over the current selection (#313).
///
/// The intersection of the selected messages' accounts' values (D-99), so a selection that
/// spans an account that reports and one that only moves is worded as a move. With nothing
/// selected, or no account holding the selection, it is [`SiftJunkReporting::NONE`], which
/// is also when [`sift_action_available`] reports both junk actions absent.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_selection_junk_reporting(
    app: *mut SiftApp,
    out: *mut SiftJunkReporting,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let layer = layer(app).ok_or(())?;
            let session = layer.session.lock().map_err(|_| ())?;
            Ok(SiftJunkReporting::of(session.selection_junk_reporting()))
        })
    }
}
