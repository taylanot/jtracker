// Copyright (C) 2026 taylanot
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Renders Markdown for the terminal: headings, bullet and numbered lists, block quotes, code
//! blocks, rules, and inline bold, italic, `code` and links. Text is word-wrapped to the width,
//! and styles are kept across the wrap. It covers the Markdown people write in notes; it is not a
//! full CommonMark parser.

use crate::theme;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

/// One character of text with its style.
type Styled = (char, Style);

/// Renders `source` into lines no wider than `width` columns.
pub fn render(source: &str, width: usize) -> Vec<Line<'static>> {
    let width = width.max(10);
    let mut out: Vec<Line<'static>> = Vec::new();
    let mut paragraph: Vec<String> = Vec::new();
    let mut in_code = false;

    let flush = |paragraph: &mut Vec<String>, out: &mut Vec<Line<'static>>| {
        if !paragraph.is_empty() {
            let text = paragraph.join(" ");
            out.extend(wrap(&inline(&text, theme::text()), width, "", ""));
            paragraph.clear();
        }
    };

    for raw in source.lines() {
        let trimmed = raw.trim_end();
        if trimmed.trim_start().starts_with("```") {
            flush(&mut paragraph, &mut out);
            in_code = !in_code;
            continue;
        }
        if in_code {
            for part in chunk(trimmed, width) {
                out.push(Line::from(Span::styled(
                    part,
                    Style::default().fg(theme::YELLOW),
                )));
            }
            continue;
        }
        let stripped = trimmed.trim_start();
        if stripped.is_empty() {
            flush(&mut paragraph, &mut out);
            if !out.last().is_some_and(|l| l.spans.is_empty()) {
                out.push(Line::from(""));
            }
        } else if let Some((level, text)) = heading(stripped) {
            flush(&mut paragraph, &mut out);
            let color = if level <= 2 { theme::TEAL } else { theme::TEXT };
            let style = Style::default().fg(color).add_modifier(Modifier::BOLD);
            out.extend(wrap(&inline(text, style), width, "", ""));
        } else if is_rule(stripped) {
            flush(&mut paragraph, &mut out);
            out.push(Line::from(Span::styled(
                "─".repeat(width.min(40)),
                theme::muted(),
            )));
        } else if let Some(rest) = stripped.strip_prefix("> ") {
            flush(&mut paragraph, &mut out);
            out.extend(wrap(
                &inline(rest, theme::muted()),
                width.saturating_sub(2),
                "│ ",
                "│ ",
            ));
        } else if let Some((marker, text)) = list_item(trimmed) {
            flush(&mut paragraph, &mut out);
            let indent = " ".repeat(leading_spaces(trimmed) + marker.chars().count());
            let first = format!("{}{}", " ".repeat(leading_spaces(trimmed)), marker);
            out.extend(wrap(&inline(text, theme::text()), width, &first, &indent));
        } else {
            paragraph.push(stripped.to_string());
        }
    }
    flush(&mut paragraph, &mut out);
    while out.last().is_some_and(|l| l.spans.is_empty()) {
        out.pop();
    }
    out
}

/// The heading level and its text, for `# Title` to `###### Title`.
fn heading(line: &str) -> Option<(usize, &str)> {
    let level = line.chars().take_while(|&c| c == '#').count();
    if (1..=6).contains(&level) {
        let rest = &line[level..];
        if rest.is_empty() {
            return Some((level, ""));
        }
        if let Some(text) = rest.strip_prefix(' ') {
            return Some((level, text.trim()));
        }
    }
    None
}

fn is_rule(line: &str) -> bool {
    let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    let marker = compact.chars().next();
    compact.len() >= 3
        && matches!(marker, Some('-' | '*' | '_'))
        && compact.chars().all(|c| Some(c) == marker)
}

/// A list item's marker and text: "• " for bullets, "1. " for numbered items.
fn list_item(line: &str) -> Option<(String, &str)> {
    let stripped = line.trim_start();
    for bullet in ["- ", "* ", "+ "] {
        if let Some(text) = stripped.strip_prefix(bullet) {
            return Some(("• ".to_string(), text));
        }
    }
    let digits = stripped.chars().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 {
        let rest = &stripped[digits..];
        if let Some(text) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            return Some((format!("{}. ", &stripped[..digits]), text));
        }
    }
    None
}

fn leading_spaces(line: &str) -> usize {
    line.chars().take_while(|c| *c == ' ').count()
}

/// Splits text into the styled characters of its inline Markdown.
fn inline(text: &str, base: Style) -> Vec<Styled> {
    let chars: Vec<char> = text.chars().collect();
    let mut out: Vec<Styled> = Vec::new();
    let mut i = 0;
    let bold = base.add_modifier(Modifier::BOLD);
    let italic = base.add_modifier(Modifier::ITALIC);
    let code = Style::default().fg(theme::YELLOW);
    while i < chars.len() {
        let rest: String = chars[i..].iter().take(2).collect();
        if chars[i] == '`' {
            if let Some(end) = find(&chars, i + 1, &['`']) {
                push_all(&mut out, &chars[i + 1..end], code);
                i = end + 1;
                continue;
            }
        } else if rest == "**" || rest == "__" {
            let marker = [chars[i], chars[i]];
            if let Some(end) = find(&chars, i + 2, &marker) {
                if end > i + 2 {
                    push_all(&mut out, &chars[i + 2..end], bold);
                    i = end + 2;
                    continue;
                }
            }
        } else if chars[i] == '*' || (chars[i] == '_' && (i == 0 || chars[i - 1].is_whitespace())) {
            let marker = [chars[i]];
            if let Some(end) = find(&chars, i + 1, &marker) {
                let inner = &chars[i + 1..end];
                let closes_word = end + 1 >= chars.len() || !chars[end + 1].is_alphanumeric();
                if !inner.is_empty() && !inner[0].is_whitespace() && closes_word {
                    push_all(&mut out, inner, italic);
                    i = end + 1;
                    continue;
                }
            }
        } else if chars[i] == '[' {
            if let Some(close) = find(&chars, i + 1, &[']']) {
                if chars.get(close + 1) == Some(&'(') {
                    if let Some(end) = find(&chars, close + 2, &[')']) {
                        let link = Style::default()
                            .fg(theme::TEAL)
                            .add_modifier(Modifier::UNDERLINED);
                        push_all(&mut out, &chars[i + 1..close], link);
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        out.push((chars[i], base));
        i += 1;
    }
    out
}

/// The index of the next occurrence of `marker` at or after `from`.
fn find(chars: &[char], from: usize, marker: &[char]) -> Option<usize> {
    (from..chars.len().saturating_sub(marker.len() - 1))
        .find(|&j| chars[j..j + marker.len()] == *marker)
}

fn push_all(out: &mut Vec<Styled>, chars: &[char], style: Style) {
    out.extend(chars.iter().map(|&c| (c, style)));
}

/// Word-wraps styled characters. `first` starts the first line and `rest` the others.
fn wrap(chars: &[Styled], width: usize, first: &str, rest: &str) -> Vec<Line<'static>> {
    // Words are runs of non-space characters; spaces only separate them.
    let mut words: Vec<Vec<Styled>> = Vec::new();
    let mut current: Vec<Styled> = Vec::new();
    for &(c, style) in chars {
        if c.is_whitespace() {
            if !current.is_empty() {
                words.push(std::mem::take(&mut current));
            }
        } else {
            current.push((c, style));
        }
    }
    if !current.is_empty() {
        words.push(current);
    }

    let mut lines: Vec<Line<'static>> = Vec::new();
    let mut line: Vec<Styled> = Vec::new();
    let mut prefix = first.to_string();
    let room = |prefix: &str| width.saturating_sub(prefix.chars().count()).max(1);
    for word in words {
        // A word longer than a whole line is cut into pieces.
        let pieces: Vec<Vec<Styled>> = if word.len() > room(&prefix) {
            word.chunks(room(&prefix).max(1))
                .map(|c| c.to_vec())
                .collect()
        } else {
            vec![word]
        };
        for piece in pieces {
            let needed = if line.is_empty() {
                piece.len()
            } else {
                line.len() + 1 + piece.len()
            };
            if needed > room(&prefix) && !line.is_empty() {
                lines.push(build(&prefix, &line));
                line.clear();
                prefix = rest.to_string();
            }
            if !line.is_empty() {
                line.push((' ', theme::text()));
            }
            line.extend(piece);
        }
    }
    if !line.is_empty() || lines.is_empty() {
        lines.push(build(&prefix, &line));
    }
    lines
}

/// Turns a prefix and styled characters into a line, one span per run of equal styles.
fn build(prefix: &str, chars: &[Styled]) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    if !prefix.is_empty() {
        spans.push(Span::styled(prefix.to_string(), theme::muted()));
    }
    let mut run = String::new();
    let mut run_style: Option<Style> = None;
    for &(c, style) in chars {
        if run_style != Some(style) {
            if let Some(s) = run_style {
                spans.push(Span::styled(std::mem::take(&mut run), s));
            }
            run_style = Some(style);
        }
        run.push(c);
    }
    if let Some(s) = run_style {
        spans.push(Span::styled(run, s));
    }
    Line::from(spans)
}

/// Cuts a line into pieces no wider than `width`.
fn chunk(text: &str, width: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() {
        return vec![String::new()];
    }
    chars
        .chunks(width.max(1))
        .map(|c| c.iter().collect())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
            })
            .collect()
    }

    #[test]
    fn headings_lists_and_rules_are_rendered() {
        let lines = render(
            "# Prep\n\n- Read the team page\n2. Practise SQL\n\n---\n",
            40,
        );
        let text = plain(&lines);
        assert_eq!(text[0], "Prep");
        assert_eq!(text[1], "");
        assert_eq!(text[2], "• Read the team page");
        assert_eq!(text[3], "2. Practise SQL");
        assert!(text[5].starts_with('─'));
    }

    #[test]
    fn inline_markup_is_styled_and_removed() {
        let lines = render("Say **hi** and *slowly*, use `x`.", 80);
        assert_eq!(plain(&lines), vec!["Say hi and slowly, use x.".to_string()]);
        let spans = &lines[0].spans;
        let style_of = |word: &str| {
            spans
                .iter()
                .find(|s| s.content.contains(word))
                .unwrap()
                .style
        };
        assert!(style_of("hi").add_modifier.contains(Modifier::BOLD));
        assert!(style_of("slowly").add_modifier.contains(Modifier::ITALIC));
        assert_eq!(style_of("x").fg, Some(theme::YELLOW));
    }

    #[test]
    fn underscores_inside_words_are_left_alone() {
        assert_eq!(
            plain(&render("snake_case_name stays", 80)),
            vec!["snake_case_name stays".to_string()]
        );
    }

    #[test]
    fn wrapping_respects_the_width() {
        let text = "one two three four five six seven eight nine ten eleven twelve";
        for line in plain(&render(text, 16)) {
            assert!(line.chars().count() <= 16, "{line:?}");
        }
    }

    #[test]
    fn code_blocks_keep_their_lines() {
        let lines = render("```\nlet x = 1;\n  indented\n```", 40);
        assert_eq!(
            plain(&lines),
            vec!["let x = 1;".to_string(), "  indented".to_string()]
        );
    }

    #[test]
    fn links_show_their_text() {
        assert_eq!(
            plain(&render("see [the site](https://example.com) now", 80)),
            vec!["see the site now".to_string()]
        );
    }
}
