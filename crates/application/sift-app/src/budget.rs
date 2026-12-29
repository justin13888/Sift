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

/// What is left of a step that passes entries of an index, most of which are not what it wants
/// (D-158).
///
/// A search may pass a whole mailbox to find a page, so counting what it passes as rows would
/// cut it into thousands of steps that each did next to nothing. Passing is held to the frame
/// alone. Reading a message to ask something of it is a row like any other, and is held to both.
#[derive(Debug)]
pub struct Passing {
    began: Instant,
    left: u32,
    passed: u32,
}

/// How many entries are passed between two looks at the clock: few enough that, where each is a
/// page off a cold disk, a step is not many frames late.
const LOOK: u32 = 8;

impl Passing {
    /// A step that reads at most `rows` messages, begun now.
    #[must_use]
    pub fn of(rows: u32) -> Self {
        Self {
            began: Instant::now(),
            left: rows.max(1),
            passed: 0,
        }
    }

    /// Whether the step is over, one entry having been passed.
    pub fn entry(&mut self) -> bool {
        self.passed = self.passed.wrapping_add(1);
        self.passed.is_multiple_of(LOOK) && self.began.elapsed() >= FRAME
    }

    /// Whether the step is over, one message having been read.
    pub fn row(&mut self) -> bool {
        self.left = self.left.saturating_sub(1);
        self.left == 0 || self.began.elapsed() >= FRAME
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passing_ends_at_a_frame_and_reading_at_its_rows_too() {
        let mut passing = Passing::of(2);
        for _ in 0..LOOK * 4 {
            passing.began = Instant::now();
            assert!(!passing.entry(), "passing an entry is not reading a row");
        }
        passing.began = Instant::now();
        assert!(!passing.row());
        assert!(passing.row());

        let mut late = Passing::of(50);
        late.began = Instant::now()
            .checked_sub(FRAME)
            .expect("the clock is past one frame");
        assert!((1..LOOK).all(|_| !late.entry()), "the first always pass");
        assert!(late.entry());
        assert!(late.row());
    }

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
