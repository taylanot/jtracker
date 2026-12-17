// Copyright (C) 2026 taylanot
// SPDX-License-Identifier: AGPL-3.0-or-later

//! What can be edited by hand on a job, as text. Each section of the reader that holds a field has
//! a target: the text to start from, and how the edited text is stored again.

use crate::db::{Db, Job, JobField, Overview};
use crate::posting::normalise_date;
use crate::reader::short_date;
use anyhow::{anyhow, bail, Result};

/// The separator between items in the stored lists.
const ITEM_SEPARATOR: &str = " • ";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// Title, company, place, contract, salary, experience and closing date, one `Name: value` per line.
    Overview,
    /// A list of sentences, one per line.
    List(JobField),
    /// Free text.
    Text(JobField),
    /// The about text of the company.
    CompanyAbout,
}

/// The field behind the section with this number in the reader, if it holds one.
pub fn target_for_section(section: usize) -> Option<Target> {
    Some(match section {
        0 => Target::Overview,
        1 => Target::List(JobField::Requirements),
        2 => Target::List(JobField::NiceToHave),
        3 => Target::List(JobField::Offer),
        4 => Target::List(JobField::Contact),
        5 => Target::Text(JobField::Description),
        6 => Target::CompanyAbout,
        _ => return None,
    })
}

pub fn label(target: Target) -> &'static str {
    match target {
        Target::Overview => "Overview",
        Target::List(JobField::Requirements) => "Requirements",
        Target::List(JobField::NiceToHave) => "Nice to have",
        Target::List(JobField::Offer) => "Offer",
        Target::List(JobField::Contact) => "Contact",
        Target::List(_) | Target::Text(_) => "Description",
        Target::CompanyAbout => "Company",
    }
}

fn stored(job: &Job, field: JobField) -> Option<&str> {
    match field {
        JobField::Requirements => job.requirements.as_deref(),
        JobField::NiceToHave => job.nice_to_have.as_deref(),
        JobField::Offer => job.offer.as_deref(),
        JobField::Contact => job.contact.as_deref(),
        JobField::Description => job.description.as_deref(),
    }
}

/// The text to start editing from.
pub fn initial_text(job: &Job, target: Target) -> String {
    match target {
        Target::Overview => {
            let line = |name: &str, value: Option<&str>| format!("{name}: {}", value.unwrap_or(""));
            [
                line("Title", Some(&job.title)),
                line("Company", job.company.as_deref()),
                line("Location", job.location.as_deref()),
                line("Contract", job.contract_type.as_deref()),
                line("Salary", job.salary.as_deref()),
                line("Experience", job.experience.as_deref()),
                line("Closes", job.valid_through.as_deref().map(short_date)),
            ]
            .join("\n")
        }
        Target::List(field) => stored(job, field)
            .unwrap_or("")
            .split(ITEM_SEPARATOR)
            .collect::<Vec<_>>()
            .join("\n"),
        Target::Text(field) => stored(job, field).unwrap_or("").to_string(),
        Target::CompanyAbout => job.company_about.clone().unwrap_or_default(),
    }
}

fn non_empty(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// Reads the overview form. A line that was removed clears its field; the title cannot be empty.
fn parse_overview(text: &str) -> Result<Overview> {
    let mut o = Overview {
        title: String::new(),
        company: None,
        location: None,
        contract_type: None,
        salary: None,
        experience: None,
        valid_through: None,
    };
    for line in text.lines() {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = non_empty(value);
        match name.trim().to_lowercase().as_str() {
            "title" => o.title = value.unwrap_or_default(),
            "company" => o.company = value,
            "location" => o.location = value,
            "contract" => o.contract_type = value,
            "salary" => o.salary = value,
            "experience" => o.experience = value,
            "closes" => {
                o.valid_through = match value {
                    Some(raw) => Some(
                        normalise_date(&raw)
                            .ok_or_else(|| anyhow!("Closes must be a date such as 2027-01-31"))?,
                    ),
                    None => None,
                }
            }
            _ => {}
        }
    }
    if o.title.is_empty() {
        bail!("The title cannot be empty");
    }
    Ok(o)
}

/// Stores the edited text for `target` on the job.
pub fn save(db: &mut Db, job_id: i64, target: Target, text: &str) -> Result<()> {
    let text = text.replace("\r\n", "\n");
    match target {
        Target::Overview => db.update_overview(job_id, &parse_overview(&text)?),
        Target::List(field) => {
            let items: Vec<&str> = text
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .collect();
            let joined = (!items.is_empty()).then(|| items.join(ITEM_SEPARATOR));
            db.set_job_field(job_id, field, joined.as_deref())
        }
        Target::Text(field) => db.set_job_field(job_id, field, non_empty(&text).as_deref()),
        Target::CompanyAbout => db.set_company_about(job_id, non_empty(&text).as_deref()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::SaveOutcome;
    use crate::posting::{CompanyInfo, Posting};

    fn db_with_job() -> (Db, i64) {
        let mut db = Db::open_in_memory().unwrap();
        let posting = Posting {
            url: "https://acme.example/jobs/1".into(),
            title: "Engineer".into(),
            company: Some(CompanyInfo {
                name: "Acme".into(),
                website: Some("https://acme.example".into()),
                logo_url: None,
                about: Some("Weather stations.".into()),
            }),
            location: Some("Delft".into()),
            contract_type: None,
            salary: None,
            experience: None,
            description: Some("Line one.\nLine two.".into()),
            requirements: Some("Python • SQL".into()),
            nice_to_have: None,
            offer: None,
            contact: None,
            date_posted: None,
            valid_through: Some("2027-01-31".into()),
            apply_url: None,
            raw_json: None,
        };
        let SaveOutcome::Created(id) = db.save_posting(&posting).unwrap() else {
            panic!()
        };
        (db, id)
    }

    #[test]
    fn lists_are_edited_one_item_per_line() {
        let (mut db, id) = db_with_job();
        let job = db.job(id).unwrap().unwrap();
        let target = target_for_section(1).unwrap();
        assert_eq!(initial_text(&job, target), "Python\nSQL");
        save(&mut db, id, target, "Python\n\n  Rust  \n").unwrap();
        assert_eq!(
            db.job(id).unwrap().unwrap().requirements.as_deref(),
            Some("Python • Rust")
        );
        save(&mut db, id, target, "").unwrap();
        assert_eq!(db.job(id).unwrap().unwrap().requirements, None);
    }

    #[test]
    fn the_description_keeps_its_line_breaks() {
        let (mut db, id) = db_with_job();
        let target = target_for_section(5).unwrap();
        save(
            &mut db,
            id,
            target,
            "New first line.\n\nSecond paragraph.\n",
        )
        .unwrap();
        assert_eq!(
            db.job(id).unwrap().unwrap().description.as_deref(),
            Some("New first line.\n\nSecond paragraph.")
        );
    }

    #[test]
    fn the_overview_form_is_read_back_into_the_job() {
        let (mut db, id) = db_with_job();
        let job = db.job(id).unwrap().unwrap();
        let form = initial_text(&job, Target::Overview);
        assert!(form.starts_with("Title: Engineer\nCompany: Acme\nLocation: Delft"));
        assert!(form.ends_with("Closes: 2027-01-31"));
        let edited = form
            .replace("Title: Engineer", "Title: Senior Engineer")
            .replace("Salary: ", "Salary: EUR 5000 per month")
            .replace("Closes: 2027-01-31", "Closes: 15 Feb 2027")
            .replace("Company: Acme", "Company: Acme B.V.");
        save(&mut db, id, Target::Overview, &edited).unwrap();
        let job = db.job(id).unwrap().unwrap();
        assert_eq!(job.title, "Senior Engineer");
        assert_eq!(job.salary.as_deref(), Some("EUR 5000 per month"));
        assert_eq!(job.valid_through.as_deref(), Some("2027-02-15"));
        // "Acme B.V." is the same company as "Acme", so it is not stored twice.
        assert_eq!(db.company_rows().unwrap().len(), 1);
        // A removed line clears the field.
        save(
            &mut db,
            id,
            Target::Overview,
            "Title: Senior Engineer\nCompany: Acme",
        )
        .unwrap();
        assert_eq!(db.job(id).unwrap().unwrap().location, None);
    }

    #[test]
    fn a_bad_overview_is_refused_and_nothing_changes() {
        let (mut db, id) = db_with_job();
        assert!(save(&mut db, id, Target::Overview, "Title: \nCompany: Acme").is_err());
        assert!(save(&mut db, id, Target::Overview, "Title: X\nCloses: soon").is_err());
        assert_eq!(db.job(id).unwrap().unwrap().title, "Engineer");
    }

    #[test]
    fn the_company_text_is_edited_for_the_company() {
        let (mut db, id) = db_with_job();
        save(
            &mut db,
            id,
            Target::CompanyAbout,
            "We forecast the weather.",
        )
        .unwrap();
        assert_eq!(
            db.job(id).unwrap().unwrap().company_about.as_deref(),
            Some("We forecast the weather.")
        );
        assert_eq!(
            target_for_section(7),
            None,
            "notes are edited with their own key"
        );
    }
}
