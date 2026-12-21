//! [`ListRow`]: the one row shell for lists and trees (DESIGN.md §8).
//!
//! A row is a leading mark slot, a title with optional supporting metadata, and
//! a trailing state lane, at a minimum touch-target height on the card radius.
//! Selection is a neutral fill on the row's own surface - never a leading rail
//! or a one-sided border - and a selected row does not repaint on hover.
//!
//! The wrapper owns a `Stateful<Div>` root rather than the kit's `ListItem`
//! because the kit item wraps its children in an inner row: the sidebar's rows
//! are columns that position an absolute focus ring against the row itself, and
//! that structure cannot survive the extra layer. `ListRow` keeps the same
//! interactivity contract (`InteractiveElement` / `StatefulInteractiveElement`)
//! so ids, debug selectors, aria attributes and click handlers forward to the
//! root unchanged.

use crate::theme::{Theme, TOUCH_TARGET_PX};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::test::TestSupportExt as _;
use gpui_kit::{
    div, px, AnyElement, App, ClickEvent, Div, ElementId, InteractiveElement, Interactivity,
    IntoElement, ParentElement, RenderOnce, SharedString, Stateful, StatefulInteractiveElement,
    StyleRefinement, Styled, Window,
};

/// The row's activation handler, boxed so the row stays one concrete type.
type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// A list or tree row: leading mark, title and metadata, trailing lane.
#[derive(IntoElement)]
pub struct ListRow {
    root: Stateful<Div>,
    leading: Option<AnyElement>,
    title: Option<SharedString>,
    meta: Option<SharedString>,
    trailing: Option<AnyElement>,
    selected: bool,
    on_click: Option<ClickHandler>,
    test_support: bool,
}

impl ListRow {
    /// A row at the touch-target minimum height on the card radius. The id
    /// names the root element, so queries and click handlers keep addressing
    /// the row itself.
    pub fn new(id: impl Into<ElementId>) -> Self {
        let theme = Theme::current();
        Self {
            root: div()
                .id(id)
                .flex()
                .flex_row()
                .items_center()
                .gap(px(theme.space_2()))
                .min_h(px(TOUCH_TARGET_PX))
                .w_full()
                .rounded(px(theme.radius_card()))
                .px(px(theme.space_2())),
            leading: None,
            title: None,
            meta: None,
            trailing: None,
            selected: false,
            on_click: None,
            test_support: false,
        }
    }

    /// The leading mark slot: an icon, a state dot, a status glyph.
    pub fn leading(mut self, leading: impl IntoElement) -> Self {
        self.leading = Some(leading.into_any_element());
        self
    }

    /// The row's primary text.
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Supporting text under the title, in the muted token.
    pub fn meta(mut self, meta: impl Into<SharedString>) -> Self {
        self.meta = Some(meta.into());
        self
    }

    /// The trailing state lane: a count, a badge, a control group.
    pub fn trailing(mut self, trailing: impl IntoElement) -> Self {
        self.trailing = Some(trailing.into_any_element());
        self
    }

    /// Paints the row's selected surface. Selection persists over hover.
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// The row's activation handler. Only a row with one shows hover feedback,
    /// so a static row never looks clickable.
    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }

    /// Registers the root for UI queries (the kit's `TestSupportExt`).
    pub fn test_support(mut self) -> Self {
        self.test_support = true;
        self
    }
}

impl Styled for ListRow {
    fn style(&mut self) -> &mut StyleRefinement {
        self.root.style()
    }
}

impl ParentElement for ListRow {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.root.extend(elements);
    }
}

impl InteractiveElement for ListRow {
    fn interactivity(&mut self) -> &mut Interactivity {
        self.root.interactivity()
    }
}

impl StatefulInteractiveElement for ListRow {}

impl RenderOnce for ListRow {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let theme = Theme::current();
        let has_slots = self.leading.is_some()
            || self.title.is_some()
            || self.meta.is_some()
            || self.trailing.is_some();
        let slots = has_slots.then(|| {
            let title = (self.title.is_some() || self.meta.is_some()).then(|| {
                div()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex()
                    .flex_col()
                    .when_some(self.title, |el, title| {
                        el.child(
                            div()
                                .truncate()
                                .text_size(px(theme.font_ui_body()))
                                .text_color(theme.text_primary())
                                .child(title),
                        )
                    })
                    .when_some(self.meta, |el, meta| {
                        el.child(
                            div()
                                .truncate()
                                .text_size(px(theme.font_ui_secondary()))
                                .text_color(theme.token_text_muted())
                                .child(meta),
                        )
                    })
            });
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(theme.space_2()))
                .w_full()
                .min_w(px(0.0))
                .when_some(self.leading, |el, leading| el.child(leading))
                .children(title)
                .when_some(self.trailing, |el, trailing| el.child(trailing))
        });

        let selected = self.selected;
        let clickable = self.on_click.is_some();
        let root = self
            .root
            .when(selected, |el| el.bg(theme.selected_bg()))
            .when(clickable, |el| {
                el.hover(move |style| {
                    if selected {
                        style
                    } else {
                        style.bg(theme.hover_bg())
                    }
                })
            })
            .when_some(self.on_click, |el, handler| el.on_click(handler))
            .children(slots);
        if self.test_support {
            root.test_support().into_any_element()
        } else {
            root.into_any_element()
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
            div().child(
                ListRow::new("list-row-smoke")
                    .debug_selector(|| "list-row-smoke".to_string())
                    .aria_label("smoke row")
                    .test_support()
                    .leading(div().child("mark"))
                    .title("Row title")
                    .meta("row meta")
                    .trailing(div().child("12"))
                    .selected(true)
                    .on_click(|_, _, _| {}),
            )
        }
    }

    orion_test!(
        fn list_row_forwards_identity_and_renders_slots(cx: &mut gpui_kit::TestAppContext) {
            let (_, cx) = cx.add_window_view(|_, _| Host);
            cx.update(|window, cx| window.render_frame(cx));
            assert!(cx.debug_bounds("list-row-smoke").is_some());
            assert!(cx.update(|window, _| window.try_find_by_label("smoke row").is_some()));
        }
    );
}
