//! [`TouchTarget`]: a documented 44px hit area around a kit control.
//!
//! The control keeps the kit size its context chose -- type, padding, icon and
//! its own focus and keyboard behavior -- while this transparent wrapper
//! supplies the 44px pointer target. It is the same pattern the splitters use
//! in `files_view`/`diff_view`: the visible line stays thin while the hit area
//! meets `TOUCH_TARGET_PX`. A height override on the control itself would
//! change only its outer box and leave the type and padding of a smaller size
//! inside a taller slab; growing the wrapper instead keeps the control whole.
//!
//! Give the wrapper a pointer action only when the control inside has none.
//! A kit control that already handles a click also delivers it to the
//! wrapper's listener, so repeating the action there would run it twice; the
//! wrapper's job is the 44px layout region around the whole control, not a
//! second copy of its handler.

use crate::theme::{Theme, TOUCH_TARGET_PX};
use gpui_kit::test::TestSupportExt as _;
use gpui_kit::{
    div, px, AnyElement, App, Div, ElementId, InteractiveElement, Interactivity, IntoElement,
    ParentElement, RenderOnce, Stateful, StatefulInteractiveElement, StyleRefinement, Styled,
    Window,
};

/// A transparent 44px hit area centred on a smaller kit control.
#[derive(IntoElement)]
pub struct TouchTarget {
    root: Stateful<Div>,
    child: Option<AnyElement>,
}

impl TouchTarget {
    pub fn new(id: impl Into<ElementId>) -> Self {
        let theme = Theme::current();
        Self {
            root: div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .min_w(px(TOUCH_TARGET_PX))
                .min_h(px(TOUCH_TARGET_PX))
                .rounded(px(theme.radius_control())),
            child: None,
        }
    }

    /// The control the hit area surrounds.
    pub fn child(mut self, child: impl IntoElement) -> Self {
        self.child = Some(child.into_any_element());
        self
    }
}

impl Styled for TouchTarget {
    fn style(&mut self) -> &mut StyleRefinement {
        self.root.style()
    }
}

impl InteractiveElement for TouchTarget {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.root.interactivity()
    }
}

impl StatefulInteractiveElement for TouchTarget {}

impl RenderOnce for TouchTarget {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let root = self.root.test_support();
        match self.child {
            Some(child) => root.child(child).into_any_element(),
            None => root.into_any_element(),
        }
    }
}
