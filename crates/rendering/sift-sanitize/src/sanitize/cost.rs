//! I7 as a bound on time: what sanitizing costs, counted rather than timed.

use super::*;
use std::cell::Cell;

thread_local! {
    /// How many children [`remove_text_before`] has gone through. Everything that takes a
    /// child out of the leading run has to go through it, or the test below cannot see it.
    pub(super) static CHILDREN_MOVED: Cell<usize> = const { Cell::new(0) };
}

#[test]
fn a_leading_run_of_whitespace_is_removed_in_one_go() {
    // The comments are dropped first, which leaves 60,000 separate nodes of whitespace.
    let repeats = 60_000;
    let run = " <!---->".repeat(repeats);
    let style = "<style>p{color:red}</style>";
    CHILDREN_MOVED.set(0);
    let out = sanitize(&format!("<head>{run}{style}{run}{style}\t x ")).expect("within bounds");
    let sheets = out.html.matches("<style>").count();
    assert_eq!((sheets, out.html.ends_with("</style>x ")), (2, true));
    // Once through the first pass's list, where the tab and the space are a node of their own,
    // and once through the short one it leaves.
    let children = 2 * repeats + 4;
    assert_eq!(CHILDREN_MOVED.get(), children + 3);
}
