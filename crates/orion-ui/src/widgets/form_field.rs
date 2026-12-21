//! [`FormField`]: the one field anatomy for forms (DESIGN.md §8).
//!
//! A field is a visible label, its control, and an optional error line, stacked
//! at the theme's `space_1` rhythm. The label is secondary UI text in the muted
//! token; the error line is danger text. The control is any element, so the
//! same wrapper carries an `Input`, a `Textarea`, a radio group or a composite
//! row, and the view keeps ownership of its `InputState`.
//!
//! An empty label renders no label row: an inline editor or a bare control can
//! use the wrapper for its shared column without inventing a caption.

use crate::theme::Theme;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    div, px, AnyElement, App, Entity, InteractiveElement as _, IntoElement, ParentElement,
    RenderOnce, SharedString, StyleRefinement, Styled, Window,
};

/// A labelled form control with an optional error line.
#[derive(IntoElement)]
pub struct FormField {
    label: SharedString,
    control: Option<AnyElement>,
    error: Option<SharedString>,
    debug_selector: Option<SharedString>,
    style: StyleRefinement,
}

impl FormField {
    /// A field around one kit `Input`, which is the common case.
    pub fn new(label: impl Into<SharedString>, input: &Entity<InputState>) -> Self {
        Self::label(label).control(Input::new(input))
    }

    /// Starts a field; [`Self::control`] supplies the control. An empty label
    /// renders no label row.
    pub fn label(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            control: None,
            error: None,
            debug_selector: None,
            style: StyleRefinement::default(),
        }
    }

    /// The control the label names: an input, a text area, a radio group, or
    /// any composed element.
    pub fn control(mut self, control: impl IntoElement) -> Self {
        self.control = Some(control.into_any_element());
        self
    }

    /// The validation line under the control. `None` renders nothing; a
    /// present message takes the place of any helper text.
    pub fn error(mut self, error: Option<impl Into<SharedString>>) -> Self {
        self.error = error.map(Into::into);
        self
    }

    /// The selector the root registers for test queries.
    pub fn debug_selector(mut self, selector: impl FnOnce() -> String) -> Self {
        self.debug_selector = Some(selector().into());
        self
    }
}

impl Styled for FormField {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for FormField {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let theme = Theme::current();
        let label = (!self.label.is_empty()).then(|| {
            div()
                .text_size(px(theme.font_ui_secondary()))
                .text_color(theme.token_text_muted())
                .child(self.label)
        });
        let error = self.error.map(|error| {
            div()
                .text_size(px(theme.font_ui_secondary()))
                .text_color(theme.danger_text)
                .child(error)
        });
        div()
            .flex()
            .flex_col()
            .gap(px(theme.space_1()))
            .when_some(label, |el, label| el.child(label))
            .when_some(self.control, |el, control| el.child(control))
            .when_some(error, |el, error| el.child(error))
            .when_some(self.debug_selector, |el, selector| {
                el.debug_selector(move || selector.to_string())
            })
            .refine_style(&self.style)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orion_test;
    use gpui_kit::component::input::InputState;
    use gpui_kit::test::TestWindowExt as _;
    use gpui_kit::{AppContext as _, Context, Render};

    struct Host;

    impl Render for Host {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Name"));
            div().child(
                FormField::new("Workspace name", &input)
                    .error(Some("Enter a name."))
                    .debug_selector(|| "form-field-smoke".to_string())
                    .w_full(),
            )
        }
    }

    orion_test!(
        fn form_field_renders_label_control_and_error(cx: &mut gpui_kit::TestAppContext) {
            let (_, cx) = cx.add_window_view(|_, _| Host);
            cx.update(|window, cx| window.render_frame(cx));
            assert!(cx.debug_bounds("form-field-smoke").is_some());
        }
    );
}
