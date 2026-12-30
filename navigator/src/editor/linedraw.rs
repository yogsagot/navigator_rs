//! Line drawing: DOS Navigator's `DrawLine` (`MICROED.PAS`).  Python's
//! `navigator/editor/linedraw.py`.
//!
//! The editor draws box lines a cell at a time.  A cell's character is chosen
//! from a 15-entry table by a four-bit mask of the arms it has -- up 1, right
//! 2, down 4, left 8, DN's `1 shl Dir` -- in one of four tables: single
//! strokes both ways, double both ways, or single one way and double the
//! other, so a new line meets an old one of the other weight with the right
//! junction.
//!
//! *Drawing* a cell gives it an arm towards each neighbour that reaches it
//! (the `…Contact` sets), one back the way the pen came and one the way it
//! goes.  *Erasing* blanks the cell and takes from each neighbour that is a
//! junction -- three arms or four, DN's `I in [7, 11, 13, 14, 15]` -- the arm
//! that pointed into it; a straight line or a corner beside it is left as it
//! stands.

/// The four tables, by mask; index 0 is unused, as DN's strings were
/// 1-based.  `Line00`: single both ways.
pub const SINGLE: &str = " │─└││┌├─┘─┴┐┤┬┼";
/// `Line11`: double both ways.
pub const DOUBLE: &str = " ║═╚║║╔╠═╝═╩╗╣╦╬";
/// `Line01`: single up and down, double across.
pub const SINGLE_V: &str = " │═╘││╒╞═╛═╧╕╡╤╪";
/// `Line10`: double up and down, single across.
pub const DOUBLE_V: &str = " ║─╙║║╓╟─╜─╨╖╢╥╫";

/// Which characters reach towards the cell beside them, in single strokes
/// and in double.
const UP_CONTACT: [&str; 2] = ["│├┼┤┌┬┐╞╪╡╒╤╕", "║╠╬╣╔╦╗╟╫╢╓╥╖"];
const DOWN_CONTACT: [&str; 2] = ["│├┼┤└┴┘╞╪╡╘╧╛", "║╠╬╣╚╩╝╟╫╢╙╨╜"];
const LEFT_CONTACT: [&str; 2] = ["─├┼┌└┬┴╟╫╓╙╥╨", "═╠╬╔╚╦╩╞╪╒╘╤╧"];
const RIGHT_CONTACT: [&str; 2] = ["─┤┼┐┘┬┴╢╫╖╜╥╨", "═╣╬╗╝╦╩╡╪╕╛╤╧"];

/// The directions, as DN numbered them: up, right, down, left.
pub const UP: usize = 0;
pub const RIGHT: usize = 1;
pub const DOWN: usize = 2;
pub const LEFT: usize = 3;

fn at(table: &str, mask: usize) -> char {
    table.chars().nth(mask).expect("a mask below 16")
}

/// `bit` when the neighbour reaches this cell, else nothing.
fn arm(reaches: bool, bit: usize) -> usize {
    if reaches { bit } else { 0 }
}

/// `GetV0`/`GetV1`: arms up and down to neighbours of `weight` that reach
/// this cell.
fn vertical(up: char, down: char, weight: usize) -> usize {
    arm(UP_CONTACT[weight].contains(up), 1) | arm(DOWN_CONTACT[weight].contains(down), 4)
}

/// `GetH0`/`GetH1`: arms left and right to neighbours of `weight` that reach
/// this cell.
fn horizontal(left: char, right: char, weight: usize) -> usize {
    arm(RIGHT_CONTACT[weight].contains(right), 2) | arm(LEFT_CONTACT[weight].contains(left), 8)
}

/// The character the pen leaves in a cell, moving `direction`, having come
/// from `came`.
///
/// The pen's weight sets the stroke along its way; across, a neighbour of
/// the other weight is met with the mixed table when none of its own weight
/// is.
pub fn drawn(
    [up, right, down, left]: [char; 4],
    double: bool,
    direction: usize,
    came: Option<usize>,
) -> char {
    let (own, other) = if double { (1, 0) } else { (0, 1) };
    let mut table = if double { DOUBLE } else { SINGLE };
    let mut across_v = vertical(up, down, own);
    let mut across_h = horizontal(left, right, own);
    if direction == RIGHT || direction == LEFT {
        if across_v == 0 {
            across_v = vertical(up, down, other);
            if across_v != 0 {
                table = if double { SINGLE_V } else { DOUBLE_V };
            }
        }
    } else if across_h == 0 {
        across_h = horizontal(left, right, other);
        if across_h != 0 {
            table = if double { DOUBLE_V } else { SINGLE_V };
        }
    }
    let mut mask = across_v | across_h | (1 << direction);
    if let Some(came) = came {
        mask |= 1 << came;
    }
    at(table, mask)
}

/// `Modify`: a junction `char` less its `arm` (a mask bit), or None to leave
/// it.
///
/// Only a junction of three arms or four is changed, and only if it has the
/// arm; one left with none is a blank.
pub fn without_arm(char: char, arm: usize) -> Option<char> {
    let (table, index) = [SINGLE, SINGLE_V, DOUBLE_V, DOUBLE]
        .into_iter()
        .find_map(|table| {
            table
                .chars()
                .skip(1)
                .position(|c| c == char)
                .map(|found| (table, found + 1))
        })?;
    if ![7, 11, 13, 14, 15].contains(&index) {
        return None;
    }
    let mask = index & !arm;
    if mask == index {
        return None;
    }
    Some(if mask == 0 { ' ' } else { at(table, mask) })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Python's `test_linedraw.py`, the model's half.
    #[test]
    fn the_pen_draws_its_way_and_turns_corners() {
        assert_eq!(drawn([' ', ' ', ' ', ' '], false, RIGHT, None), '─');
        assert_eq!(drawn([' ', ' ', ' ', '─'], false, DOWN, Some(LEFT)), '┐');
        assert_eq!(drawn([' ', ' ', ' ', ' '], true, DOWN, None), '║');
    }

    #[test]
    fn crossing_a_line_of_the_other_weight_makes_the_mixed_junction() {
        assert_eq!(drawn(['║', ' ', '║', ' '], false, RIGHT, Some(LEFT)), '╫');
        assert_eq!(drawn([' ', '─', ' ', '─'], true, DOWN, None), '╥');
    }

    #[test]
    fn erasing_takes_an_arm_off_a_junction_and_leaves_a_line_alone() {
        assert_eq!(without_arm('┼', 8), Some('├'));
        assert_eq!(without_arm('├', 2), Some('│'));
        assert_eq!(without_arm('─', 2), None);
        assert_eq!(without_arm('x', 2), None);
    }

    // Beyond Python's: what mutations showed uncaught.

    #[test]
    fn a_line_of_its_own_weight_is_crossed_with_a_cross() {
        assert_eq!(drawn(['│', ' ', '│', ' '], false, RIGHT, Some(LEFT)), '┼');
        assert_eq!(drawn([' ', '─', ' ', '─'], false, DOWN, Some(UP)), '┼');
        assert_eq!(drawn(['║', ' ', '║', ' '], true, LEFT, Some(RIGHT)), '╬');
    }

    #[test]
    fn going_left_across_the_other_weight_is_mixed_too() {
        assert_eq!(drawn(['║', ' ', '║', ' '], false, LEFT, Some(RIGHT)), '╫');
        assert_eq!(drawn(['│', ' ', '│', ' '], true, LEFT, Some(RIGHT)), '╪');
    }

    #[test]
    fn every_neighbour_that_reaches_the_cell_gives_it_an_arm() {
        // A neighbour's arm counts only if it points this way.
        assert_eq!(drawn(['│', ' ', ' ', ' '], false, RIGHT, None), '└');
        assert_eq!(drawn([' ', ' ', '│', ' '], false, RIGHT, None), '┌');
        assert_eq!(drawn([' ', ' ', ' ', '─'], false, UP, None), '┘');
        assert_eq!(drawn([' ', '─', ' ', ' '], false, UP, None), '└');
        assert_eq!(drawn(['─', ' ', ' ', ' '], false, RIGHT, None), '─');
    }

    #[test]
    fn a_junction_without_the_arm_or_of_mixed_weight() {
        assert_eq!(without_arm('├', 8), None);
        assert_eq!(without_arm('╫', 8), Some('╟'));
        assert_eq!(without_arm('╪', 1), Some('╤'));
        assert_eq!(without_arm('╬', 4), Some('╩'));
    }
}
