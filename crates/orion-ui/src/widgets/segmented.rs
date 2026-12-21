//! [`Segmented`]: the one segmented control (DESIGN.md §8).
//!
//! A row of kit [`Button`]s at one kit size, one per segment, with each
//! segment's selected state exposed on the button itself -- the control that
//! takes focus -- instead of on a wrapper `div`. Every segmented choice in the
//! shell (lens, right-column mode, diff scope) renders through this widget, so
//! identical switches keep identical geometry, states and semantics.
//!
//! The wrapper root carries the group's element id and accessible label, so a
//! migrated site keeps the selector and the name its tests and readers use.

use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Selectable, Sizable};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::test::TestSupportExt as _;
use gpui_kit::{
    div, App, ClickEvent, Div, ElementId, InteractiveElement, Interactivity, IntoElement,
    ParentElement, RenderOnce, SharedString, Stateful, StatefulInteractiveElement, StyleRefinement,
    Styled, Window,
};

/// What a segment runs when it is clicked.
type OnClick = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// One segment of a [`Segmented`]: the id it is addressed by, its visible
/// label, and whether it is the current choice.
pub struct Segment {
    id: ElementId,
    label: SharedString,
    selected: bool,
    tooltip: Option<SharedString>,
    on_click: Option<OnClick>,
}

impl Segment {
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            selected: false,
            tooltip: None,
            on_click: None,
        }
    }

    /// Whether this segment is the current choice. The state is painted and
    /// exposed as `aria-selected` on the segment's own button.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// A short explanation shown on hover, for a segment whose meaning or
    /// shortcut is not obvious from its label.
    pub fn tooltip(mut self, tooltip: impl Into<SharedString>) -> Self {
        self.tooltip = Some(tooltip.into());
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

/// The shared segmented control: one silhouette, one size, one selected state
/// per group, on the focusable segment.
#[derive(IntoElement)]
pub struct Segmented {
    root: Stateful<Div>,
    segments: Vec<Segment>,
}

impl Segmented {
    /// A segmented control whose root is named `id`.
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            root: div().id(id).flex().flex_row().items_center().gap_1(),
            segments: Vec::new(),
        }
    }

    pub fn segment(mut self, segment: Segment) -> Self {
        self.segments.push(segment);
        self
    }

    pub fn segments(mut self, segments: impl IntoIterator<Item = Segment>) -> Self {
        self.segments.extend(segments);
        self
    }
}

impl Styled for Segmented {
    fn style(&mut self) -> &mut StyleRefinement {
        self.root.style()
    }
}

impl InteractiveElement for Segmented {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.root.interactivity()
    }
}

impl StatefulInteractiveElement for Segmented {}

impl RenderOnce for Segmented {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let mut root = self.root.test_support();
        for segment in self.segments {
            let mut button = Button::new(segment.id)
                .label(segment.label)
                .ghost()
                .small()
                .selected(segment.selected)
                .aria_selected(segment.selected)
                .when_some(segment.tooltip, |button, tooltip| button.tooltip(tooltip));
            if let Some(handler) = segment.on_click {
                button = button.on_click(move |event, window, cx| handler(event, window, cx));
            }
            root = root.child(button);
        }
        root
    }
}
