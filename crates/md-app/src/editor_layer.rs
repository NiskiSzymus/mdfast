use super::WorkspaceView;
use gpui_kit::ParentElement;
use gpui_kit::{
    AppContext, Context, Entity, IntoElement, Render, StyleRefinement, Styled, WeakEntity, Window,
    div,
};
use md_editor::{EditorBuffer, EditorCanvas, RemoteImagePolicy, ViewMode};
use std::path::PathBuf;

// GPUI checks bounds, clipping, opacity and text style itself. Track the inputs
// to EditorCanvas that can change without altering those layout properties.
#[derive(PartialEq)]
struct PaintKey {
    id: u64,
    version: u64,
    generation: u64,
    path: Option<PathBuf>,
    mode: ViewMode,
    unselected: bool,
    selection: md_core::Selection,
    scroll: f64,
    wrap: bool,
    numbers: bool,
    font_size: f32,
    line_height: f32,
    dark: bool,
    caret: bool,
    query: String,
    case_sensitive: bool,
    regex: bool,
    active_match: Option<usize>,
    match_count: usize,
    image_policy: RemoteImagePolicy,
    policy_ready: bool,
}

impl PaintKey {
    fn new(tab: &EditorBuffer, dark: bool, caret: bool) -> Self {
        Self {
            id: tab.id,
            version: tab.doc.version(),
            generation: tab.paint_generation(),
            path: tab.doc.path().map(ToOwned::to_owned),
            mode: tab.view_mode,
            unselected: tab.live_line_unselected,
            selection: tab.doc.selection(),
            scroll: tab.scroll_y,
            wrap: tab.soft_wrap,
            numbers: tab.show_line_numbers,
            font_size: tab.font_size,
            line_height: tab.line_height,
            dark,
            caret,
            query: tab.find_query.clone(),
            case_sensitive: tab.find_case_sensitive,
            regex: tab.find_regex,
            active_match: tab.active_match,
            match_count: tab.find_matches.len(),
            image_policy: tab.remote_image_policy,
            policy_ready: tab.remote_image_policy_ready,
        }
    }
}

struct EditorLayer(WeakEntity<WorkspaceView>);

impl Render for EditorLayer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let canvas = self
            .0
            .update(cx, |view, _| {
                let theme = view.theme;
                let caret = !view.palette_open && !view.active_tab().read_only;
                EditorCanvas::from_buffer(view.active_tab_mut(), theme, caret)
            })
            .ok();
        div().size_full().children(canvas)
    }
}

pub(super) struct CachedEditor {
    key: PaintKey,
    layer: Entity<EditorLayer>,
}

impl WorkspaceView {
    pub(super) fn editor_layer(&mut self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tab = self.active_tab();
        let key = PaintKey::new(
            tab,
            self.theme.is_dark,
            !self.palette_open && !tab.read_only,
        );
        let layer = if let Some(cached) = &self.cached_editor
            && cached.key == key
        {
            cached.layer.clone()
        } else {
            let parent = cx.weak_entity();
            let layer = cx.new(|_| EditorLayer(parent));
            self.cached_editor = Some(CachedEditor {
                key,
                layer: layer.clone(),
            });
            layer
        };
        layer.cached(StyleRefinement::default().size_full())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn editor_key_tracks_changes_outside_document_version() {
        let mut tab = EditorBuffer::new(1, md_core::Document::new_empty());
        let key = PaintKey::new(&tab, false, true);
        assert!(key == PaintKey::new(&tab, false, true));
        assert!(key != PaintKey::new(&tab, true, true));
        assert!(key != PaintKey::new(&tab, false, false));
        tab.scroll_y = 1.;
        assert!(key != PaintKey::new(&tab, false, true));
        tab.scroll_y = 0.;
        tab.find_query.push('x');
        assert!(key != PaintKey::new(&tab, false, true));
        tab.find_query.clear();
        tab.toggle_soft_wrap();
        assert!(key != PaintKey::new(&tab, false, true));
    }
}
