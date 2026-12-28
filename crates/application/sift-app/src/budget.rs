//! How much one step of a long read may do before it lets go of the application (D-152).
//!
//! A count of rows bounds what a step reads and not how long it takes. A row in memory costs
//! microseconds, and one on a disk that has gone cold costs milliseconds, so fifty of them can
//! hold the shell's loop for a few frames or for half a second. A step therefore stops at
//! whichever comes first: L-59's rows, or a frame.
//!
//! Neither changes what a read answers, only how many steps it takes to answer it.

use std::time::{Duration, Instant};

/// A frame at sixty a second: what NFR-7 gives a gesture to be seen, and so the longest a step
/// should make one wait.
const FRAME: Duration = Duration::from_millis(16);

/// How many rows a step reads before it first looks at the clock. A few, because on a cold disk
/// they are most of a frame.
const FIRST: u32 = 4;

/// What is left of one step.
#[derive(Debug)]
pub struct Budget {
    began: Instant,
    left: u32,
    next: u32,
}

impl Budget {
    /// A step that reads at most `rows`, begun now — with the application already held, since
    /// what is spent is other people's wait for it.
    #[must_use]
    pub fn of(rows: u32) -> Self {
        Self {
            began: Instant::now(),
            left: rows.max(1),
            next: FIRST,
        }
    }

    /// How many rows to read next, or `None` where the step is over. The first answer is never
    /// `None`, so every step gets somewhere. Each is twice the one before it: rows that are
    /// coming quickly are not worth a statement for every few.
    pub fn take(&mut self) -> Option<u32> {
        let first = self.next == FIRST;
        if self.left == 0 || (!first && self.began.elapsed() >= FRAME) {
            return None;
        }
        let rows = self.next.min(self.left);
        self.left -= rows;
        self.next = self.next.saturating_mul(2);
        Some(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_takes_its_rows_and_no_more() {
        let mut budget = Budget::of(50);
        let mut taken = Vec::new();
        while let Some(rows) = budget.take() {
            taken.push(rows);
            budget.began = Instant::now();
        }
        assert_eq!(taken, [4, 8, 16, 22]);
        assert_eq!(
            Budget::of(0).take(),
            Some(1),
            "a step that reads nothing never ends"
        );
    }

    #[test]
    fn a_step_that_has_held_for_a_frame_reads_no_more() {
        let mut budget = Budget::of(50);
        budget.began = Instant::now()
            .checked_sub(FRAME)
            .expect("the clock is past one frame");
        assert_eq!(
            budget.take(),
            Some(4),
            "the first rows are read whatever has passed"
        );
        assert_eq!(budget.take(), None);
    }
}
