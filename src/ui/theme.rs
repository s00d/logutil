//! Colours. Except for one accent colour, they always mean something.

use crate::blocks::table::Tone;
use ratatui::style::{Color, Modifier, Style};

#[derive(Clone, Copy)]
pub struct Theme {
    pub text: Style,
    pub dim: Style,
    pub border: Style,
    pub accent: Style,
    /// The selected line in an active list and in an inactive one.
    pub selected: Style,
    pub parked: Style,
    pub good: Style,
    pub moved: Style,
    pub warn: Style,
    pub bad: Style,
    pub mark: Style,
    /// Five steps of brightness of the heatmap.
    pub heat: [Style; 5],
    pub colours: bool,
}

impl Theme {
    pub fn detect() -> Self {
        let set = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
        if set("NO_COLOR") {
            return Self::plain();
        }
        let rich = std::env::var("COLORTERM").is_ok_and(|v| v == "truecolor" || v == "24bit");
        if rich { Self::rich() } else { Self::basic() }
    }

    pub fn rich() -> Self {
        let fg = |r, g, b| Style::new().fg(Color::Rgb(r, g, b));
        Theme {
            text: Style::new(),
            dim: fg(125, 133, 144),
            border: fg(72, 80, 92),
            accent: fg(86, 182, 240),
            selected: Style::new()
                .bg(Color::Rgb(33, 74, 110))
                .fg(Color::Rgb(255, 255, 255)),
            parked: Style::new()
                .bg(Color::Rgb(48, 54, 64))
                .fg(Color::Rgb(225, 228, 232)),
            good: fg(87, 171, 90),
            moved: fg(108, 150, 220),
            warn: fg(218, 170, 63),
            bad: fg(229, 83, 75),
            mark: Style::new()
                .bg(Color::Rgb(218, 170, 63))
                .fg(Color::Rgb(20, 20, 20)),
            heat: [
                fg(38, 70, 83),
                fg(42, 120, 142),
                fg(53, 183, 121),
                fg(253, 190, 60),
                fg(240, 90, 60),
            ],
            colours: true,
        }
    }

    pub fn basic() -> Self {
        let fg = |c| Style::new().fg(c);
        Theme {
            text: Style::new(),
            dim: fg(Color::DarkGray),
            border: fg(Color::DarkGray),
            accent: fg(Color::Cyan),
            selected: Style::new().bg(Color::Blue).fg(Color::White),
            parked: Style::new().bg(Color::DarkGray).fg(Color::White),
            good: fg(Color::Green),
            moved: fg(Color::Blue),
            warn: fg(Color::Yellow),
            bad: fg(Color::Red),
            mark: Style::new().bg(Color::Yellow).fg(Color::Black),
            heat: [
                fg(Color::Blue),
                fg(Color::Cyan),
                fg(Color::Green),
                fg(Color::Yellow),
                fg(Color::Red),
            ],
            colours: true,
        }
    }

    pub fn plain() -> Self {
        let none = Style::new();
        let bold = none.add_modifier(Modifier::BOLD);
        let reversed = none.add_modifier(Modifier::REVERSED);
        Theme {
            text: none,
            dim: none,
            border: none,
            accent: bold,
            selected: reversed,
            parked: none.add_modifier(Modifier::UNDERLINED),
            good: none,
            moved: none,
            warn: bold,
            bad: bold,
            mark: reversed,
            heat: [none; 5],
            colours: false,
        }
    }

    /// The colour of a value. The nearer it is to the largest, the warmer.
    pub fn tone(&self, tone: Tone) -> Style {
        match tone {
            Tone::Text => self.text,
            Tone::Dim => self.dim,
            Tone::Accent => self.accent,
            Tone::Good => self.good,
            Tone::Moved => self.moved,
            Tone::Warn => self.warn,
            Tone::Bad => self.bad,
            Tone::Heat(share) => self.heat[step(share as f64)],
        }
    }

    /// A cell of the heatmap. Any value other than zero is visible.
    pub fn heat(&self, value: u64, max: u64) -> (char, Style) {
        if value == 0 {
            return ('·', self.dim);
        }
        let step = step(value as f64 / max.max(1) as f64);
        (
            if self.colours {
                '█'
            } else {
                ['░', '▒', '▒', '▓', '█'][step]
            },
            self.heat[step],
        )
    }
}

fn step(share: f64) -> usize {
    (share.sqrt() * 5.0).ceil().clamp(1.0, 5.0) as usize - 1
}
