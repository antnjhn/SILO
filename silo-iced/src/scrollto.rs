//! Keep the focused row of a page list in view.
//!
//! The reference's `js/pagescroll.js` scrolls the page list so the focused row
//! stays visible. Iced has no "scroll to this widget", so this walks the widget
//! tree twice: one pass records the row's bounds, the second asks the page's
//! scrollable for the offset that brings the row inside the viewport. Two passes
//! are needed because a widget's own callback runs before its children's.

use iced::advanced::widget::operation::scrollable::{AbsoluteOffset, Scrollable};
use iced::advanced::widget::{Id, Operation};
use iced::{Rectangle, Task, Vector};
use std::sync::{Arc, Mutex};

/// The id of the page screens' scroll region.
pub const PAGE_SCROLL: &str = "page-scroll";

/// The id of one row of a page list.
pub fn row_id(index: usize) -> Id {
    Id::from(format!("page-row-{index}"))
}

/// The margin kept above and below the focused row, so it never sits on the
/// edge of the viewport.
const MARGIN: f32 = 12.0;

/// The scroll offset that brings `row` inside `view`, or `None` when the row is
/// already there. `translation` is the scrollable's current offset, and both
/// rectangles are in window coordinates.
pub fn offset_for(view: Rectangle, row: Rectangle, translation: f32) -> Option<f32> {
    let top = view.y + MARGIN;
    let bottom = view.y + view.height - MARGIN;
    if row.y < top {
        Some((translation - (top - row.y)).max(0.0))
    } else if row.y + row.height > bottom {
        Some(translation + (row.y + row.height - bottom))
    } else {
        None
    }
}

/// Pass one: where the row is on screen.
struct FindRow {
    row: Id,
    found: Arc<Mutex<Option<Rectangle>>>,
}

impl<T> Operation<T> for FindRow {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
        operate(self);
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(&self.row)
            && let Ok(mut slot) = self.found.lock()
        {
            *slot = Some(bounds);
        }
    }
}

/// Pass two: move the page's scroll region so the row is inside it.
struct ScrollToRow {
    scroll: Id,
    found: Arc<Mutex<Option<Rectangle>>>,
}

impl<T> Operation<T> for ScrollToRow {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
        operate(self);
    }

    fn scrollable(
        &mut self,
        id: Option<&Id>,
        bounds: Rectangle,
        _content_bounds: Rectangle,
        translation: Vector,
        state: &mut dyn Scrollable,
    ) {
        if id != Some(&self.scroll) {
            return;
        }
        let row = self.found.lock().ok().and_then(|slot| *slot);
        let Some(row) = row else {
            return;
        };
        if let Some(y) = offset_for(bounds, row, translation.y) {
            state.scroll_to(AbsoluteOffset {
                x: None,
                y: Some(y),
            });
        }
    }
}

/// A task that scrolls the page list so row `index` is visible.
pub fn into_view<M: Send + 'static>(index: usize) -> Task<M> {
    let found = Arc::new(Mutex::new(None));
    let find = FindRow {
        row: row_id(index),
        found: Arc::clone(&found),
    };
    let scroll = ScrollToRow {
        scroll: Id::new(PAGE_SCROLL),
        found,
    };
    Task::batch([
        iced::advanced::widget::operate(find),
        iced::advanced::widget::operate(scroll),
    ])
}

#[cfg(test)]
mod tests {
    use super::offset_for;
    use iced::Rectangle;

    fn view() -> Rectangle {
        Rectangle {
            x: 0.0,
            y: 100.0,
            width: 600.0,
            height: 400.0,
        }
    }

    fn row(y: f32) -> Rectangle {
        Rectangle {
            x: 0.0,
            y,
            width: 600.0,
            height: 50.0,
        }
    }

    #[test]
    fn a_row_inside_the_view_does_not_move_it() {
        assert_eq!(offset_for(view(), row(200.0), 0.0), None);
    }

    #[test]
    fn a_row_below_the_view_scrolls_down_by_the_overlap() {
        // The row ends at 620, the view ends at 488 (500 - 12 margin).
        assert_eq!(offset_for(view(), row(570.0), 0.0), Some(132.0));
    }

    #[test]
    fn a_row_above_the_view_scrolls_up_by_the_gap() {
        // The row starts at 80, the view's margin starts at 112.
        assert_eq!(offset_for(view(), row(80.0), 300.0), Some(268.0));
    }

    #[test]
    fn the_top_of_the_list_never_scrolls_past_zero() {
        assert_eq!(offset_for(view(), row(0.0), 5.0), Some(0.0));
    }
}
