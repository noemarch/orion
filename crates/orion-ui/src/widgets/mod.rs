//! Local widget wrappers over the kit and the theme tokens (DESIGN.md §8).
//!
//! Each wrapper is a stateless `RenderOnce` element that fixes one product
//! pattern's geometry and identity rules: [`EmptyState`] is the kit's empty
//! state with Orion's id, debug selector and accessibility attributes
//! forwarded, [`Panel`] is the one panel surface every column shares,
//! [`FormField`] is the label/control/error anatomy of a form, [`ListRow`] is
//! the row shell of lists and trees, [`Segmented`] is the one segmented
//! control, [`StatusPill`] is the one agent-state indicator, and
//! [`TouchTarget`] is the documented 44px hit area around a smaller control.
//! Views compose these instead of hand-rolling the same chrome.

mod empty_state;
mod form_field;
mod list_row;
mod panel;
mod segmented;
mod status_pill;
mod touch_target;

pub use empty_state::EmptyState;
pub use form_field::FormField;
pub use list_row::ListRow;
pub use panel::Panel;
pub use segmented::{Segment, Segmented};
pub use status_pill::StatusPill;
pub use touch_target::TouchTarget;
