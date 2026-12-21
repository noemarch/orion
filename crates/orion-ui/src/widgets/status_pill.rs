//! [`StatusPill`]: the one agent-state indicator (DESIGN.md §8).
//!
//! A pill is a `DOT_SIZE_PX` dot plus the state word on neutral badge ground.
//! Both the word and the dot color come from [`crate::session_status`], the
//! single projection of `SessionState`, so the sidebar, the status bar and the
//! chat terminal row cannot disagree about what a state is called or painted.
//! The word stays beside the dot: color never carries state alone.
//!
//! An empty word renders the dot alone, for the dense slots where the row's
//! accessible name already carries the state. `.tone` overrides the dot color
//! where a surface deliberately paints a settled state muted.

use crate::session_status;
use crate::theme::{Theme, DOT_SIZE_PX};
use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::test::TestSupportExt as _;
use gpui_kit::{
    div, px, App, ElementId, InteractiveElement as _, IntoElement, ParentElement, RenderOnce, Rgba,
    Role, SharedString, StatefulInteractiveElement as _, StyleRefinement, Styled, Window,
};
use orion_core::session_state::SessionState;

/// A state dot with its word, on neutral badge ground.
#[derive(IntoElement)]
pub struct StatusPill {
    id: Option<ElementId>,
    debug_selector: Option<SharedString>,
    aria_label: Option<SharedString>,
    role: Option<Role>,
    test_support: bool,
    tone: Rgba,
    word: SharedString,
    style: StyleRefinement,
}

impl StatusPill {
    /// The pill for a session state: the shared word and the shared color,
    /// with the pulse applied while the state is working or waiting.
    pub fn from_state(state: SessionState, theme: &Theme, pulse: u32) -> Self {
        Self::new(session_status::badge_color(state, theme, pulse))
            .word(session_status::badge_word(state))
    }

    /// A dot in the given tone with no word yet; [`Self::word`] adds one.
    pub fn new(tone: impl Into<Rgba>) -> Self {
        Self {
            id: None,
            debug_selector: None,
            aria_label: None,
            role: None,
            test_support: false,
            tone: tone.into(),
            word: SharedString::default(),
            style: StyleRefinement::default(),
        }
    }

    /// The word beside the dot. An empty word renders the dot alone while an
    /// explicit accessible name can still carry the state.
    pub fn word(mut self, word: impl Into<SharedString>) -> Self {
        self.word = word.into();
        self
    }

    /// Paints the dot in another tone, for a surface that deliberately mutes a
    /// settled state.
    pub fn tone(mut self, tone: impl Into<Rgba>) -> Self {
        self.tone = tone.into();
        self
    }

    /// The element id the root registers.
    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// The selector the root registers for test queries.
    pub fn debug_selector(mut self, selector: impl FnOnce() -> String) -> Self {
        self.debug_selector = Some(selector().into());
        self
    }

    /// The accessible name the root exposes.
    pub fn aria_label(mut self, label: impl Into<SharedString>) -> Self {
        self.aria_label = Some(label.into());
        self
    }

    /// The accessibility role the root exposes.
    pub fn role(mut self, role: Role) -> Self {
        self.role = Some(role);
        self
    }

    /// Registers the root for UI queries (the kit's `TestSupportExt`).
    pub fn test_support(mut self) -> Self {
        self.test_support = true;
        self
    }
}

impl Styled for StatusPill {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for StatusPill {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let theme = Theme::current();
        let show_word = !self.word.is_empty();
        let dot = div()
            .size(px(DOT_SIZE_PX))
            .rounded_full()
            .bg(self.tone)
            .flex_none();
        let content = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(theme.space_1()))
            .when(show_word, |el| {
                el.px(px(theme.space_1()))
                    .py(px(2.0))
                    .rounded_full()
                    .bg(theme.badge_bg)
                    .child(
                        div()
                            .text_size(px(theme.font_ui_secondary()))
                            .text_color(theme.text_primary())
                            .child(self.word),
                    )
            })
            .child(dot)
            .refine_style(&self.style);

        debug_assert!(
            (self.aria_label.is_none() && self.role.is_none()) || self.id.is_some(),
            "StatusPill::aria_label and ::role need an id to register on"
        );
        let mut root = content;
        if let Some(selector) = self.debug_selector {
            root = root.debug_selector(move || selector.to_string());
        }
        match (self.id, self.test_support) {
            (Some(id), true) => root
                .id(id)
                .when_some(self.role, |el, role| el.role(role))
                .when_some(self.aria_label, |el, label| el.aria_label(label))
                .test_support()
                .into_any_element(),
            (Some(id), false) => root
                .id(id)
                .when_some(self.role, |el, role| el.role(role))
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
    use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
    use gpui_kit::{Context, Render};

    struct Host;

    impl Render for Host {
        fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
            let theme = Theme::current();
            div().child(
                StatusPill::from_state(SessionState::Running, &theme, 0)
                    .id("status-pill-smoke")
                    .debug_selector(|| "status-pill-smoke".to_string())
                    .aria_label("Working")
                    .test_support(),
            )
        }
    }

    orion_test!(
        fn status_pill_renders_the_shared_state_word(cx: &mut gpui_kit::TestAppContext) {
            let (_, cx) = cx.add_window_view(|_, _| Host);
            cx.update(|window, cx| window.render_frame(cx));
            assert!(cx.debug_bounds("status-pill-smoke").is_some());
            assert!(cx.update(|window, _| window.try_find_by_label("Working").is_some()));
        }
    );
}
