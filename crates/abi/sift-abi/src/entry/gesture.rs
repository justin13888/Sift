//! D-156 across the boundary: how far a gesture over a long selection has got.

use super::{SiftApp, guard_out, layer};
use crate::repr::{SiftStatus, SiftStr};
use sift_layer::{GestureProgress, GestureStage};

/// Where a gesture that is carried out in steps has got to. A closed set of values rather than a
/// C enum, for the reason [`SiftJunkReporting`](super::SiftJunkReporting) is one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct SiftGestureStage(pub u32);

impl SiftGestureStage {
    pub const RUNNING: Self = Self(0);
    /// It did what was asked of it, and `skipped` is what it left. `enqueued` is zero where every
    /// message was already so, which is not a failure.
    pub const FINISHED: Self = Self(1);
    /// It changed nothing it was to change: it was not available over the whole selection, or
    /// nothing of it could be recorded. The gesture before it can still be undone.
    pub const REFUSED: Self = Self(2);

    const fn of(stage: GestureStage) -> Self {
        match stage {
            GestureStage::Running => Self::RUNNING,
            GestureStage::Finished => Self::FINISHED,
            GestureStage::Refused => Self::REFUSED,
        }
    }
}

/// How far a gesture carried out in steps has got, or how it ended — D-156.
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct SiftGestureProgress<'a> {
    pub stage: SiftGestureStage,
    /// What it does, or where `undoing` is set what it is taking back. A `'static` name from the
    /// register, like [`SiftUndoable`](super::SiftUndoable)'s.
    pub intent: SiftStr<'a>,
    pub undoing: u8,
    /// How many messages it has finished with, of `total`. Zero while the selection is still
    /// being checked, when nothing has been changed.
    pub done: u32,
    pub total: u32,
    /// How many messages' changes were recorded. Zero until it ends.
    pub enqueued: u32,
    /// How many were to be changed and were left as they were. Zero until it ends. The rest of
    /// `total` was already as asked (FR-15).
    pub skipped: u32,
}

impl SiftGestureProgress<'static> {
    pub(crate) fn of(progress: &GestureProgress) -> Self {
        Self {
            stage: SiftGestureStage::of(progress.stage),
            intent: SiftStr::new(progress.intent),
            undoing: u8::from(progress.undoing),
            done: progress.done,
            total: progress.total,
            enqueued: progress.enqueued,
            skipped: progress.skipped,
        }
    }
}

/// How far the gesture being carried out in steps has got, for a window that opens while one is
/// — D-156. The rest is said by `gesture_progressed`, as is how it ended.
///
/// Anything but [`SiftStatus::Ok`] is that none is running, as it is for `sift_undoable`.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_gesture_progress(
    app: *mut SiftApp,
    out: *mut SiftGestureProgress,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            Ok(SiftGestureProgress::of(&layer(app)?.gesture_progress()?))
        })
    }
}
