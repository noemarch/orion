//! [`Panel`]: the one panel surface every column shares (DESIGN.md §8).
//!
//! A panel is one tonal step over the window ground, a panel radius and a
//! hairline boundary, with an optional header row (title plus a menu for
//! secondary actions) and an optional body. It deliberately carries no shadow
//! at rest.
//!
//! The wrapper holds the root element, so all of GPUI's ordinary element
//! methods keep working on a panel: `Styled` sizing and text tokens,
//! `ParentElement` children, and `InteractiveElement` handlers such as
//! `track_focus`, `on_scroll` and `on_key_down`.

use crate::theme::{Theme, TOUCH_TARGET_PX};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::test::TestSupportExt as _;
use gpui_kit::{
    div, px, AnyElement, App, ElementId, FocusHandle, InteractiveElement, Interactivity,
    IntoElement, ParentElement, RenderOnce, SharedString, Stateful, StatefulInteractiveElement,
    StyleRefinement, Styled, Window,
};

/// A panel surface: one tonal step, a hairline boundary, and a header row
/// with a title and a menu for secondary actions.
#[derive(IntoElement)]
pub struct Panel {
    root: Stateful<gpui_kit::Div>,
    title: Option<SharedString>,
    menu: Option<AnyElement>,
    body: Option<AnyElement>,
    focus: Option<FocusHandle>,
    test_support: bool,
}

impl Panel {
    /// A panel on the theme's panel ground, with the panel radius and a
    /// hairline boundary. The id names the root element.
    pub fn new(id: impl Into<ElementId>) -> Self {
        let theme = Theme::current();
        Self {
            root: div()
                .id(id)
                .flex()
                .flex_col()
                .bg(theme.panel_bg())
                .rounded(px(theme.radius_panel()))
                .border_1()
                .border_color(theme.border_subtle()),
            title: None,
            menu: None,
            body: None,
            focus: None,
            test_support: false,
        }
    }

    /// The header's title. A panel with a title or a menu renders a header
    /// row; one with neither renders none.
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// The header's secondary actions, at the trailing edge.
    pub fn menu(mut self, menu: impl IntoElement) -> Self {
        self.menu = Some(menu.into_any_element());
        self
    }

    /// The panel's content, under the header.
    pub fn body(mut self, body: impl IntoElement) -> Self {
        self.body = Some(body.into_any_element());
        self
    }

    /// Tracks the given focus handle on the root.
    ///
    /// Stored and applied at render, after test-support registration when that
    /// is requested: the kit's observation records focus only when
    /// `track_focus` is called on the observed element itself.
    pub fn track_focus(mut self, focus_handle: &FocusHandle) -> Self {
        self.focus = Some(focus_handle.clone());
        self
    }

    /// Registers the root for UI queries (the kit's `TestSupportExt`).
    pub fn test_support(mut self) -> Self {
        self.test_support = true;
        self
    }
}

impl Styled for Panel {
    fn style(&mut self) -> &mut StyleRefinement {
        self.root.style()
    }
}

impl ParentElement for Panel {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.root.extend(elements);
    }
}

impl InteractiveElement for Panel {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.root.interactivity()
    }
}

impl StatefulInteractiveElement for Panel {}

impl RenderOnce for Panel {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let theme = Theme::current();
        let header = (self.title.is_some() || self.menu.is_some()).then(|| {
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(theme.space_2()))
                .h(px(TOUCH_TARGET_PX))
                .flex_shrink_0()
                .px(px(theme.space_2()))
                .children(self.title.map(|title| {
                    div()
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(theme.font_title()))
                        .text_color(theme.text_primary())
                        .child(title)
                }))
                .children(self.menu)
        });

        let root = self
            .root
            .when_some(header, |root, header| root.child(header))
            .when_some(self.body, |root, body| root.child(body));
        // Observation wraps the root before the focus binding is applied, so
        // the kit records which handle the element tracks.
        if self.test_support {
            match self.focus {
                Some(handle) => root.test_support().track_focus(&handle).into_any_element(),
                None => root.test_support().into_any_element(),
            }
        } else if let Some(handle) = self.focus {
            root.track_focus(&handle).into_any_element()
        } else {
            root.into_any_element()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orion_test;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{Context, Render};

    struct Host;

    impl Render for Host {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            Panel::new("panel-smoke")
                .debug_selector(|| "panel-smoke".to_string())
                .aria_label("smoke panel")
                .title("Panel title")
                .menu(
                    div()
                        .debug_selector(|| "panel-smoke-menu".to_string())
                        .child("menu"),
                )
                .body(
                    div()
                        .debug_selector(|| "panel-smoke-body".to_string())
                        .child("body"),
                )
                .w(px(240.0))
        }
    }

    orion_test!(
        fn panel_renders_header_menu_and_body(cx: &mut gpui_kit::TestAppContext) {
            let (_, cx) = cx.add_window_view(|_, _| Host);
            cx.update(|window, cx| window.render_frame(cx));
            assert!(cx.debug_bounds("panel-smoke").is_some());
            assert!(cx.debug_bounds("panel-smoke-menu").is_some());
            assert!(cx.debug_bounds("panel-smoke-body").is_some());
        }
    );
}
