use gpui_kit::{Hsla, WindowAppearance, rgba};

/// Color palette for chrome and Markdown syntax tokens, adapted from OS appearance.
#[derive(Debug, Clone, Copy)]
pub struct EditorTheme {
    pub is_dark: bool,
    pub window_bg: Hsla,
    pub chrome_bg: Hsla,
    pub tab_active_bg: Hsla,
    pub tab_hover_bg: Hsla,
    pub border: Hsla,
    pub fg: Hsla,
    pub fg_muted: Hsla,
    pub gutter_fg: Hsla,
    pub gutter_active_fg: Hsla,
    pub active_line_bg: Hsla,
    pub selection_bg: Hsla,
    pub match_bg: Hsla,
    pub match_active_bg: Hsla,
    pub caret: Hsla,
    pub accent: Hsla,
    // Markdown syntax roles
    pub syn_heading: Hsla,
    pub syn_marker: Hsla,
    pub syn_emphasis: Hsla,
    pub syn_code: Hsla,
    pub syn_link: Hsla,
    pub syn_quote: Hsla,
    pub syn_fence: Hsla,
    pub syn_math: Hsla,
}

impl EditorTheme {
    pub fn from_appearance(appearance: WindowAppearance) -> Self {
        match appearance {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Self::dark(),
            WindowAppearance::Light | WindowAppearance::VibrantLight => Self::light(),
        }
    }

    pub fn dark() -> Self {
        Self {
            is_dark: true,
            window_bg: rgba(0x181a1eff).into(),
            chrome_bg: rgba(0x121417ff).into(),
            tab_active_bg: rgba(0x181a1eff).into(),
            tab_hover_bg: rgba(0x202328ff).into(),
            border: rgba(0x2b2f36ff).into(),
            fg: rgba(0xdbe0e8ff).into(),
            fg_muted: rgba(0x8a93a3ff).into(),
            gutter_fg: rgba(0x555d6bff).into(),
            gutter_active_fg: rgba(0xb4bccaff).into(),
            active_line_bg: rgba(0x20242bff).into(),
            selection_bg: rgba(0x264f7888).into(),
            match_bg: rgba(0x9e6a0366).into(),
            match_active_bg: rgba(0xd29922aa).into(),
            caret: rgba(0xe6edf3ff).into(),
            accent: rgba(0x58a6ffff).into(),
            syn_heading: rgba(0x79c0ffff).into(),
            syn_marker: rgba(0x6e7681ff).into(),
            syn_emphasis: rgba(0xffa657ff).into(),
            syn_code: rgba(0x7ee787ff).into(),
            syn_link: rgba(0x58a6ffff).into(),
            syn_quote: rgba(0x8b949eff).into(),
            syn_fence: rgba(0xd2a8ffff).into(),
            syn_math: rgba(0xf2cc60ff).into(),
        }
    }

    pub fn light() -> Self {
        Self {
            is_dark: false,
            window_bg: rgba(0xffffffff).into(),
            chrome_bg: rgba(0xf3f4f6ff).into(),
            tab_active_bg: rgba(0xffffffff).into(),
            tab_hover_bg: rgba(0xe9ebeeff).into(),
            border: rgba(0xd8dde4ff).into(),
            fg: rgba(0x1f2328ff).into(),
            fg_muted: rgba(0x59636eff).into(),
            gutter_fg: rgba(0x8c959fff).into(),
            gutter_active_fg: rgba(0x24292fff).into(),
            active_line_bg: rgba(0xf6f8faff).into(),
            selection_bg: rgba(0xadd6ff88).into(),
            match_bg: rgba(0xfaf08988).into(),
            match_active_bg: rgba(0xf6ad55aa).into(),
            caret: rgba(0x1f2328ff).into(),
            accent: rgba(0x0969daff).into(),
            syn_heading: rgba(0x0550aeff).into(),
            syn_marker: rgba(0x8c959fff).into(),
            syn_emphasis: rgba(0x953800ff).into(),
            syn_code: rgba(0x116329ff).into(),
            syn_link: rgba(0x0969daff).into(),
            syn_quote: rgba(0x57606aff).into(),
            syn_fence: rgba(0x6639baff).into(),
            syn_math: rgba(0x7d4e00ff).into(),
        }
    }

    pub fn token_color(self, kind: crate::highlight::TokenKind) -> Hsla {
        use crate::highlight::TokenKind;
        match kind {
            TokenKind::Heading => self.syn_heading,
            TokenKind::Marker => self.syn_marker,
            TokenKind::Emphasis | TokenKind::Strong => self.syn_emphasis,
            TokenKind::Code => self.syn_code,
            TokenKind::Link => self.syn_link,
            TokenKind::Quote => self.syn_quote,
            TokenKind::Fence => self.syn_fence,
            TokenKind::Math => self.syn_math,
        }
    }
}
