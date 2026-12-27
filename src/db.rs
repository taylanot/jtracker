// Copyright (C) 2026 taylanot
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The tracker database: companies, jobs, a status history per job, notes and attachments.
//!
//! The status history is the source of truth for statistics ("rejected between X and Y");
//! `jobs.status` is kept in step with the latest history entry for quick listing.

use crate::posting::Posting;
use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;

/// Largest file accepted as an attachment.
pub const MAX_ATTACHMENT_BYTES: u64 = 20 * 1024 * 1024;

/// Where a job stands in the application process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Saved,
    Applied,
    Interview,
    Accepted,
    Rejected,
    Withdrawn,
}

impl Status {
    pub const ALL: [Status; 6] = [
        Status::Saved,
        Status::Applied,
        Status::Interview,
        Status::Accepted,
        Status::Rejected,
        Status::Withdrawn,
    ];

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|st| st.as_str() == s)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Status::Saved => "saved",
            Status::Applied => "applied",
            Status::Interview => "interview",
            Status::Accepted => "accepted",
            Status::Rejected => "rejected",
            Status::Withdrawn => "withdrawn",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Status::Saved => "Saved",
            Status::Applied => "Applied",
            Status::Interview => "Interview",
            Status::Accepted => "Accepted",
            Status::Rejected => "Rejected",
            Status::Withdrawn => "Withdrawn",
        }
    }

    /// The number key that sets this status in the TUI (`1`..`6`).
    pub fn key(self) -> char {
        match self {
            Status::Saved => '1',
            Status::Applied => '2',
            Status::Interview => '3',
            Status::Accepted => '4',
            Status::Rejected => '5',
            Status::Withdrawn => '6',
        }
    }

    pub fn from_key(c: char) -> Option<Self> {
        Self::ALL.into_iter().find(|st| st.key() == c)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentKind {
    Cv,
    Motivation,
    Other,
}

impl AttachmentKind {
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "cv" => Some(AttachmentKind::Cv),
            "motivation" => Some(AttachmentKind::Motivation),
            "other" => Some(AttachmentKind::Other),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            AttachmentKind::Cv => "cv",
            AttachmentKind::Motivation => "motivation",
            AttachmentKind::Other => "other",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            AttachmentKind::Cv => "CV",
            AttachmentKind::Motivation => "Motivation",
            AttachmentKind::Other => "File",
        }
    }
}

/// A job with its company, as shown in lists and detail views.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub id: i64,
    pub url: String,
    pub title: String,
    pub company: Option<String>,
    pub company_website: Option<String>,
    pub company_logo_url: Option<String>,
    pub company_about: Option<String>,
    pub location: Option<String>,
    pub contract_type: Option<String>,
    pub salary: Option<String>,
    pub experience: Option<String>,
    pub description: Option<String>,
    pub requirements: Option<String>,
    pub nice_to_have: Option<String>,
    pub offer: Option<String>,
    pub contact: Option<String>,
    pub date_posted: Option<String>,
    pub valid_through: Option<String>,
    pub apply_url: Option<String>,
    pub status: Status,
    pub status_at: String,
    pub created_at: String,
}

/// A text field of a job that can be edited by hand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobField {
    Requirements,
    NiceToHave,
    Offer,
    Contact,
    Description,
}

impl JobField {
    fn column(self) -> &'static str {
        match self {
            JobField::Requirements => "requirements",
            JobField::NiceToHave => "nice_to_have",
            JobField::Offer => "offer",
            JobField::Contact => "contact",
            JobField::Description => "description",
        }
    }
}

/// The details of a job that its overview shows and that can be edited by hand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overview {
    pub title: String,
    pub company: Option<String>,
    pub location: Option<String>,
    pub contract_type: Option<String>,
    pub salary: Option<String>,
    pub experience: Option<String>,
    /// The closing date as YYYY-MM-DD.
    pub valid_through: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusEvent {
    pub job_id: i64,
    pub status: Status,
    /// RFC 3339 timestamp.
    pub at: String,
}

/// A note on a job. The body is Markdown; the title is taken from its first heading or line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub id: i64,
    pub title: Option<String>,
    pub body: String,
    pub created_at: String,
    /// Set when the note was edited after it was first saved.
    pub updated_at: Option<String>,
}

/// One company, with what was applied for there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompanyRow {
    pub name: String,
    pub website: Option<String>,
    pub about: Option<String>,
    pub roles: i64,
    pub applications: i64,
    pub first_applied: Option<String>,
    pub last_applied: Option<String>,
}

/// One role of a company, with the time it was applied for if it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompanyRole {
    pub job_id: i64,
    pub title: String,
    pub status: String,
    pub applied_at: Option<String>,
}

/// One role applied for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplicationRow {
    pub company: Option<String>,
    pub role: String,
    pub status: String,
    pub applied_at: Option<String>,
}

/// The key a company is stored under: its name in lower case, with punctuation and a legal form
/// such as "B.V.", "Ltd" or "Inc" removed, so that the same company written two ways matches.
pub fn company_key(name: &str) -> String {
    const LEGAL_FORMS: [&str; 12] = [
        "bv", "nv", "gmbh", "ag", "sa", "ltd", "limited", "inc", "llc", "plc", "co", "corp",
    ];
    // Dots are dropped first, so "B.V." becomes one word and matches the legal forms.
    let cleaned: String = name
        .to_lowercase()
        .replace('.', "")
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    let mut words: Vec<&str> = cleaned.split_whitespace().collect();
    while words.len() > 1 && words.last().is_some_and(|w| LEGAL_FORMS.contains(w)) {
        words.pop();
    }
    words.join(" ")
}

/// The title of a note: its first Markdown heading, or else its first non-empty line, shortened.
pub fn note_title(body: &str) -> Option<String> {
    let line = body.lines().map(str::trim).find(|l| !l.is_empty())?;
    let title = line.trim_start_matches('#').trim();
    let short: String = title.chars().take(60).collect();
    (!short.is_empty()).then_some(short)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub id: i64,
    pub kind: AttachmentKind,
    pub file_name: String,
    pub size_bytes: i64,
    pub sha256: String,
    pub added_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveOutcome {
    Created(i64),
    AlreadyTracked(i64),
}

pub struct Db {
    conn: Connection,
}

impl Db {
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self> {
        let conn = Connection::open(path).context("Failed to open the tracker database")?;
        Self::from_connection(conn)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::from_connection(Connection::open_in_memory()?)
    }

    fn from_connection(conn: Connection) -> Result<Self> {
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        let db = Self { conn };
        db.init_schema()?;
        Ok(db)
    }

    fn init_schema(&self) -> Result<()> {
        self.conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS companies (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL UNIQUE,
                website TEXT,
                logo_url TEXT,
                about TEXT
            );

            CREATE TABLE IF NOT EXISTS jobs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                url TEXT NOT NULL UNIQUE,
                title TEXT NOT NULL,
                company_id INTEGER REFERENCES companies(id) ON DELETE SET NULL,
                location TEXT,
                contract_type TEXT,
                salary TEXT,
                description TEXT,
                experience TEXT,
                requirements TEXT,
                nice_to_have TEXT,
                offer TEXT,
                contact TEXT,
                date_posted TEXT,
                valid_through TEXT,
                apply_url TEXT,
                raw_json TEXT,
                status TEXT NOT NULL,
                status_at TEXT NOT NULL,
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS status_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                job_id INTEGER NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
                status TEXT NOT NULL,
                at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_status_events_job ON status_events(job_id);
            CREATE INDEX IF NOT EXISTS idx_status_events_at ON status_events(at);

            CREATE TABLE IF NOT EXISTS notes (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                job_id INTEGER NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
                body TEXT NOT NULL,
                created_at TEXT NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_notes_job ON notes(job_id);

            CREATE TABLE IF NOT EXISTS attachments (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                job_id INTEGER NOT NULL REFERENCES jobs(id) ON DELETE CASCADE,
                kind TEXT NOT NULL CHECK (kind IN ('cv', 'motivation', 'other')),
                file_name TEXT NOT NULL,
                size_bytes INTEGER NOT NULL,
                sha256 TEXT NOT NULL,
                added_at TEXT NOT NULL,
                content BLOB NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_attachments_job ON attachments(job_id);
            "#,
        )?;
        // Databases created before these columns existed get them added in place.
        for column in [
            "requirements",
            "nice_to_have",
            "offer",
            "contact",
            "experience",
        ] {
            self.ensure_column("jobs", column, "TEXT")?;
        }
        self.ensure_column("notes", "title", "TEXT")?;
        self.ensure_column("notes", "updated_at", "TEXT")?;
        self.migrate_company_keys()?;
        self.conn.execute_batch(
            r#"
            CREATE VIEW IF NOT EXISTS applications AS
                SELECT j.id AS job_id,
                       j.company_id AS company_id,
                       c.name AS company,
                       j.title AS role,
                       j.status AS status,
                       (SELECT MIN(e.at) FROM status_events e
                        WHERE e.job_id = j.id AND e.status = 'applied') AS applied_at
                FROM jobs j LEFT JOIN companies c ON c.id = j.company_id
                WHERE EXISTS (SELECT 1 FROM status_events e
                              WHERE e.job_id = j.id AND e.status = 'applied');

            DROP VIEW IF EXISTS company_overview;
            CREATE VIEW company_overview AS
                SELECT c.id AS company_id,
                       c.name AS name,
                       c.website AS website,
                       c.about AS about,
                       (SELECT COUNT(*) FROM jobs j WHERE j.company_id = c.id) AS roles,
                       (SELECT COUNT(*) FROM applications a WHERE a.company_id = c.id) AS applications,
                       (SELECT MIN(a.applied_at) FROM applications a WHERE a.company_id = c.id) AS first_applied,
                       (SELECT MAX(a.applied_at) FROM applications a WHERE a.company_id = c.id) AS last_applied
                FROM companies c;
            "#,
        )?;
        Ok(())
    }

    fn ensure_column(&self, table: &str, column: &str, kind: &str) -> Result<()> {
        let mut stmt = self.conn.prepare(&format!("PRAGMA table_info({table})"))?;
        let names: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(1))?
            .collect::<rusqlite::Result<_>>()?;
        if !names.iter().any(|n| n == column) {
            self.conn
                .execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {kind}"))?;
        }
        Ok(())
    }

    /// Gives every company a normalised key, so that one company written two ways is stored once.
    /// Companies that already share a key are merged: their jobs move to the first one.
    fn migrate_company_keys(&self) -> Result<()> {
        self.ensure_column("companies", "key", "TEXT")?;
        let unkeyed: Vec<(i64, String)> = {
            let mut stmt = self
                .conn
                .prepare("SELECT id, name FROM companies WHERE key IS NULL ORDER BY id")?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for (id, name) in unkeyed {
            let key = company_key(&name);
            let first: Option<i64> = self
                .conn
                .query_row(
                    "SELECT id FROM companies WHERE key = ?1 AND id != ?2 ORDER BY id LIMIT 1",
                    params![key, id],
                    |r| r.get(0),
                )
                .ok();
            match first {
                Some(keep) => {
                    self.conn.execute(
                        "UPDATE jobs SET company_id = ?1 WHERE company_id = ?2",
                        params![keep, id],
                    )?;
                    self.conn.execute(
                        "UPDATE companies SET
                            website = COALESCE(website, (SELECT website FROM companies WHERE id = ?2)),
                            logo_url = COALESCE(logo_url, (SELECT logo_url FROM companies WHERE id = ?2)),
                            about = COALESCE(about, (SELECT about FROM companies WHERE id = ?2))
                         WHERE id = ?1",
                        params![keep, id],
                    )?;
                    self.conn
                        .execute("DELETE FROM companies WHERE id = ?1", params![id])?;
                }
                None => {
                    self.conn.execute(
                        "UPDATE companies SET key = ?1 WHERE id = ?2",
                        params![key, id],
                    )?;
                }
            }
        }
        self.conn.execute_batch(
            "CREATE UNIQUE INDEX IF NOT EXISTS idx_companies_key ON companies(key);",
        )?;
        Ok(())
    }

    /// One row per company: its roles, how many were applied for, and when.
    /// The keys (see `company_key`) of the companies whose about text is already stored.
    pub fn companies_with_about(&self) -> Result<std::collections::HashSet<String>> {
        let mut stmt = self.conn.prepare(
            "SELECT key FROM companies WHERE key IS NOT NULL AND about IS NOT NULL AND about != ''",
        )?;
        let keys = stmt
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(keys)
    }

    pub fn company_rows(&self) -> Result<Vec<CompanyRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT name, website, about, roles, applications, first_applied, last_applied
             FROM company_overview ORDER BY applications DESC, roles DESC, name",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(CompanyRow {
                name: r.get(0)?,
                website: r.get(1)?,
                about: r.get(2)?,
                roles: r.get(3)?,
                applications: r.get(4)?,
                first_applied: r.get(5)?,
                last_applied: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Every role of one company, applied or not. Applied roles come first, oldest first.
    pub fn company_roles(&self, company: &str) -> Result<Vec<CompanyRole>> {
        let mut stmt = self.conn.prepare(
            "SELECT j.id, j.title, j.status,
                    (SELECT MIN(e.at) FROM status_events e WHERE e.job_id = j.id AND e.status = 'applied')
             FROM jobs j JOIN companies c ON c.id = j.company_id
             WHERE c.key = ?1
             ORDER BY (SELECT MIN(e.at) FROM status_events e WHERE e.job_id = j.id AND e.status = 'applied') IS NULL,
                      (SELECT MIN(e.at) FROM status_events e WHERE e.job_id = j.id AND e.status = 'applied'),
                      j.id",
        )?;
        let rows = stmt.query_map(params![company_key(company)], |r| {
            Ok(CompanyRole {
                job_id: r.get(0)?,
                title: r.get(1)?,
                status: r.get(2)?,
                applied_at: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// One row per role applied for, with the time it was applied. `company` limits the rows to
    /// one company, matched by its name.
    pub fn application_rows(&self, company: Option<&str>) -> Result<Vec<ApplicationRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT company, role, status, applied_at FROM applications
             WHERE ?1 IS NULL OR company_id IN (SELECT id FROM companies WHERE key = ?2)
             ORDER BY applied_at, job_id",
        )?;
        let key = company.map(company_key);
        let rows = stmt.query_map(params![company.map(|_| 1), key], |r| {
            Ok(ApplicationRow {
                company: r.get(0)?,
                role: r.get(1)?,
                status: r.get(2)?,
                applied_at: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Stores a posting as a new job in the `saved` state. A URL that is already tracked is
    /// not stored again.
    pub fn save_posting(&mut self, posting: &Posting) -> Result<SaveOutcome> {
        if let Some(id) = self.job_id_for_url(&posting.url)? {
            return Ok(SaveOutcome::AlreadyTracked(id));
        }
        let now = Utc::now().to_rfc3339();
        let tx = self.conn.transaction()?;
        let company_id = match &posting.company {
            Some(company) => Some(upsert_company(&tx, company)?),
            None => None,
        };
        tx.execute(
            "INSERT INTO jobs (url, title, company_id, location, contract_type, salary, description,
                               requirements, nice_to_have, offer, contact, experience, date_posted,
                               valid_through, apply_url, raw_json, status, status_at, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, 'saved', ?17, ?17)",
            params![
                posting.url,
                posting.title,
                company_id,
                posting.location,
                posting.contract_type,
                posting.salary,
                posting.description,
                posting.requirements,
                posting.nice_to_have,
                posting.offer,
                posting.contact,
                posting.experience,
                posting.date_posted,
                posting.valid_through,
                posting.apply_url,
                posting.raw_json,
                now
            ],
        )?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO status_events (job_id, status, at) VALUES (?1, 'saved', ?2)",
            params![id, now],
        )?;
        tx.commit()?;
        Ok(SaveOutcome::Created(id))
    }

    /// Replaces the extracted details of a tracked job with a fresh reading of its page. The
    /// status, notes and attachments are kept.
    pub fn update_posting(&mut self, job_id: i64, posting: &Posting) -> Result<()> {
        let tx = self.conn.transaction()?;
        let company_id = match &posting.company {
            Some(company) => Some(upsert_company(&tx, company)?),
            None => None,
        };
        let updated = tx.execute(
            "UPDATE jobs SET title = ?2, company_id = ?3, location = ?4, contract_type = ?5,
                 salary = ?6, description = ?7, requirements = ?8, nice_to_have = ?9, offer = ?10,
                 contact = ?11, experience = ?12, date_posted = ?13, valid_through = ?14,
                 apply_url = ?15, raw_json = ?16
             WHERE id = ?1",
            params![
                job_id,
                posting.title,
                company_id,
                posting.location,
                posting.contract_type,
                posting.salary,
                posting.description,
                posting.requirements,
                posting.nice_to_have,
                posting.offer,
                posting.contact,
                posting.experience,
                posting.date_posted,
                posting.valid_through,
                posting.apply_url,
                posting.raw_json
            ],
        )?;
        if updated == 0 {
            bail!("no job with id {job_id}");
        }
        tx.commit()?;
        Ok(())
    }

    /// Stores one text field of a job; `None` clears it.
    pub fn set_job_field(&self, job_id: i64, field: JobField, value: Option<&str>) -> Result<()> {
        // The column name comes from a fixed list, never from user text.
        let sql = format!("UPDATE jobs SET {} = ?2 WHERE id = ?1", field.column());
        if self.conn.execute(&sql, params![job_id, value])? == 0 {
            bail!("no job with id {job_id}");
        }
        Ok(())
    }

    /// Stores the details shown in the overview of a job. The company is found or created by name.
    pub fn update_overview(&mut self, job_id: i64, o: &Overview) -> Result<()> {
        let tx = self.conn.transaction()?;
        let company_id = match &o.company {
            Some(name) => Some(upsert_company(
                &tx,
                &crate::posting::CompanyInfo {
                    name: name.clone(),
                    website: None,
                    logo_url: None,
                    about: None,
                },
            )?),
            None => None,
        };
        let updated = tx.execute(
            "UPDATE jobs SET title = ?2, company_id = ?3, location = ?4, contract_type = ?5,
                 salary = ?6, experience = ?7, valid_through = ?8
             WHERE id = ?1",
            params![
                job_id,
                o.title,
                company_id,
                o.location,
                o.contract_type,
                o.salary,
                o.experience,
                o.valid_through
            ],
        )?;
        if updated == 0 {
            bail!("no job with id {job_id}");
        }
        tx.commit()?;
        Ok(())
    }

    /// Stores the about text of the company of a job. All the company's jobs show it.
    pub fn set_company_about(&self, job_id: i64, about: Option<&str>) -> Result<()> {
        let updated = self.conn.execute(
            "UPDATE companies SET about = ?2 WHERE id = (SELECT company_id FROM jobs WHERE id = ?1)",
            params![job_id, about],
        )?;
        if updated == 0 {
            bail!("this job has no company yet. Set one in the overview first");
        }
        Ok(())
    }

    /// Writes the sorted categories of a tracked job. A category the reading left empty keeps its
    /// current value. The status is not changed.
    pub fn apply_categories(&mut self, job_id: i64, found: &crate::llm::Found) -> Result<()> {
        use crate::llm::join_items;
        let current: Option<String> = self
            .conn
            .query_row(
                "SELECT valid_through FROM jobs WHERE id = ?1",
                params![job_id],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        let found = found.with_current_closing(current.as_deref());
        let updated = self.conn.execute(
            "UPDATE jobs SET requirements = COALESCE(?2, requirements),
                 nice_to_have = COALESCE(?3, nice_to_have),
                 offer = COALESCE(?4, offer),
                 contact = COALESCE(?5, contact),
                 valid_through = COALESCE(?6, valid_through),
                 salary = COALESCE(?7, salary),
                 experience = COALESCE(?8, experience)
             WHERE id = ?1",
            params![
                job_id,
                join_items(&found.requirements),
                join_items(&found.nice_to_have),
                join_items(&found.offer),
                join_items(&found.contact),
                found.closing_date,
                found.salary,
                found.experience
            ],
        )?;
        if updated == 0 {
            bail!("no job with id {job_id}");
        }
        Ok(())
    }

    fn job_id_for_url(&self, url: &str) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row("SELECT id FROM jobs WHERE url = ?1", params![url], |r| {
                r.get(0)
            })
            .optional()?)
    }

    /// Records a status change at `at`, and makes it the job's current status. Returns `false`,
    /// and records nothing, when the job already has that status.
    pub fn set_status(&mut self, job_id: i64, status: Status, at: DateTime<Utc>) -> Result<bool> {
        let at = at.to_rfc3339();
        let tx = self.conn.transaction()?;
        let current: Option<String> = tx
            .query_row(
                "SELECT status FROM jobs WHERE id = ?1",
                params![job_id],
                |r| r.get(0),
            )
            .optional()?;
        if current.as_deref() == Some(status.as_str()) {
            return Ok(false);
        }
        let updated = tx.execute(
            "UPDATE jobs SET status = ?2, status_at = ?3 WHERE id = ?1",
            params![job_id, status.as_str(), at],
        )?;
        if updated == 0 {
            bail!("no job with id {job_id}");
        }
        tx.execute(
            "INSERT INTO status_events (job_id, status, at) VALUES (?1, ?2, ?3)",
            params![job_id, status.as_str(), at],
        )?;
        tx.commit()?;
        Ok(true)
    }

    pub fn list_jobs(&self) -> Result<Vec<Job>> {
        let mut stmt = self.conn.prepare(
            "SELECT j.id, j.url, j.title, c.name, c.website, c.logo_url, c.about,
                    j.location, j.contract_type, j.salary, j.description, j.date_posted,
                    j.valid_through, j.apply_url, j.status, j.status_at, j.created_at,
                    j.requirements, j.offer, j.contact, j.nice_to_have, j.experience
             FROM jobs j LEFT JOIN companies c ON c.id = j.company_id
             ORDER BY j.created_at DESC, j.id DESC",
        )?;
        let rows = stmt.query_map([], job_from_row)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
            .into_iter()
            .collect::<Result<Vec<_>>>()
    }

    pub fn job(&self, id: i64) -> Result<Option<Job>> {
        let mut stmt = self.conn.prepare(
            "SELECT j.id, j.url, j.title, c.name, c.website, c.logo_url, c.about,
                    j.location, j.contract_type, j.salary, j.description, j.date_posted,
                    j.valid_through, j.apply_url, j.status, j.status_at, j.created_at,
                    j.requirements, j.offer, j.contact, j.nice_to_have, j.experience
             FROM jobs j LEFT JOIN companies c ON c.id = j.company_id
             WHERE j.id = ?1",
        )?;
        let mut rows = stmt.query_map(params![id], job_from_row)?;
        match rows.next() {
            Some(row) => Ok(Some(row??)),
            None => Ok(None),
        }
    }

    /// Every status change ever recorded, for statistics.
    pub fn status_events(&self) -> Result<Vec<StatusEvent>> {
        let mut stmt = self
            .conn
            .prepare("SELECT job_id, status, at FROM status_events ORDER BY at, id")?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        let mut events = Vec::new();
        for row in rows {
            let (job_id, status, at) = row?;
            if let Some(status) = Status::parse(&status) {
                events.push(StatusEvent { job_id, status, at });
            }
        }
        Ok(events)
    }

    /// Status changes of one job, oldest first.
    pub fn job_history(&self, job_id: i64) -> Result<Vec<(Status, String)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT status, at FROM status_events WHERE job_id = ?1 ORDER BY at, id")?;
        let rows = stmt.query_map(params![job_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (status, at) = row?;
            if let Some(status) = Status::parse(&status) {
                out.push((status, at));
            }
        }
        Ok(out)
    }

    /// Adds a note to a job. Returns its id. A job can have any number of notes.
    pub fn add_note(&self, job_id: i64, body: &str) -> Result<i64> {
        let body = body.trim();
        if body.is_empty() {
            bail!("the note is empty");
        }
        self.conn.execute(
            "INSERT INTO notes (job_id, title, body, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![job_id, note_title(body), body, Utc::now().to_rfc3339()],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Replaces the text of a note. The title follows the new text.
    pub fn update_note(&self, note_id: i64, body: &str) -> Result<()> {
        let body = body.trim();
        if body.is_empty() {
            bail!("the note is empty");
        }
        let changed = self.conn.execute(
            "UPDATE notes SET title = ?2, body = ?3, updated_at = ?4 WHERE id = ?1",
            params![note_id, note_title(body), body, Utc::now().to_rfc3339()],
        )?;
        if changed == 0 {
            bail!("no note with id {note_id}");
        }
        Ok(())
    }

    /// Deletes one note. The job keeps its other notes.
    pub fn delete_note(&self, note_id: i64) -> Result<()> {
        if self
            .conn
            .execute("DELETE FROM notes WHERE id = ?1", params![note_id])?
            == 0
        {
            bail!("no note with id {note_id}");
        }
        Ok(())
    }

    /// Deletes a job with everything kept for it: its notes, attachments and status history.
    /// The company stays, since other jobs may use it.
    pub fn delete_job(&self, job_id: i64) -> Result<()> {
        if self
            .conn
            .execute("DELETE FROM jobs WHERE id = ?1", params![job_id])?
            == 0
        {
            bail!("no job with id {job_id}");
        }
        Ok(())
    }

    /// The text of one note, for editing.
    pub fn note(&self, note_id: i64) -> Result<Note> {
        self.conn
            .query_row(
                "SELECT id, title, body, created_at, updated_at FROM notes WHERE id = ?1",
                params![note_id],
                |row| {
                    Ok(Note {
                        id: row.get(0)?,
                        title: row.get(1)?,
                        body: row.get(2)?,
                        created_at: row.get(3)?,
                        updated_at: row.get(4)?,
                    })
                },
            )
            .map_err(|_| anyhow::anyhow!("no note with id {note_id}"))
    }

    pub fn notes(&self, job_id: i64) -> Result<Vec<Note>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, title, body, created_at, updated_at FROM notes WHERE job_id = ?1 ORDER BY created_at, id",
        )?;
        let rows = stmt.query_map(params![job_id], |row| {
            Ok(Note {
                id: row.get(0)?,
                title: row.get(1)?,
                body: row.get(2)?,
                created_at: row.get(3)?,
                updated_at: row.get(4)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Copies a file into the database as an attachment of `job_id`.
    pub fn add_attachment(
        &self,
        job_id: i64,
        kind: AttachmentKind,
        path: &Path,
    ) -> Result<Attachment> {
        let meta = fs::metadata(path).with_context(|| format!("Cannot read {}", path.display()))?;
        if !meta.is_file() {
            bail!("{} is not a file", path.display());
        }
        if meta.len() > MAX_ATTACHMENT_BYTES {
            bail!("{} is larger than 20 MB", path.display());
        }
        let content = fs::read(path).with_context(|| format!("Cannot read {}", path.display()))?;
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_string());
        let sha256 = hex(&Sha256::digest(&content));
        let added_at = Utc::now().to_rfc3339();
        self.conn.execute(
            "INSERT INTO attachments (job_id, kind, file_name, size_bytes, sha256, added_at, content)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                job_id,
                kind.as_str(),
                file_name,
                content.len() as i64,
                sha256,
                added_at,
                content
            ],
        )?;
        Ok(Attachment {
            id: self.conn.last_insert_rowid(),
            kind,
            file_name,
            size_bytes: meta.len() as i64,
            sha256,
            added_at,
        })
    }

    pub fn attachments(&self, job_id: i64) -> Result<Vec<Attachment>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, kind, file_name, size_bytes, sha256, added_at
             FROM attachments WHERE job_id = ?1 ORDER BY added_at, id",
        )?;
        let rows = stmt.query_map(params![job_id], |row| {
            let kind: String = row.get(1)?;
            Ok((
                row.get::<_, i64>(0)?,
                kind,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, kind, file_name, size_bytes, sha256, added_at) = row?;
            if let Some(kind) = AttachmentKind::parse(&kind) {
                out.push(Attachment {
                    id,
                    kind,
                    file_name,
                    size_bytes,
                    sha256,
                    added_at,
                });
            }
        }
        Ok(out)
    }

    /// One attachment by its id.
    pub fn attachment(&self, attachment_id: i64) -> Result<Option<Attachment>> {
        let job_id: Option<i64> = self
            .conn
            .query_row(
                "SELECT job_id FROM attachments WHERE id = ?1",
                params![attachment_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(match job_id {
            Some(job_id) => self
                .attachments(job_id)?
                .into_iter()
                .find(|a| a.id == attachment_id),
            None => None,
        })
    }

    /// Writes an attachment back out to `dest`.
    pub fn export_attachment(&self, attachment_id: i64, dest: &Path) -> Result<()> {
        let content: Vec<u8> = self
            .conn
            .query_row(
                "SELECT content FROM attachments WHERE id = ?1",
                params![attachment_id],
                |r| r.get(0),
            )
            .with_context(|| format!("no attachment with id {attachment_id}"))?;
        fs::write(dest, content).with_context(|| format!("Cannot write {}", dest.display()))
    }
}

/// Stores a company once, under its key. A company seen again only fills in what is still empty.
fn upsert_company(tx: &Transaction, company: &crate::posting::CompanyInfo) -> Result<i64> {
    let key = company_key(&company.name);
    tx.execute(
        "INSERT INTO companies (name, key, website, logo_url, about) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(key) DO UPDATE SET
            website = COALESCE(companies.website, excluded.website),
            logo_url = COALESCE(companies.logo_url, excluded.logo_url),
            about = COALESCE(companies.about, excluded.about)",
        params![
            company.name,
            key,
            company.website,
            company.logo_url,
            company.about
        ],
    )?;
    Ok(tx.query_row(
        "SELECT id FROM companies WHERE key = ?1",
        params![key],
        |r| r.get(0),
    )?)
}

/// Builds a `Job` from a row of the shared job query. Returns an inner error for a stored
/// status this version does not know, so it is reported rather than hidden.
fn job_from_row(row: &rusqlite::Row) -> rusqlite::Result<Result<Job>> {
    let status: String = row.get(14)?;
    let Some(status) = Status::parse(&status) else {
        return Ok(Err(anyhow::anyhow!(
            "unknown status '{status}' in the database"
        )));
    };
    Ok(Ok(Job {
        id: row.get(0)?,
        url: row.get(1)?,
        title: row.get(2)?,
        company: row.get(3)?,
        company_website: row.get(4)?,
        company_logo_url: row.get(5)?,
        company_about: row.get(6)?,
        location: row.get(7)?,
        contract_type: row.get(8)?,
        salary: row.get(9)?,
        description: row.get(10)?,
        requirements: row.get(17)?,
        offer: row.get(18)?,
        contact: row.get(19)?,
        nice_to_have: row.get(20)?,
        experience: row.get(21)?,
        date_posted: row.get(11)?,
        valid_through: row.get(12)?,
        apply_url: row.get(13)?,
        status,
        status_at: row.get(15)?,
        created_at: row.get(16)?,
    }))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::posting::CompanyInfo;
    use chrono::TimeZone;

    fn posting(url: &str, company: &str) -> Posting {
        Posting {
            url: url.to_string(),
            title: "Data Engineer".to_string(),
            company: Some(CompanyInfo {
                name: company.to_string(),
                website: Some("https://acme.example".to_string()),
                logo_url: None,
                about: Some("Weather stations.".to_string()),
            }),
            location: Some("Delft".to_string()),
            contract_type: None,
            salary: None,
            description: Some("Build pipelines.".to_string()),
            requirements: None,
            nice_to_have: None,
            offer: None,
            contact: None,
            experience: None,
            date_posted: None,
            valid_through: None,
            apply_url: Some(url.to_string()),
            raw_json: None,
        }
    }

    #[test]
    fn saving_twice_keeps_one_job() {
        let mut db = Db::open_in_memory().unwrap();
        let first = db
            .save_posting(&posting("https://acme.example/o/1", "Acme"))
            .unwrap();
        let SaveOutcome::Created(id) = first else {
            panic!("expected a new job");
        };
        assert_eq!(
            db.save_posting(&posting("https://acme.example/o/1", "Acme"))
                .unwrap(),
            SaveOutcome::AlreadyTracked(id)
        );
        let job = db.job(id).unwrap().unwrap();
        assert_eq!(job.status, Status::Saved);
        assert_eq!(job.company.as_deref(), Some("Acme"));
        assert_eq!(job.company_about.as_deref(), Some("Weather stations."));
        assert_eq!(db.list_jobs().unwrap().len(), 1);
    }

    #[test]
    fn status_history_tracks_every_change() {
        let mut db = Db::open_in_memory().unwrap();
        let SaveOutcome::Created(id) = db
            .save_posting(&posting("https://acme.example/o/2", "Acme"))
            .unwrap()
        else {
            panic!()
        };
        let t = Utc.with_ymd_and_hms(2026, 3, 1, 9, 0, 0).unwrap();
        db.set_status(id, Status::Applied, t).unwrap();
        db.set_status(id, Status::Rejected, t + chrono::Duration::days(10))
            .unwrap();

        let job = db.job(id).unwrap().unwrap();
        assert_eq!(job.status, Status::Rejected);
        // The first event is stamped with the real time of saving, so check the set, not the order.
        let mut events: Vec<Status> = db
            .status_events()
            .unwrap()
            .into_iter()
            .map(|e| e.status)
            .collect();
        events.sort_by_key(|s| s.as_str());
        assert_eq!(
            events,
            vec![Status::Applied, Status::Rejected, Status::Saved]
        );
    }

    #[test]
    fn setting_the_current_status_again_records_nothing() {
        let mut db = Db::open_in_memory().unwrap();
        let SaveOutcome::Created(id) = db
            .save_posting(&posting("https://acme.example/o/5", "Acme"))
            .unwrap()
        else {
            panic!()
        };
        let before = db.job(id).unwrap().unwrap();
        assert!(!db.set_status(id, Status::Saved, Utc::now()).unwrap());
        assert_eq!(db.job(id).unwrap().unwrap(), before);
        assert_eq!(db.status_events().unwrap().len(), 1);

        assert!(db.set_status(id, Status::Applied, Utc::now()).unwrap());
        assert!(!db.set_status(id, Status::Applied, Utc::now()).unwrap());
        assert_eq!(db.status_events().unwrap().len(), 2);
        assert!(db.set_status(9999, Status::Saved, Utc::now()).is_err());
    }

    #[test]
    fn a_job_keeps_many_markdown_notes_and_editing_one_leaves_the_others() {
        let mut db = Db::open_in_memory().unwrap();
        let SaveOutcome::Created(id) = db
            .save_posting(&posting("https://acme.example/o/9", "Acme"))
            .unwrap()
        else {
            panic!()
        };
        let first = db
            .add_note(id, "# Interview prep\n\n- Read about the team")
            .unwrap();
        let second = db.add_note(id, "Call with Sam on Monday").unwrap();
        assert_ne!(first, second);

        db.update_note(
            first,
            "# Interview prep, v2\n\n- Read about the team\n- Practise SQL",
        )
        .unwrap();
        let notes = db.notes(id).unwrap();
        assert_eq!(notes.len(), 2);
        assert_eq!(notes[0].title.as_deref(), Some("Interview prep, v2"));
        assert!(notes[0].body.contains("Practise SQL"));
        assert!(notes[0].updated_at.is_some());
        assert_eq!(notes[1].body, "Call with Sam on Monday");
        assert_eq!(notes[1].title.as_deref(), Some("Call with Sam on Monday"));
        assert!(notes[1].updated_at.is_none());
        assert!(db.update_note(first, "  ").is_err());
        assert!(db.update_note(9999, "x").is_err());
    }

    #[test]
    fn deleting_a_note_or_a_job_removes_what_was_kept_for_it() {
        let mut db = Db::open_in_memory().unwrap();
        let SaveOutcome::Created(id) = db
            .save_posting(&posting("https://acme.example/o/10", "Acme"))
            .unwrap()
        else {
            panic!()
        };
        let keep = db.add_note(id, "keep me").unwrap();
        let drop_me = db.add_note(id, "delete me").unwrap();
        db.delete_note(drop_me).unwrap();
        assert!(db.delete_note(drop_me).is_err());
        let notes = db.notes(id).unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].id, keep);

        db.delete_job(id).unwrap();
        assert!(db.job(id).unwrap().is_none());
        assert!(db.notes(id).unwrap().is_empty());
        assert!(db.delete_job(id).is_err());
    }

    #[test]
    fn company_keys_ignore_case_punctuation_and_legal_forms() {
        assert_eq!(company_key("Datacation B.V."), "datacation");
        assert_eq!(company_key("Datacation"), "datacation");
        assert_eq!(company_key("ACME  Inc."), "acme");
        assert_eq!(company_key("Shell Group"), "shell group");
        assert_eq!(company_key("Co"), "co");
    }

    #[test]
    fn a_company_written_two_ways_is_stored_once_with_all_its_roles() {
        let mut db = Db::open_in_memory().unwrap();
        db.save_posting(&posting("https://acme.example/o/31", "Acme"))
            .unwrap();
        let mut second = posting("https://acme.example/o/32", "Acme");
        second.company.as_mut().unwrap().name = "Acme B.V.".to_string();
        let SaveOutcome::Created(id2) = db.save_posting(&second).unwrap() else {
            panic!()
        };
        db.set_status(id2, Status::Applied, Utc::now()).unwrap();

        let companies: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM companies", [], |r| r.get(0))
            .unwrap();
        assert_eq!(companies, 1);
        let rows = db.company_rows().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "Acme");
        assert_eq!(rows[0].roles, 2);
        assert_eq!(rows[0].applications, 1);
        assert!(rows[0].first_applied.is_some());
    }

    #[test]
    fn existing_duplicate_companies_are_merged_when_the_keys_are_added() {
        let db = Db::open_in_memory().unwrap();
        // Rows as an older version stored them: no key, the same company twice.
        db.conn
            .execute(
                "INSERT INTO companies (name, website) VALUES ('Acme', NULL)",
                [],
            )
            .unwrap();
        db.conn.execute("INSERT INTO companies (name, website, about) VALUES ('Acme B.V.', 'https://acme.example', 'About Acme')", []).unwrap();
        db.conn.execute(
            "INSERT INTO jobs (url, title, company_id, status, status_at, created_at)
             SELECT 'https://acme.example/o/77', 'Engineer', id, 'saved', '2026-01-01', '2026-01-01' FROM companies WHERE name = 'Acme B.V.'",
            [],
        ).unwrap();
        db.migrate_company_keys().unwrap();

        let names: Vec<String> = {
            let mut stmt = db.conn.prepare("SELECT name FROM companies").unwrap();
            stmt.query_map([], |r| r.get(0))
                .unwrap()
                .map(|r| r.unwrap())
                .collect()
        };
        assert_eq!(names, vec!["Acme".to_string()]);
        let (website, about): (Option<String>, Option<String>) = db
            .conn
            .query_row("SELECT website, about FROM companies", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(website.as_deref(), Some("https://acme.example"));
        assert_eq!(about.as_deref(), Some("About Acme"));
        let linked: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM jobs WHERE company_id = (SELECT id FROM companies)",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(linked, 1);
    }

    #[test]
    fn applications_list_each_applied_role_with_its_time() {
        let mut db = Db::open_in_memory().unwrap();
        let SaveOutcome::Created(a) = db
            .save_posting(&posting("https://acme.example/o/41", "Acme"))
            .unwrap()
        else {
            panic!()
        };
        let SaveOutcome::Created(_b) = db
            .save_posting(&posting("https://other.example/o/42", "Other"))
            .unwrap()
        else {
            panic!()
        };
        db.set_status(a, Status::Applied, Utc::now()).unwrap();
        db.set_status(a, Status::Rejected, Utc::now()).unwrap();

        let all = db.application_rows(None).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].company.as_deref(), Some("Acme"));
        assert_eq!(all[0].status, "rejected");
        assert!(all[0].applied_at.is_some());
        assert_eq!(db.application_rows(Some("Other")).unwrap().len(), 0);
        assert_eq!(db.application_rows(Some("acme")).unwrap().len(), 1);
    }

    #[test]
    fn note_titles_come_from_the_first_heading_or_line() {
        assert_eq!(
            note_title("## Prep for Acme\nmore").as_deref(),
            Some("Prep for Acme")
        );
        assert_eq!(
            note_title("\n\nCall with Sam").as_deref(),
            Some("Call with Sam")
        );
        assert_eq!(note_title("   \n  "), None);
        let long = "x".repeat(100);
        assert_eq!(note_title(&long).unwrap().chars().count(), 60);
    }

    #[test]
    fn notes_and_attachments_are_kept_per_job() {
        let mut db = Db::open_in_memory().unwrap();
        let SaveOutcome::Created(id) = db
            .save_posting(&posting("https://acme.example/o/3", "Acme"))
            .unwrap()
        else {
            panic!()
        };
        db.add_note(id, "  Recruiter: Sam  ").unwrap();
        assert!(db.add_note(id, "   ").is_err());
        let notes = db.notes(id).unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].body, "Recruiter: Sam");

        let dir = std::env::temp_dir().join(format!("jtracker-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("cv.pdf");
        fs::write(&file, b"%PDF-1.4 test").unwrap();
        let att = db.add_attachment(id, AttachmentKind::Cv, &file).unwrap();
        assert_eq!(att.file_name, "cv.pdf");
        assert_eq!(att.size_bytes, 13);
        let listed = db.attachments(id).unwrap();
        assert_eq!(listed, vec![att.clone()]);

        let out = dir.join("exported.pdf");
        db.export_attachment(att.id, &out).unwrap();
        assert_eq!(fs::read(&out).unwrap(), b"%PDF-1.4 test");
        let _ = fs::remove_dir_all(&dir);
    }
}
