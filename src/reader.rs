// Copyright (C) 2026 taylanot
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The job detail as a list of sections, each wrapped to the width of the pane. Wrapping is
//! done here rather than by the widget, so every scroll position is an exact line number and
//! section jumps land on the right line.

use crate::db::{Attachment, Job, Note, Status};
use crate::markdown;
use crate::theme;
use ratatui::style::Color;
use ratatui::text::{Line, Span};

/// Width of the label column in the overview.
const LABEL_WIDTH: usize = 12;

#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub title: &'static str,
    pub color: Color,
    pub lines: Vec<Line<'static>>,
}

/// Word-wraps `text` to `width` columns. Words longer than the width are split.
pub fn wrap_text(text: &str, width: usize) -> Vec<String> {
    let width = width.max(10);
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        let mut word = word.to_string();
        // Split words that cannot fit on a line of their own.
        while word.chars().count() > width {
            if !current.is_empty() {
                lines.push(std::mem::take(&mut current));
            }
            let head: String = word.chars().take(width).collect();
            word = word.chars().skip(width).collect();
            lines.push(head);
        }
        let needed = if current.is_empty() {
            word.chars().count()
        } else {
            current.chars().count() + 1 + word.chars().count()
        };
        if needed <= width {
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(&word);
        } else {
            lines.push(std::mem::take(&mut current));
            current = word;
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

/// Builds every section of the detail view for `job`, wrapped to `width` columns.
pub fn build_sections(
    job: &Job,
    notes: &[Note],
    selected_note: usize,
    attachments: &[Attachment],
    selected_attachment: usize,
    history: &[(Status, String)],
    width: usize,
) -> Vec<Section> {
    vec![
        overview(job, width),
        bullet_section(
            "Requirements",
            theme::ORANGE,
            job.requirements.as_deref(),
            "No requirements found on the page.",
            width,
        ),
        bullet_section(
            "Nice to have",
            theme::BROWN,
            job.nice_to_have.as_deref(),
            "Nothing listed as a bonus on the page.",
            width,
        ),
        bullet_section(
            "Offer",
            theme::GREEN,
            job.offer.as_deref(),
            "No offer or benefits found on the page.",
            width,
        ),
        bullet_section(
            "Contact",
            theme::PINK,
            job.contact.as_deref(),
            "No contact person or address found on the page.",
            width,
        ),
        text_section(
            "Description",
            theme::YELLOW,
            job.description.as_deref(),
            "No description found on the page.",
            width,
        ),
        text_section(
            "Company",
            theme::PURPLE,
            job.company_about
                .as_deref()
                .map(|about| strip_company_heading(about, job.company.as_deref()))
                .as_deref(),
            "No company information on the page.",
            width,
        ),
        notes_section(notes, selected_note, width),
        attachments_section(attachments, selected_attachment, width),
        history_section(history),
    ]
}

fn overview(job: &Job, width: usize) -> Section {
    let mut lines = Vec::new();
    for title_line in wrap_text(&job.title, width) {
        lines.push(Line::from(Span::styled(title_line, theme::title())));
    }

    let company = vec![Span::styled(
        job.company
            .clone()
            .unwrap_or_else(|| "Unknown company".to_string()),
        theme::accent(theme::TEAL),
    )];
    lines.push(Line::from(company));
    if let Some(site) = &job.company_website {
        for part in wrap_text(site, width) {
            lines.push(Line::from(Span::styled(part, theme::muted())));
        }
    }

    lines.push(Line::from(vec![
        Span::styled(
            format!(" {} ", job.status.label()),
            theme::badge(job.status),
        ),
        Span::styled(
            format!("  since {}", short_date(&job.status_at)),
            theme::muted(),
        ),
    ]));
    lines.push(Line::raw(""));

    let meta = [
        ("Location", job.location.clone()),
        ("Contract", job.contract_type.clone()),
        ("Salary", job.salary.clone()),
        ("Experience", job.experience.clone()),
        (
            "Posted",
            job.date_posted
                .as_deref()
                .map(|d| short_date(d).to_string()),
        ),
        (
            "Closes",
            job.valid_through
                .as_deref()
                .map(|d| short_date(d).to_string()),
        ),
        ("Source", Some(job.url.clone())),
        ("Added", Some(short_date(&job.created_at).to_string())),
    ];
    for (label, value) in meta {
        let Some(value) = value.filter(|v| !v.is_empty()) else {
            continue;
        };
        for (i, part) in wrap_text(&value, width.saturating_sub(LABEL_WIDTH))
            .into_iter()
            .enumerate()
        {
            let label_span = if i == 0 {
                Span::styled(format!("{label:<LABEL_WIDTH$}"), theme::muted())
            } else {
                Span::raw(" ".repeat(LABEL_WIDTH))
            };
            lines.push(Line::from(vec![
                label_span,
                Span::styled(part, theme::text()),
            ]));
        }
    }
    Section {
        title: "Overview",
        color: theme::ORANGE,
        lines,
    }
}

/// A list field as bullet points, one per item, with wrapped lines indented under their bullet.
/// Items are stored separated by " • " (or on separate lines).
fn bullet_section(
    title: &'static str,
    color: Color,
    text: Option<&str>,
    empty: &str,
    width: usize,
) -> Section {
    let items: Vec<&str> = text
        .map(|t| {
            t.lines()
                .flat_map(|l| l.split(" • "))
                .map(str::trim)
                .filter(|i| !i.is_empty())
                .collect()
        })
        .unwrap_or_default();
    if items.is_empty() {
        return text_section(title, color, None, empty, width);
    }
    let mut lines = Vec::new();
    for item in items {
        for (n, part) in wrap_text(item, width.saturating_sub(2))
            .into_iter()
            .enumerate()
        {
            let lead = if n == 0 {
                Span::styled("• ", theme::accent(color))
            } else {
                Span::raw("  ")
            };
            lines.push(Line::from(vec![lead, Span::styled(part, theme::text())]));
        }
    }
    Section {
        title,
        color,
        lines,
    }
}

fn text_section(
    title: &'static str,
    color: Color,
    text: Option<&str>,
    empty: &str,
    width: usize,
) -> Section {
    let lines = match text {
        Some(text) => wrap_text(text, width)
            .into_iter()
            .map(|l| Line::from(Span::styled(l, theme::text())))
            .collect(),
        None => vec![Line::from(Span::styled(empty.to_string(), theme::muted()))],
    };
    Section {
        title,
        color,
        lines,
    }
}

fn notes_section(notes: &[Note], selected: usize, width: usize) -> Section {
    let mut lines = Vec::new();
    if notes.is_empty() {
        lines.push(Line::from(Span::styled(
            "No notes yet. Press n to write one in your editor.",
            theme::muted(),
        )));
    }
    for (index, note) in notes.iter().enumerate() {
        let is_selected = index == selected;
        let marker = if is_selected { "▸ " } else { "  " };
        let title = note.title.clone().unwrap_or_else(|| "Note".to_string());
        let title_style = if is_selected {
            theme::title()
        } else {
            theme::text()
        };
        for (n, part) in wrap_text(&title, width.saturating_sub(2))
            .into_iter()
            .enumerate()
        {
            let lead = if n == 0 { marker } else { "  " };
            lines.push(Line::from(vec![
                Span::styled(lead, theme::title()),
                Span::styled(part, title_style),
            ]));
        }
        let mut dated = format!("  {}", short_date(&note.created_at));
        if let Some(updated) = &note.updated_at {
            dated.push_str(&format!(" · edited {}", short_date(updated)));
        }
        lines.push(Line::from(Span::styled(dated, theme::muted())));
        for body_line in markdown::render(&note.body, width.saturating_sub(2)) {
            let mut spans = vec![Span::raw("  ")];
            spans.extend(body_line.spans);
            lines.push(Line::from(spans));
        }
        lines.push(Line::from(""));
    }
    Section {
        title: "Notes",
        color: theme::GREEN,
        lines,
    }
}

fn attachments_section(attachments: &[Attachment], selected: usize, width: usize) -> Section {
    let mut lines = Vec::new();
    if attachments.is_empty() {
        lines.push(Line::from(Span::styled(
            "No files attached. Press f to attach one.",
            theme::muted(),
        )));
    }
    for (index, att) in attachments.iter().enumerate() {
        let marker = if index == selected { "▸" } else { " " };
        lines.push(Line::from(vec![
            Span::styled(marker, theme::title()),
            Span::styled(
                format!(" {} ", att.kind.label()),
                ratatui::style::Style::default()
                    .fg(theme::TEXT)
                    .bg(theme::BROWN),
            ),
            Span::styled(format!(" {}", att.file_name), theme::text()),
        ]));
        let details = format!(
            "{} KB · sha256 {} · added {}",
            (att.size_bytes + 1023) / 1024,
            att.sha256.get(..12).unwrap_or(&att.sha256),
            short_date(&att.added_at)
        );
        for part in wrap_text(&details, width.saturating_sub(3)) {
            lines.push(Line::from(Span::styled(
                format!("   {part}"),
                theme::muted(),
            )));
        }
    }
    if !attachments.is_empty() {
        lines.push(Line::from(Span::styled(
            "( ) pick · s save to Downloads · O open",
            theme::muted(),
        )));
    }
    Section {
        title: "Attachments",
        color: theme::BROWN,
        lines,
    }
}

fn history_section(history: &[(Status, String)]) -> Section {
    let mut lines = Vec::new();
    for (status, at) in history {
        lines.push(Line::from(vec![
            Span::styled(format!("{}  ", short_date(at)), theme::muted()),
            Span::styled(format!(" {} ", status.label()), theme::badge(*status)),
        ]));
    }
    if lines.is_empty() {
        lines.push(Line::from(Span::styled(
            "No status changes recorded.",
            theme::muted(),
        )));
    }
    Section {
        title: "History",
        color: theme::TEAL,
        lines,
    }
}

/// Lays the sections out as one list of lines. Returns the lines and the line index where each
/// section's heading sits.
pub fn flatten(sections: &[Section]) -> (Vec<Line<'static>>, Vec<usize>) {
    let mut lines = Vec::new();
    let mut starts = Vec::new();
    for section in sections {
        starts.push(lines.len());
        lines.push(Line::from(Span::styled(
            format!("▍ {}", section.title),
            theme::accent(section.color),
        )));
        lines.extend(section.lines.iter().cloned());
        lines.push(Line::raw(""));
    }
    (lines, starts)
}

/// The first section heading after `scroll`, if any.
pub fn next_section(starts: &[usize], scroll: usize) -> Option<usize> {
    starts.iter().copied().find(|&s| s > scroll)
}

/// The start of the section before the one showing at `scroll`: the current section's heading
/// when scrolled into the middle of it, otherwise the heading before that.
pub fn previous_section(starts: &[usize], scroll: usize) -> Option<usize> {
    starts.iter().rev().copied().find(|&s| s < scroll)
}

/// Index of the section showing at `scroll`.
pub fn current_section(starts: &[usize], scroll: usize) -> usize {
    starts.iter().rposition(|&s| s <= scroll).unwrap_or(0)
}

/// Removes a leading "About <company>" / "Over <company>" label that postings put in front of
/// their company text; the section title already says what it is.
pub fn strip_company_heading(about: &str, company: Option<&str>) -> String {
    let text = about.trim();
    let Some(company) = company.map(str::trim).filter(|c| !c.is_empty()) else {
        return text.to_string();
    };
    for prefix in ["about ", "over "] {
        let head = format!("{prefix}{}", company.to_lowercase());
        if text.len() >= head.len() && text[..head.len()].eq_ignore_ascii_case(&head) {
            return text[head.len()..]
                .trim_start_matches([':', ' '])
                .to_string();
        }
    }
    text.to_string()
}

/// `2026-12-14T09:00:00+00:00` → `2026-12-14`.
pub fn short_date(timestamp: &str) -> &str {
    timestamp.get(..10).unwrap_or(timestamp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_words_and_splits_long_ones() {
        // Widths below 10 are raised to 10.
        assert_eq!(
            wrap_text("one two three four", 10),
            vec!["one two", "three four"]
        );
        assert_eq!(
            wrap_text("one two three four", 9),
            vec!["one two", "three four"]
        );
        assert_eq!(wrap_text("abcdefghijkl", 10), vec!["abcdefghij", "kl"]);
        assert!(wrap_text("   ", 20).is_empty());
        for line in wrap_text(&"word ".repeat(100), 30) {
            assert!(line.chars().count() <= 30);
        }
    }

    #[test]
    fn company_heading_is_removed_from_company_text() {
        assert_eq!(
            strip_company_heading(
                "About Clockworks Clockworks is a studio.",
                Some("Clockworks")
            ),
            "Clockworks is a studio."
        );
        assert_eq!(
            strip_company_heading("Over Acme: we make ships.", Some("Acme")),
            "we make ships."
        );
        assert_eq!(
            strip_company_heading("We make ships.", Some("Acme")),
            "We make ships."
        );
    }

    #[test]
    fn section_jumps_land_on_headings() {
        let starts = vec![0, 10, 25];
        assert_eq!(next_section(&starts, 0), Some(10));
        assert_eq!(next_section(&starts, 12), Some(25));
        assert_eq!(next_section(&starts, 25), None);
        // From inside a section, previous goes to its heading first.
        assert_eq!(previous_section(&starts, 12), Some(10));
        assert_eq!(previous_section(&starts, 10), Some(0));
        assert_eq!(previous_section(&starts, 0), None);
        assert_eq!(current_section(&starts, 12), 1);
        assert_eq!(current_section(&starts, 0), 0);
    }

    #[test]
    fn flatten_records_each_heading_line() {
        let sections = vec![
            Section {
                title: "A",
                color: theme::TEAL,
                lines: vec![Line::raw("x"), Line::raw("y")],
            },
            Section {
                title: "B",
                color: theme::PINK,
                lines: vec![Line::raw("z")],
            },
        ];
        let (lines, starts) = flatten(&sections);
        assert_eq!(starts, vec![0, 4]);
        // Each section: heading, its lines, then a blank separator.
        assert_eq!(lines.len(), 7);
    }

    #[test]
    fn list_fields_are_shown_as_bullets_with_wrapped_lines_indented() {
        let text = "Python and SQL skills for building data pipelines • Dutch";
        let section = bullet_section("Requirements", theme::ORANGE, Some(text), "none", 24);
        let rows: Vec<String> = section
            .lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.to_string())
                    .collect::<String>()
            })
            .collect();
        assert!(rows[0].starts_with("• "));
        assert!(rows[1].starts_with("  ") && !rows[1].starts_with("• "));
        assert_eq!(rows.last().unwrap(), "• Dutch");
        let empty = bullet_section("Offer", theme::GREEN, None, "nothing", 24);
        assert_eq!(empty.lines.len(), 1);
    }
}
