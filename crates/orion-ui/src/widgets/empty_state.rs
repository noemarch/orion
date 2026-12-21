//! [`EmptyState`]: the kit's empty state with Orion identity forwarding.
//!
//! The kit owns the empty-state anatomy (`Empty`, `EmptyHeader`, `EmptyTitle`,
//! `EmptyDescription`); this wrapper adds the one thing it lacks: a root that
//! carries the view's element id, debug selector, accessible label and
//! test-support registration, so a migrated site keeps the selector its tests
//! assert.

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::empty::{Empty, EmptyDescription, EmptyHeader, EmptyTitle};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::test::TestSupportExt as _;
use gpui_kit::{
    div, AnyElement, App, ElementId, InteractiveElement as _, IntoElement, ParentElement,
    RenderOnce, SharedString, StatefulInteractiveElement as _, StyleRefinement, Styled, Window,
};

/// An empty state: what is missing and the way out (DESIGN.md §8).
///
/// The title and description are the kit's own slots; `action` is the way out,
/// appended after them. Style refinements reach the kit's `Empty` root, so a
/// dense inline row can drop the default padding and dashed boundary while a
/// full-area state keeps them.
#[derive(IntoElement)]
pub struct EmptyState {
    id: Option<ElementId>,
    title: SharedString,
    description: SharedString,
    action: Option<AnyElement>,
    debug_selector: Option<SharedString>,
    aria_label: Option<SharedString>,
    test_support: bool,
    style: StyleRefinement,
}

impl EmptyState {
    /// What is missing (`title`) and why or what to do about it
    /// (`description`). An empty description renders no description slot.
    pub fn new(title: impl Into<SharedString>, description: impl Into<SharedString>) -> Self {
        Self {
            id: None,
            title: title.into(),
            description: description.into(),
            action: None,
            debug_selector: None,
            aria_label: None,
            test_support: false,
            style: StyleRefinement::default(),
        }
    }

    /// The way out: a button, a link row, or any control that opens the path
    /// the empty state names.
    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.action = Some(action.into_any_element());
        self
    }

    /// The element id the root registers.
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// The selector the root registers for test queries. Evaluated once, at
    /// build time, exactly like GPUI's own `debug_selector`.
    pub fn debug_selector(mut self, selector: impl FnOnce() -> String) -> Self {
        self.debug_selector = Some(selector().into());
        self
    }

    /// The accessible name the root exposes.
    pub fn aria_label(mut self, label: impl Into<SharedString>) -> Self {
        self.aria_label = Some(label.into());
        self
    }

    /// Registers the root for UI queries (the kit's `TestSupportExt`).
    pub fn test_support(mut self) -> Self {
        self.test_support = true;
        self
    }
}

impl Styled for EmptyState {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for EmptyState {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let title = (!self.title.is_empty()).then(|| EmptyTitle::new().child(self.title));
        let description =
            (!self.description.is_empty()).then(|| EmptyDescription::new().child(self.description));
        let header = (title.is_some() || description.is_some()).then(|| {
            EmptyHeader::new()
                .when_some(title, |header, title| header.title(title))
                .when_some(description, |header, description| {
                    header.description(description)
                })
        });
        let empty = Empty::new()
            .when_some(header, |empty, header| empty.header(header))
            .when_some(self.action, |empty, action| empty.child(action))
            .refine_style(&self.style);

        // The kit root is the content; the wrapper owns identity. The
        // `Stateful` wrapper is entered only when an id is given, so each
        // branch is normalised to one element type. An accessible name
        // identifies an element, so it registers with the id.
        debug_assert!(
            self.aria_label.is_none() || self.id.is_some(),
            "EmptyState::aria_label needs an id to register on"
        );
        let mut root = div().flex().flex_col().child(empty);
        if let Some(selector) = self.debug_selector {
            root = root.debug_selector(move || selector.to_string());
        }
        match (self.id, self.test_support) {
            (Some(id), true) => root
                .id(id)
                .when_some(self.aria_label, |el, label| el.aria_label(label))
                .test_support()
                .into_any_element(),
            (Some(id), false) => root
                .id(id)
                .when_some(self.aria_label, |el, label| el.aria_label(label))
                .into_any_element(),
            (None, true) => root.test_support().into_any_element(),
            (None, false) => root.into_any_element(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orion_test;
    use gpui_kit::component::button::Button;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{Context, Render};

    struct Host;

    impl Render for Host {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            div().child(
                EmptyState::new("No panes", "Open a pane to begin.")
                    .id("empty-state-smoke")
                    .debug_selector(|| "empty-state-smoke".to_string())
                    .aria_label("no panes")
                    .test_support()
                    .action(
                        Button::new("empty-state-smoke-action")
                            .label("New pane")
                            .debug_selector(|| "empty-state-smoke-action".to_string()),
                    ),
            )
        }
    }

    orion_test!(
        fn empty_state_forwards_identity_and_action(cx: &mut gpui_kit::TestAppContext) {
            let (_, cx) = cx.add_window_view(|_, _| Host);
            cx.update(|window, cx| window.render_frame(cx));
            assert!(cx.debug_bounds("empty-state-smoke").is_some());
            assert!(cx.debug_bounds("empty-state-smoke-action").is_some());
        }
    );
}
