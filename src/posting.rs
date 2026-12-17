// Copyright (C) 2026 taylanot
// SPDX-License-Identifier: AGPL-3.0-or-later

//! A job posting as the tracker stores it, and the date reading shared by the LLM answer and
//! the stored closing date.

use chrono::{Datelike, NaiveDate, Utc};

/// What is known about the company behind a posting.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompanyInfo {
    pub name: String,
    pub website: Option<String>,
    pub logo_url: Option<String>,
    /// The "about us" text the posting carries, kept apart from the job description.
    pub about: Option<String>,
}

/// Everything extracted from one job page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Posting {
    pub url: String,
    pub title: String,
    pub company: Option<CompanyInfo>,
    pub location: Option<String>,
    pub contract_type: Option<String>,
    pub salary: Option<String>,
    /// The experience the posting asks for, such as "3+ years experience".
    pub experience: Option<String>,
    /// The full text of the role, without the company section.
    pub description: Option<String>,
    /// Qualifications and experience the posting asks for.
    pub requirements: Option<String>,
    /// Skills and experience the posting lists as a bonus rather than a must.
    pub nice_to_have: Option<String>,
    /// What the employer offers in return: conditions, benefits, perks.
    pub offer: Option<String>,
    /// Who to ask about the job: a name, an email address, a phone number.
    pub contact: Option<String>,
    pub date_posted: Option<String>,
    /// The closing date of the application, as `YYYY-MM-DD` when the page gave one.
    pub valid_through: Option<String>,
    pub apply_url: Option<String>,
    /// The JSON-LD `JobPosting` object as published, when the page had one.
    pub raw_json: Option<String>,
}

/// The first calendar date written in `text`, in ISO, numeric or month-name form.
fn first_date(text: &str) -> Option<NaiveDate> {
    let words: Vec<&str> = text.split_whitespace().collect();
    for (i, raw) in words.iter().enumerate() {
        let word =
            raw.trim_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '/' && c != '.');
        if let Some(date) = numeric_date(word) {
            return Some(date);
        }
        // "31 januari 2027", "31st March", "31 jan"
        let digits = word.trim_end_matches(|c: char| c.is_alphabetic());
        if let (Ok(day), Some(month)) = (
            digits.parse::<u32>(),
            words.get(i + 1).and_then(|m| month_number(m)),
        ) {
            if let Some(date) = make_date(words.get(i + 2).copied(), month, day) {
                return Some(date);
            }
        }
        // "March 15, 2027"
        if let (Some(month), Some(day_word)) = (month_number(word), words.get(i + 1)) {
            if let Ok(day) = day_word
                .trim_matches(|c: char| !c.is_ascii_digit())
                .parse::<u32>()
            {
                if let Some(date) = make_date(words.get(i + 2).copied(), month, day) {
                    return Some(date);
                }
            }
        }
    }
    None
}

/// Currency markers, as words or as a symbol at the start of a number.
/// Reads a date written in any common form ("3 Jan 2027", "2027-01-03", "03/01/2027") and
/// returns it as `YYYY-MM-DD`.
pub fn normalise_date(text: &str) -> Option<String> {
    first_date(text).map(|d| d.format("%Y-%m-%d").to_string())
}

/// Builds a date from a day and month and an optional year word; without a year the current
/// year is used.
fn make_date(year_word: Option<&str>, month: u32, day: u32) -> Option<NaiveDate> {
    let year = year_word
        .map(|y| y.trim_matches(|c: char| !c.is_ascii_digit()))
        .filter(|y| y.len() == 4)
        .and_then(|y| y.parse::<i32>().ok())
        .filter(|y| (2000..2100).contains(y))
        .unwrap_or_else(|| Utc::now().year());
    NaiveDate::from_ymd_opt(year, month, day)
}

/// `2027-01-31`, `31-01-2027`, `31/01/2027` or `31.01.27`.
fn numeric_date(word: &str) -> Option<NaiveDate> {
    let parts: Vec<&str> = word.split(['-', '/', '.']).collect();
    if parts.len() != 3
        || parts
            .iter()
            .any(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_digit()))
    {
        return None;
    }
    let (year, month, day) = if parts[0].len() == 4 {
        (parts[0], parts[1], parts[2])
    } else {
        (parts[2], parts[1], parts[0])
    };
    let year: i32 = year.parse().ok()?;
    let year = if year < 100 { 2000 + year } else { year };
    NaiveDate::from_ymd_opt(year, month.parse().ok()?, day.parse().ok()?)
}

fn month_number(word: &str) -> Option<u32> {
    let word = word
        .trim_matches(|c: char| !c.is_alphabetic())
        .to_lowercase();
    const MONTHS: [(&str, u32); 35] = [
        ("january", 1),
        ("januari", 1),
        ("jan", 1),
        ("february", 2),
        ("februari", 2),
        ("feb", 2),
        ("march", 3),
        ("maart", 3),
        ("mrt", 3),
        ("mar", 3),
        ("april", 4),
        ("apr", 4),
        ("may", 5),
        ("mei", 5),
        ("june", 6),
        ("juni", 6),
        ("jun", 6),
        ("july", 7),
        ("juli", 7),
        ("jul", 7),
        ("august", 8),
        ("augustus", 8),
        ("aug", 8),
        ("september", 9),
        ("sep", 9),
        ("sept", 9),
        ("october", 10),
        ("oktober", 10),
        ("oct", 10),
        ("okt", 10),
        ("november", 11),
        ("nov", 11),
        ("december", 12),
        ("dec", 12),
        ("decembr", 12),
    ];
    MONTHS
        .iter()
        .find(|(name, _)| *name == word)
        .map(|(_, n)| *n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_in_any_form_become_iso() {
        assert_eq!(
            normalise_date("Apply by 3 Jan 2027.").as_deref(),
            Some("2027-01-03")
        );
        assert_eq!(normalise_date("2027-01-31").as_deref(), Some("2027-01-31"));
        assert_eq!(normalise_date("31/01/2027").as_deref(), Some("2027-01-31"));
        assert_eq!(normalise_date("no date here"), None);
    }
}
