use gpui_kit::{Hsla, WindowAppearance, rgba};

use crate::code_highlight::CodeTokenKind;
use crate::highlight::TokenKind;

/// Color palette for chrome, Markdown syntax, Live Preview cards, and code blocks.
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
    pub match_fg: Hsla,
    pub caret: Hsla,
    pub accent: Hsla,
    // Live Preview chrome
    pub code_bg: Hsla,
    pub inline_code_bg: Hsla,
    pub table_header_bg: Hsla,
    pub quote_bar: Hsla,
    pub checkbox_fg: Hsla,
    pub rule_color: Hsla,
    // Markdown syntax roles
    pub syn_heading: Hsla,
    pub syn_marker: Hsla,
    pub syn_emphasis: Hsla,
    pub syn_code: Hsla,
    pub syn_link: Hsla,
    pub syn_quote: Hsla,
    pub syn_fence: Hsla,
    pub syn_math: Hsla,
    // Fenced code syntax roles
    pub code_keyword: Hsla,
    pub code_string: Hsla,
    pub code_comment: Hsla,
    pub code_number: Hsla,
    pub code_type: Hsla,
    pub code_func: Hsla,
    pub diff_add: Hsla,
    pub diff_remove: Hsla,
    pub diff_header: Hsla,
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
            match_bg: rgba(0xc62828aa).into(),
            match_active_bg: rgba(0xe53935ff).into(),
            match_fg: rgba(0xffffffff).into(),
            caret: rgba(0xe6edf3ff).into(),
            accent: rgba(0x58a6ffff).into(),
            code_bg: rgba(0x1d2026ff).into(),
            inline_code_bg: rgba(0x272c35ff).into(),
            table_header_bg: rgba(0x22262eff).into(),
            quote_bar: rgba(0x4b5563ff).into(),
            checkbox_fg: rgba(0x58a6ffff).into(),
            rule_color: rgba(0x30363dff).into(),
            syn_heading: rgba(0x79c0ffff).into(),
            syn_marker: rgba(0x6e7681ff).into(),
            syn_emphasis: rgba(0xffa657ff).into(),
            syn_code: rgba(0x7ee787ff).into(),
            syn_link: rgba(0x58a6ffff).into(),
            syn_quote: rgba(0x8b949eff).into(),
            syn_fence: rgba(0xd2a8ffff).into(),
            syn_math: rgba(0xf2cc60ff).into(),
            code_keyword: rgba(0xff7b72ff).into(),
            code_string: rgba(0xa5d6ffff).into(),
            code_comment: rgba(0x768390ff).into(),
            code_number: rgba(0x79c0ffff).into(),
            code_type: rgba(0xffa657ff).into(),
            code_func: rgba(0xd2a8ffff).into(),
            diff_add: rgba(0x7ee787ff).into(),
            diff_remove: rgba(0xffa198ff).into(),
            diff_header: rgba(0x79c0ffff).into(),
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
            match_bg: rgba(0xe57373cc).into(),
            match_active_bg: rgba(0xd32f2fff).into(),
            match_fg: rgba(0xffffffff).into(),
            caret: rgba(0x1f2328ff).into(),
            accent: rgba(0x0969daff).into(),
            code_bg: rgba(0xf6f8faff).into(),
            inline_code_bg: rgba(0xebeff4ff).into(),
            table_header_bg: rgba(0xf0f3f6ff).into(),
            quote_bar: rgba(0xd0d7deff).into(),
            checkbox_fg: rgba(0x0969daff).into(),
            rule_color: rgba(0xd8dde4ff).into(),
            syn_heading: rgba(0x0550aeff).into(),
            syn_marker: rgba(0x8c959fff).into(),
            syn_emphasis: rgba(0x953800ff).into(),
            syn_code: rgba(0x116329ff).into(),
            syn_link: rgba(0x0969daff).into(),
            syn_quote: rgba(0x57606aff).into(),
            syn_fence: rgba(0x6639baff).into(),
            syn_math: rgba(0x7d4e00ff).into(),
            code_keyword: rgba(0xcf222eff).into(),
            code_string: rgba(0x0a3069ff).into(),
            code_comment: rgba(0x6e7781ff).into(),
            code_number: rgba(0x0550aeff).into(),
            code_type: rgba(0x953800ff).into(),
            code_func: rgba(0x6639baff).into(),
            diff_add: rgba(0x116329ff).into(),
            diff_remove: rgba(0x82071eff).into(),
            diff_header: rgba(0x0550aeff).into(),
        }
    }

    pub fn token_color(self, kind: TokenKind) -> Hsla {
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

    pub fn code_token_color(self, kind: CodeTokenKind) -> Hsla {
        match kind {
            CodeTokenKind::Keyword => self.code_keyword,
            CodeTokenKind::String => self.code_string,
            CodeTokenKind::Comment => self.code_comment,
            CodeTokenKind::Number => self.code_number,
            CodeTokenKind::Type => self.code_type,
            CodeTokenKind::Function => self.code_func,
            CodeTokenKind::Operator => self.fg_muted,
            CodeTokenKind::DiffAdd => self.diff_add,
            CodeTokenKind::DiffRemove => self.diff_remove,
            CodeTokenKind::DiffHeader => self.diff_header,
        }
    }
}
