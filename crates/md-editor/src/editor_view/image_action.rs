use super::*;
use crate::image_cache::ParsedImage;
use gpui_kit::{ContentMask, Hsla, PathBuilder, TruncateFrom};

const INSET: f32 = 4.;
const ICON: f32 = 14.;
const GAP: f32 = 6.;

pub(super) struct ImageAction {
    line: ShapedLine,
    icon_color: Hsla,
    clickable: bool,
    pub width: Pixels,
}

impl EditorCanvas {
    pub(super) fn image_action(
        &self,
        img: &ParsedImage,
        state: &ImageLookup,
        font: &Font,
        available: Pixels,
        window: &Window,
        cx: &App,
    ) -> ImageAction {
        let theme = self.theme;
        let (action, icon_color) = match state {
            ImageLookup::Deferred => ("Load image", theme.fg_muted),
            ImageLookup::Loading => ("Loading…", theme.fg_muted),
            ImageLookup::Failed(_) => ("Retry", theme.diff_remove),
            ImageLookup::Loaded(_) => unreachable!(),
        };
        let clickable = !matches!(state, ImageLookup::Loading);
        let label = if img.alt.trim().is_empty() {
            img.url.split(['?', '#']).next().unwrap_or_default()
        } else {
            img.alt.trim()
        };
        let mut text = action.to_owned();
        let mut append_detail = |detail: &str| {
            if detail.is_empty() {
                return;
            }
            text.push_str("  ·  ");
            let mut chars = detail.chars().map(|c| if c.is_control() { ' ' } else { c });
            text.extend(chars.by_ref().take(80));
            if chars.next().is_some() {
                text.push('…');
            }
        };
        if let ImageLookup::Failed(reason) = state {
            append_detail(reason);
        }
        append_detail(label);
        let muted = TextRun {
            len: text.len() - action.len(),
            font: font.clone(),
            color: theme.fg_muted,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let runs = [
            TextRun {
                len: action.len(),
                color: if clickable { theme.fg } else { theme.fg_muted },
                ..muted.clone()
            },
            muted,
        ];
        let font_size = px((self.font_size - 1.).max(10.));
        let chrome = px(INSET * 2. + ICON + GAP);
        let limit = (available - chrome).min(font_size * 28.);
        let text = SharedString::from(text);
        let shape =
            |text, runs: &[TextRun]| window.text_system().shape_line(text, font_size, runs, None);
        let mut line = shape(text.clone(), &runs);
        if line.width > limit {
            let (text, runs) = cx
                .text_system()
                .line_wrapper(font.clone(), font_size)
                .truncate_line(text, limit, "…", &runs, TruncateFrom::End);
            line = shape(text, &runs);
        }
        ImageAction {
            width: (line.width + chrome).min(available),
            line,
            icon_color,
            clickable,
        }
    }
}

impl ImageAction {
    pub(super) fn paint(
        &self,
        origin: Point<Pixels>,
        height: Pixels,
        theme: EditorTheme,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Bounds<Pixels>> {
        let bounds = Bounds {
            origin,
            size: size(self.width, height),
        };
        let hovered = self.clickable && bounds.contains(&window.mouse_position());
        if hovered {
            window.paint_quad(fill(bounds, theme.tab_hover_bg));
        }
        let icon = origin + point(px(INSET), (height - px(ICON)) * 0.5);
        let at = |x, y| icon + point(px(x), px(y));
        let mut path = PathBuilder::stroke(px(1.2));
        path.move_to(at(1., 2.));
        path.line_to(at(13., 2.));
        path.line_to(at(13., 12.));
        path.line_to(at(1., 12.));
        path.close();
        path.move_to(at(1., 10.));
        path.line_to(at(4., 7.));
        path.line_to(at(6., 9.));
        path.line_to(at(9.5, 5.5));
        path.line_to(at(13., 9.));
        if let Ok(path) = path.build() {
            window.paint_path(path, self.icon_color);
        }
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            let text = origin + point(px(INSET + ICON + GAP), px(0.));
            let _ = self
                .line
                .paint(text, height, TextAlign::Left, None, window, cx);
        });
        self.clickable.then_some(bounds)
    }
}
