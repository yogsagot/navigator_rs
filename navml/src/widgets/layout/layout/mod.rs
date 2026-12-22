//! What every layout container has in common: it places its children.

#[allow(clippy::module_inception)]
pub mod layout;

pub use layout::{BASIS, GROW, JUSTIFY, Layout, LinearPlan, Plan, Rect, distribute, hint};
