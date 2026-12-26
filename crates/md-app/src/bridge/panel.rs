//! Native AI sidebar. The companion remains the authority for enabled actions.
use super::{Panel, WorkspaceView};
use crate::EditorTheme;
use gpui_kit::{
    AppContext, Context, Div, InteractiveElement, IntoElement, MouseButton, ParentElement,
    PathBuilder, Render, SharedString, StatefulInteractiveElement, Styled, Window, canvas, div,
    point, prelude::FluentBuilder, px,
};

#[derive(Clone, Copy)]
enum Icon {
    Close,
    Back,
    Previous,
    Next,
}

impl Icon {
    fn draw(self, theme: EditorTheme) -> impl IntoElement {
        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let at = |x, y| bounds.origin + point(px(x), px(y));
                let mut path = PathBuilder::stroke(px(1.4));
                match self {
                    Self::Close => {
                        path.move_to(at(3., 3.));
                        path.line_to(at(13., 13.));
                        path.move_to(at(3., 13.));
                        path.line_to(at(13., 3.));
                    }
                    Self::Back => {
                        path.move_to(at(8., 2.5));
                        path.line_to(at(2.5, 8.));
                        path.line_to(at(8., 13.5));
                        path.move_to(at(2.5, 8.));
                        path.line_to(at(14., 8.));
                    }
                    Self::Previous | Self::Next => {
                        let dx = if matches!(self, Self::Next) { 2. } else { -2. };
                        path.move_to(at(8. - dx, 4.));
                        path.line_to(at(8. + dx, 8.));
                        path.line_to(at(8. - dx, 12.));
                    }
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, theme.fg);
                }
            },
        )
        .size(px(16.))
    }
}

struct Hint(&'static str, EditorTheme);

impl Render for Hint {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(7.))
            .py(px(4.))
            .border_1()
            .border_color(self.1.border)
            .bg(self.1.window_bg)
            .text_color(self.1.fg)
            .text_size(px(12.))
            .child(self.0)
    }
}

fn icon_button(
    icon: Icon,
    hint: &'static str,
    enabled: bool,
    theme: EditorTheme,
    cx: &Context<WorkspaceView>,
    click: impl Fn(&mut WorkspaceView, &mut Context<WorkspaceView>) + 'static,
) -> impl IntoElement {
    div()
        .id(hint)
        .size(px(26.))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .when(!enabled, |el| el.opacity(0.35))
        .when(enabled, |el| {
            el.cursor_pointer()
                .hover(|s| s.bg(theme.tab_hover_bg))
                .tooltip(move |_, cx| cx.new(|_| Hint(hint, theme)).into())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |view, _, _, cx| click(view, cx)),
                )
        })
        .child(icon.draw(theme))
}

fn divider(theme: EditorTheme) -> Div {
    div().mx(px(12.)).my(px(5.)).h(px(1.)).bg(theme.border)
}

fn row(
    action: &str,
    label: &str,
    enabled: bool,
    theme: EditorTheme,
    cx: &Context<WorkspaceView>,
) -> impl IntoElement + use<> {
    let key = action.to_owned();
    let mut item = div()
        .id(SharedString::from(key.clone()))
        .px(px(12.))
        .py(px(5.))
        .text_color(if enabled { theme.fg } else { theme.fg_muted })
        .when(enabled, |el| {
            el.cursor_pointer()
                .hover(|s| s.bg(theme.tab_hover_bg))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |v, _, _, cx| v.bridge_action(key.clone(), cx)),
                )
        });
    if action == "comment"
        && let Some((title, shortcut)) = label.split_once(" · ")
    {
        item = item
            .flex()
            .items_center()
            .justify_between()
            .child(title.to_owned())
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(theme.fg_muted)
                    .child(shortcut.to_owned()),
            );
    } else {
        item = item.child(label.to_owned());
    }
    item
}

fn back_action(panel: &Panel) -> Option<&'static str> {
    if !panel.id.is_empty() || panel.buttons.iter().any(|(key, _)| key == "workspace") {
        Some("workspace")
    } else if panel.buttons.iter().any(|(key, _)| key == "config-open")
        && panel
            .buttons
            .iter()
            .any(|(key, _)| key.starts_with("config-add-") || key.starts_with("config-remove-"))
    {
        Some("config-open")
    } else {
        None
    }
}

const SNAPSHOT_ACTIONS: [(&str, &str); 3] = [
    ("compare", "Compare revisions"),
    ("columns", "Side by side"),
    ("revoke", "Stop sharing snapshot"),
];

fn body_actions(panel: &Panel) -> impl Iterator<Item = &(String, String)> {
    let back = back_action(panel);
    panel.buttons.iter().filter(move |(key, _)| {
        Some(key.as_str()) != back
            && !matches!(key.as_str(), "hide" | "detach")
            && !key.starts_with("restore-")
            && !SNAPSHOT_ACTIONS.iter().any(|(action, _)| key == action)
    })
}

// The companion supplies the restore keys in newest-first order.
fn selected_snapshot(panel: &Panel, index: usize) -> (usize, Option<&(String, String)>) {
    let mut snapshots = panel
        .buttons
        .iter()
        .filter(|(key, _)| key.starts_with("restore-"));
    let count = snapshots.clone().count();
    (count, snapshots.nth(index.min(count.saturating_sub(1))))
}

fn snapshot_controls(
    panel: &Panel,
    index: usize,
    theme: EditorTheme,
    cx: &Context<WorkspaceView>,
) -> Div {
    let mut section = div().child(divider(theme));
    for (action, label) in SNAPSHOT_ACTIONS {
        let enabled = panel.buttons.iter().any(|(key, _)| key == action);
        section = section.child(row(action, label, enabled, theme, cx));
    }
    let (count, selected) = selected_snapshot(panel, index);
    let index = index.min(count.saturating_sub(1));
    let (action, label) = selected
        .map(|(key, label)| (key.as_str(), label.as_str()))
        .unwrap_or(("restore", "Restore snapshot"));
    let restore = div()
        .flex()
        .items_center()
        .pr(px(6.))
        .child(
            div()
                .flex_1()
                .child(row(action, label, selected.is_some(), theme, cx)),
        )
        .child(icon_button(
            Icon::Previous,
            "Older snapshot",
            index + 1 < count,
            theme,
            cx,
            move |v, cx| {
                v.bridge.snapshot_index = index + 1;
                cx.notify();
            },
        ))
        .child(icon_button(
            Icon::Next,
            "Newer snapshot",
            index > 0,
            theme,
            cx,
            move |v, cx| {
                v.bridge.snapshot_index = index.saturating_sub(1);
                cx.notify();
            },
        ));
    section.child(restore)
}

impl WorkspaceView {
    pub fn bridge_panel(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let panel = self.bridge.panel.as_ref()?;
        let theme = self.theme;
        let document = !panel.id.is_empty();
        let back = back_action(panel);
        let header = div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .h(px(32.))
            .pr(px(4.))
            .border_b_1()
            .border_color(theme.border)
            .when_some(back, |el, action| {
                el.child(icon_button(
                    Icon::Back,
                    "Back",
                    true,
                    theme,
                    cx,
                    move |v, cx| v.bridge_action(action.into(), cx),
                ))
            })
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .pl(px(if back.is_some() { 2. } else { 12. }))
                    .text_size(px(11.))
                    .text_color(theme.fg_muted)
                    .child(if document {
                        "DOCUMENT REVIEW".into()
                    } else {
                        panel.heading.to_uppercase()
                    }),
            )
            .child(icon_button(
                Icon::Close,
                "Close panel",
                true,
                theme,
                cx,
                |v, cx| v.bridge_action("hide".into(), cx),
            ));

        let mut body = div()
            .id("bridge-content")
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .py(px(6.));
        if document {
            body = body.child(div().px(px(12.)).py(px(3.)).child(panel.heading.clone()));
        }
        // Document panels start with project, revision and sharing state.
        // Keep comments after the controls so new drafts don't move decisions.
        let info_lines = if document { 3 } else { panel.lines.len() };
        for line in panel.lines.iter().take(info_lines) {
            body = body.child(
                div()
                    .px(px(12.))
                    .py(px(2.))
                    .text_size(px(12.))
                    .text_color(theme.fg_muted)
                    .child(line.clone()),
            );
        }
        body = body.child(divider(theme));
        if let Some(input) = &self.bridge.comment {
            body = body
                .child(
                    div()
                        .px(px(12.))
                        .py(px(5.))
                        .text_color(theme.fg_muted)
                        .child("Comment · Enter to save, Esc to cancel"),
                )
                .child(
                    div()
                        .mx(px(12.))
                        .my(px(5.))
                        .p(px(6.))
                        .bg(theme.window_bg)
                        .border_1()
                        .border_color(theme.border)
                        .child(self.bridge.comment_edit.display(input)),
                )
                .child(row("save-comment", "Save draft", true, theme, cx));
        } else {
            for (key, label) in body_actions(panel) {
                if key == "config-toggle-plans" || key == "archive-toggle" {
                    body = body.child(divider(theme));
                }
                body = body.child(row(key, label, true, theme, cx));
            }
            if document {
                body = body.child(snapshot_controls(
                    panel,
                    self.bridge.snapshot_index,
                    theme,
                    cx,
                ));
            }
        }
        if panel.lines.len() > info_lines {
            body = body.child(divider(theme));
            for comment in panel.lines.iter().skip(info_lines) {
                body = body.child(
                    div()
                        .px(px(12.))
                        .py(px(4.))
                        .text_size(px(12.))
                        .child(comment.clone()),
                );
            }
        }
        let mut surface = div()
            .id("bridge-panel")
            .flex()
            .flex_col()
            .w(px(288.))
            .h_full()
            .bg(theme.chrome_bg)
            .border_l_1()
            .border_color(theme.border)
            .text_size(px(13.))
            .line_height(px(17.))
            .text_color(theme.fg)
            .child(header)
            .child(body);
        if self.bridge.comment.is_none() && panel.buttons.iter().any(|(key, _)| key == "detach") {
            surface = surface.child(
                div()
                    .border_t_1()
                    .border_color(theme.border)
                    .child(row("detach", "Detach", true, theme, cx)),
            );
        }
        Some(surface)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panel(keys: &[&str]) -> Panel {
        Panel {
            buttons: keys.iter().map(|&key| (key.into(), key.into())).collect(),
            ..Panel::default()
        }
    }

    fn actions(panel: &Panel) -> Vec<&str> {
        body_actions(panel).map(|(key, _)| key.as_str()).collect()
    }

    #[test]
    fn decisions_keep_their_order_when_sharing_and_history_change() {
        let decisions = ["comment", "changes", "approve", "approve-share", "reject"];
        let mut review = panel(&decisions);
        review.id = "doc".into();
        assert_eq!(back_action(&review), Some("workspace"));
        assert_eq!(actions(&review), decisions);
        assert_eq!(selected_snapshot(&review, 0), (0, None));
        review
            .buttons
            .extend(panel(&["hide", "revoke", "restore-1", "restore-0", "detach"]).buttons);
        review
            .buttons
            .splice(0..0, panel(&["compare", "columns"]).buttons);
        assert_eq!(actions(&review), decisions);
        let (count, latest) = selected_snapshot(&review, 0);
        assert_eq!(count, 2);
        assert_eq!(latest.unwrap().0, "restore-1");
        assert_eq!(selected_snapshot(&review, 1).1.unwrap().0, "restore-0");
    }

    #[test]
    fn back_navigates_without_duplicating_toolbar_actions() {
        let workspace = panel(&["config-open", "archive-list"]);
        assert_eq!(back_action(&workspace), None);
        assert_eq!(actions(&workspace), ["config-open", "archive-list"]);
        let confirm = panel(&["config-add-codex", "config-open"]);
        assert_eq!(back_action(&confirm), Some("config-open"));
        assert_eq!(actions(&confirm), ["config-add-codex"]);
        let history = panel(&["workspace", "archive-load-123"]);
        assert_eq!(back_action(&history), Some("workspace"));
        assert_eq!(actions(&history), ["archive-load-123"]);
    }

    #[test]
    fn pending_proposal_does_not_enable_decisions() {
        let proposal = panel(&[
            "compare", "columns", "take", "skip", "apply", "discard", "detach",
        ]);
        assert_eq!(actions(&proposal), ["take", "skip", "apply", "discard"]);
    }
}
