// Copyright (C) 2026 taylanot
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Colours and styles. The accents are ColorBrewer's Dark2 qualitative palette, so every status
//! and chart uses a colour from the same set. Text stays neutral so it reads on any dark
//! terminal background.

use crate::db::Status;
use ratatui::style::{Color, Modifier, Style};
use ratatui::widgets::BorderType;

// Dark2, in its published order.
pub const TEAL: Color = Color::Rgb(0x1b, 0x9e, 0x77);
pub const ORANGE: Color = Color::Rgb(0xd9, 0x5f, 0x02);
pub const PURPLE: Color = Color::Rgb(0x75, 0x70, 0xb3);
pub const PINK: Color = Color::Rgb(0xe7, 0x29, 0x8a);
pub const GREEN: Color = Color::Rgb(0x66, 0xa6, 0x1e);
pub const YELLOW: Color = Color::Rgb(0xe6, 0xab, 0x02);
pub const BROWN: Color = Color::Rgb(0xa6, 0x76, 0x1d);
pub const GREY: Color = Color::Rgb(0x66, 0x66, 0x66);

/// Primary text: near-white, so it reads on dark backgrounds.
pub const TEXT: Color = Color::Rgb(0xe4, 0xe4, 0xe4);
/// Secondary text and dividers.
pub const MUTED: Color = Color::Rgb(0x8c, 0x8c, 0x8c);
/// Row highlight background.
pub const SELECTED_BG: Color = Color::Rgb(0x26, 0x26, 0x26);

pub const BORDER_TYPE: BorderType = BorderType::Rounded;

pub fn status_color(status: Status) -> Color {
    match status {
        Status::Saved => PURPLE,
        Status::Applied => TEAL,
        Status::Interview => YELLOW,
        Status::Accepted => GREEN,
        Status::Rejected => PINK,
        Status::Withdrawn => BROWN,
    }
}

pub fn text() -> Style {
    Style::default().fg(TEXT)
}

pub fn muted() -> Style {
    Style::default().fg(MUTED)
}

pub fn title() -> Style {
    Style::default().fg(TEXT).add_modifier(Modifier::BOLD)
}

pub fn accent(color: Color) -> Style {
    Style::default().fg(color).add_modifier(Modifier::BOLD)
}

/// A keyboard hint: the key in bold orange, its label muted.
pub fn key() -> Style {
    Style::default().fg(ORANGE).add_modifier(Modifier::BOLD)
}

pub fn border(focused: bool) -> Style {
    Style::default().fg(if focused { TEAL } else { GREY })
}

/// A coloured status pill: dark text on the status colour.
pub fn badge(status: Status) -> Style {
    Style::default()
        .fg(Color::Rgb(0x12, 0x12, 0x12))
        .bg(status_color(status))
        .add_modifier(Modifier::BOLD)
}

pub fn selected() -> Style {
    Style::default()
        .bg(SELECTED_BG)
        .add_modifier(Modifier::BOLD)
}
