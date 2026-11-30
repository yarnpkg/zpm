//! Colors of the terminal UI: the night palette of the website (and of the
//! web panel), or the colors of the terminal when `NO_COLOR` is set.

use cursive::style::{BorderStyle, Color, ColorStyle, Effect, Palette, PaletteColor, PaletteStyle, Style};
use cursive::theme::Theme;

use super::model::RunStatus;

#[derive(Debug, Clone, Copy)]
pub struct Colors {
    pub enabled: bool,

    /// Behind the cards
    pub background: Color,
    /// The cards the tasks and their output are shown on
    pub panel: Color,
    /// The cards of the dialogs, which show above the others
    pub raised: Color,
    pub fg: Color,
    pub dim: Color,
    pub mute: Color,
    pub line: Color,

    pub accent: Color,
    pub success: Color,
    pub warning: Color,
    pub danger: Color,

    pub selected: Color,
    pub selected_inactive: Color,

    pub status_bg: Color,
    pub status_fg: Color,
}

// The tokens of website/src/styles/theme.css, converted from OKLCH.
const NIGHT: Colors = Colors {
    enabled: true,

    background: Color::Rgb(6, 8, 22),
    panel: Color::Rgb(15, 19, 46),
    raised: Color::Rgb(24, 29, 66),
    fg: Color::Rgb(232, 236, 255),
    dim: Color::Rgb(168, 176, 212),
    mute: Color::Rgb(104, 114, 160),
    line: Color::Rgb(44, 49, 86),

    accent: Color::Rgb(164, 170, 255),
    success: Color::Rgb(110, 216, 137),
    warning: Color::Rgb(237, 187, 100),
    danger: Color::Rgb(253, 115, 109),

    selected: Color::Rgb(44, 41, 112),
    selected_inactive: Color::Rgb(27, 30, 66),

    status_bg: Color::Rgb(65, 58, 160),
    status_fg: Color::Rgb(255, 255, 255),
};

const TERMINAL: Colors = Colors {
    enabled: false,

    background: Color::TerminalDefault,
    panel: Color::TerminalDefault,
    raised: Color::TerminalDefault,
    fg: Color::TerminalDefault,
    dim: Color::TerminalDefault,
    mute: Color::TerminalDefault,
    line: Color::TerminalDefault,

    accent: Color::TerminalDefault,
    success: Color::TerminalDefault,
    warning: Color::TerminalDefault,
    danger: Color::TerminalDefault,

    selected: Color::TerminalDefault,
    selected_inactive: Color::TerminalDefault,

    status_bg: Color::TerminalDefault,
    status_fg: Color::TerminalDefault,
};

impl Colors {
    pub fn detect() -> Self {
        let no_color
            = std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty());

        if no_color {
            TERMINAL
        } else {
            NIGHT
        }
    }

    pub fn theme(&self) -> Theme {
        if !self.enabled {
            return Theme::terminal_default();
        }

        let mut palette
            = Palette::terminal_default();

        palette[PaletteColor::Background] = self.background;
        palette[PaletteColor::Shadow] = self.background;
        palette[PaletteColor::View] = self.panel;
        palette[PaletteColor::Primary] = self.fg;
        palette[PaletteColor::Secondary] = self.dim;
        palette[PaletteColor::Tertiary] = self.mute;
        palette[PaletteColor::TitlePrimary] = self.accent;
        palette[PaletteColor::TitleSecondary] = self.mute;
        palette[PaletteColor::Highlight] = self.status_bg;
        palette[PaletteColor::HighlightInactive] = self.selected_inactive;
        palette[PaletteColor::HighlightText] = self.status_fg;

        // Cursive highlights in reverse video by default, which turns the
        // colors of the selected labels into their background
        palette[PaletteStyle::Highlight] = ColorStyle::new(PaletteColor::HighlightText, PaletteColor::Highlight).into();
        palette[PaletteStyle::HighlightInactive] = ColorStyle::new(PaletteColor::Primary, PaletteColor::HighlightInactive).into();

        Theme {
            shadow: false,
            borders: BorderStyle::Simple,
            palette,
        }
    }

    /// The theme of the dialogs, whose views (the list of the runs, the
    /// text of the keys) draw on the color of their card.
    pub fn raised_theme(&self) -> Theme {
        let mut theme
            = self.theme();

        if self.enabled {
            theme.palette[PaletteColor::View] = self.raised;
        }

        theme
    }

    /// The theme of the scroll views: a solid thumb, which shows the same
    /// whatever the font, rather than the shade character cursive draws it
    /// with (the track is made invisible by `Quiet`).
    pub fn scroll_theme(&self) -> Theme {
        let mut theme
            = self.theme();

        // Cursive draws the thumb with these colors, in reverse video
        if self.enabled {
            theme.palette[PaletteColor::Highlight] = self.mute;
            theme.palette[PaletteColor::HighlightInactive] = self.mute;
            theme.palette[PaletteColor::HighlightText] = self.mute;
        }

        theme
    }

    /// The theme of the borders of the panels and dialogs: cursive draws them
    /// with the primary color, which is too bright for the hairlines of the
    /// web panel.
    pub fn border_theme(&self) -> Theme {
        let mut theme
            = self.theme();

        if self.enabled {
            theme.palette[PaletteColor::Primary] = self.line;
        }

        theme
    }

    /// Text in the given color, on whatever background is below.
    pub fn text(&self, color: Color) -> Style {
        ColorStyle::front(color).into()
    }

    pub fn bold(&self, color: Color) -> Style {
        Style::from(ColorStyle::front(color)).combine(Effect::Bold)
    }

    pub fn on(&self, front: Color, back: Color) -> Style {
        ColorStyle::new(front, back).into()
    }

    /// The row the selection is on; without colors, in reverse video.
    pub fn selection(&self, focused: bool) -> Style {
        if !self.enabled {
            return Effect::Reverse.into();
        }

        ColorStyle::back(if focused {self.selected} else {self.selected_inactive}).into()
    }

    pub fn status_bar(&self) -> Style {
        if !self.enabled {
            return Effect::Reverse.into();
        }

        self.on(self.status_fg, self.status_bg)
    }

    pub fn status(&self, status: Option<RunStatus>) -> Color {
        match status {
            None => self.mute,
            Some(RunStatus::Queued) => self.dim,
            Some(RunStatus::Running) => self.accent,
            Some(RunStatus::WarmingUp) => self.warning,
            Some(RunStatus::Live) | Some(RunStatus::Succeeded) => self.success,
            Some(RunStatus::Failed) => self.danger,
            Some(RunStatus::Cancelled) => self.mute,
        }
    }
}

/// The dot shown next to a task: filled while something happens or once it
/// happened, hollow for the tasks that didn't run.
pub fn status_glyph(status: Option<RunStatus>, tick: u64) -> &'static str {
    match status {
        None => "○",
        Some(RunStatus::Queued) => "◌",
        Some(status) if status.is_active() => ["●", "◉"][(tick % 2) as usize],
        Some(RunStatus::Failed) => "✕",
        Some(RunStatus::Cancelled) => "⊘",
        Some(_) => "●",
    }
}
