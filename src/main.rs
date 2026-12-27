// Copyright (C) 2026 taylanot
// SPDX-License-Identifier: AGPL-3.0-or-later

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use jtracker::db::{AttachmentKind, Db, SaveOutcome, Status};
use jtracker::import::import_url;
use jtracker::stats::{self, Window};
use jtracker::tui;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(
    name = "jtracker",
    version,
    about = "Track job applications: save postings from their URL, keep notes and attachments, and see rejection statistics."
)]
struct Cli {
    /// Path to the tracker database (default: jtracker/jtracker.db in the user's data directory)
    #[arg(short, long, env = "JTRACKER_DB", value_name = "FILE", global = true)]
    db: Option<PathBuf>,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Open the interactive tracker (the default)
    Tui,
    /// Fetch a job page from its URL and save the job, its company and description
    Add {
        url: String,
    },
    /// List tracked jobs
    /// Each company once, with its roles and how many of them were applied for.
    Companies,
    /// Each role applied for, with the time it was applied. Optionally for one company.
    Applications {
        /// Only this company, by name.
        #[arg(long)]
        company: Option<String>,
    },
    /// List a job's notes, with the ids that `note-rm` takes.
    Notes {
        id: i64,
    },
    /// Delete one note of a job.
    NoteRm {
        note_id: i64,
    },
    /// Delete a job with its notes, files and status history.
    Rm {
        id: i64,
        /// Delete without asking first.
        #[arg(long)]
        yes: bool,
    },
    List,
    /// Set a job's status: saved, applied, interview, accepted, rejected or withdrawn (or 1-6)
    Set {
        id: i64,
        status: String,
    },
    /// Read a tracked job's page again, to pick up details such as requirements or a closing date
    Refresh {
        id: i64,
    },
    /// Add a note to a job: the words given, a Markdown file (--file), or text written in your
    /// editor (--edit). A job can have any number of notes.
    Note {
        id: i64,
        /// The note's text, when neither --file nor --edit is given.
        text: Vec<String>,
        /// Read the note from this Markdown file.
        #[arg(long, value_name = "FILE", conflicts_with = "edit")]
        file: Option<PathBuf>,
        /// Write the note in $VISUAL or $EDITOR.
        #[arg(long)]
        edit: bool,
    },
    /// Attach a file (for example your CV or motivation letter) to a job
    Attach {
        id: i64,
        file: PathBuf,
        /// cv, motivation or other
        #[arg(long, default_value = "other")]
        kind: String,
    },
    /// List the files attached to a job, or to every job
    Attachments {
        /// Only this job
        id: Option<i64>,
    },
    /// Save an attached file back out of the database
    Export {
        /// The attachment's id (see `attachments`)
        attachment_id: i64,
        /// A folder, or a new file name. Default: ~/Downloads (or the current folder)
        #[arg(long, value_name = "PATH")]
        to: Option<PathBuf>,
    },
    /// Open an attached file with the program your desktop uses for it
    Open {
        /// The attachment's id (see `attachments`)
        attachment_id: i64,
    },
    /// Show statistics for a period: rejections, rejection rate and time to rejection
    Stats {
        /// First day, YYYY-MM-DD (use with --to)
        #[arg(long)]
        from: Option<String>,
        /// Last day, YYYY-MM-DD, inclusive
        #[arg(long)]
        to: Option<String>,
        /// Otherwise: the last N days (default 90)
        #[arg(long, default_value_t = 90)]
        days: i64,
    },
}

/// `$XDG_DATA_HOME/jtracker/jtracker.db`, or `~/.local/share/jtracker/jtracker.db`.
fn default_db_path() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("jtracker").join("jtracker.db")
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let path = cli.db.unwrap_or_else(default_db_path);
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let mut db = Db::open(&path)?;

    match cli.command.unwrap_or(Command::Tui) {
        Command::Tui => tui::run(&mut db)?,
        Command::Add { url } => {
            println!("Fetching {url} …");
            let imported =
                import_url(&url, &db.companies_with_about()?, &mut print_progress).await?;
            let posting = imported.posting.clone();
            match db.save_posting(&posting)? {
                SaveOutcome::Created(id) => {
                    db.add_note(id, &imported.note())?;
                    println!(
                        "Saved #{id}: {} at {} (read by {})",
                        posting.title,
                        posting
                            .company
                            .as_ref()
                            .map_or("unknown company", |c| c.name.as_str()),
                        imported.engine.name()
                    );
                }
                SaveOutcome::AlreadyTracked(id) => {
                    println!(
                        "Already tracked as #{id}: {}. Nothing was changed.",
                        posting.title
                    )
                }
            }
        }
        Command::Refresh { id } => {
            let Some(job) = db.job(id)? else {
                anyhow::bail!("no job with id {id}");
            };
            println!("Fetching {} …", job.url);
            let imported =
                import_url(&job.url, &db.companies_with_about()?, &mut print_progress).await?;
            let posting = imported.posting.clone();
            db.update_posting(id, &posting)?;
            db.add_note(id, &imported.note())?;
            println!(
                "Refreshed #{id}: {} (read by {})",
                posting.title,
                imported.engine.name()
            );
        }
        Command::List => {
            let jobs = db.list_jobs()?;
            if jobs.is_empty() {
                println!("No jobs tracked yet. Add one with: jtracker add <URL>");
            }
            for job in jobs {
                println!(
                    "#{:<4} {:<11} {} — {}",
                    job.id,
                    job.status.label(),
                    job.title,
                    job.company.as_deref().unwrap_or("unknown company")
                );
            }
        }
        Command::Set { id, status } => {
            let status = parse_status(&status)?;
            if db.set_status(id, status, chrono::Utc::now())? {
                println!("#{id} is now {}", status.label());
            } else {
                println!("#{id} is already {}. Nothing was changed.", status.label());
            }
        }
        Command::Companies => {
            let rows = db.company_rows()?;
            if rows.is_empty() {
                println!("No companies yet. Add a job with: jtracker add <URL>");
            }
            for row in rows {
                println!(
                    "{}  roles {}  applied {}  first {}  last {}{}",
                    row.name,
                    row.roles,
                    row.applications,
                    row.first_applied
                        .as_deref()
                        .map_or("-".to_string(), short_time),
                    row.last_applied
                        .as_deref()
                        .map_or("-".to_string(), short_time),
                    row.website.map(|w| format!("  {w}")).unwrap_or_default()
                );
            }
        }
        Command::Applications { company } => {
            let rows = db.application_rows(company.as_deref())?;
            if rows.is_empty() {
                println!("No applications recorded yet.");
            }
            for row in rows {
                println!(
                    "{}  {}  {}  now {}",
                    row.applied_at
                        .as_deref()
                        .map_or("-".to_string(), short_time),
                    row.company.as_deref().unwrap_or("unknown company"),
                    row.role,
                    row.status
                );
            }
        }
        Command::Notes { id } => {
            let notes = db.notes(id)?;
            if notes.is_empty() {
                println!("No notes on #{id}. Add one with: jtracker note {id} --edit");
            }
            for note in notes {
                println!(
                    "note {:<4} {}  {}",
                    note.id,
                    note.created_at.get(..10).unwrap_or(&note.created_at),
                    note.title.as_deref().unwrap_or("(untitled)")
                );
            }
        }
        Command::NoteRm { note_id } => {
            db.delete_note(note_id)?;
            println!("Note {note_id} deleted");
        }
        Command::Rm { id, yes } => {
            let Some(job) = db.job(id)? else {
                bail!("no job with id {id}");
            };
            if !yes {
                println!(
                    "Delete #{id} \"{}\" with its notes, files and status history? Type y to confirm:",
                    job.title
                );
                let mut answer = String::new();
                std::io::stdin().read_line(&mut answer)?;
                if !matches!(answer.trim(), "y" | "Y" | "yes") {
                    println!("Nothing deleted.");
                    return Ok(());
                }
            }
            db.delete_job(id)?;
            println!("Deleted #{id}: {}", job.title);
        }
        Command::Note {
            id,
            text,
            file,
            edit,
        } => {
            let body = if let Some(path) = file {
                std::fs::read_to_string(&path)
                    .with_context(|| format!("cannot read {}", path.display()))?
            } else if edit {
                match jtracker::editor::edit_text("")? {
                    Some(text) => text,
                    None => {
                        println!("Nothing written; no note was added.");
                        return Ok(());
                    }
                }
            } else {
                text.join(" ")
            };
            db.add_note(id, &body)?;
            println!("Note added to #{id}");
        }
        Command::Attach { id, file, kind } => {
            let kind = AttachmentKind::parse(&kind)
                .with_context(|| format!("unknown kind '{kind}' (use cv, motivation or other)"))?;
            let att = db.add_attachment(id, kind, &file)?;
            println!(
                "Attached {} to #{id} ({}, sha256 {})",
                att.file_name,
                kind.label(),
                &att.sha256[..12]
            );
        }
        Command::Attachments { id } => {
            let jobs = match id {
                Some(id) => vec![db
                    .job(id)?
                    .ok_or_else(|| anyhow::anyhow!("no job with id {id}"))?],
                None => db.list_jobs()?,
            };
            let mut any = false;
            for job in jobs {
                for att in db.attachments(job.id)? {
                    any = true;
                    println!(
                        "{:>4}  job #{:<4} {:<10} {} ({} KB)",
                        att.id,
                        job.id,
                        att.kind.label(),
                        att.file_name,
                        (att.size_bytes + 1023) / 1024
                    );
                }
            }
            if !any {
                println!("No attachments. Add one with: jtracker attach <JOB_ID> <FILE>");
            }
        }
        Command::Export { attachment_id, to } => {
            let att = db.attachment(attachment_id)?.ok_or_else(|| {
                anyhow::anyhow!("no attachment with id {attachment_id} (see: jtracker attachments)")
            })?;
            let path = jtracker::files::save_attachment(&db, &att, to.as_deref())?;
            println!("Saved {}", path.display());
        }
        Command::Open { attachment_id } => {
            let att = db.attachment(attachment_id)?.ok_or_else(|| {
                anyhow::anyhow!("no attachment with id {attachment_id} (see: jtracker attachments)")
            })?;
            let path = jtracker::files::open_attachment(&db, &att)?;
            println!("Opened {}", path.display());
        }
        Command::Stats { from, to, days } => {
            let now = chrono::Utc::now();
            let window = match (from, to) {
                (None, None) => Window::last_days(days, now),
                (Some(from), Some(to)) => {
                    Window::between(stats::parse_day(&from)?, stats::parse_day(&to)?)?
                }
                (Some(from), None) => Window::between(stats::parse_day(&from)?, now.date_naive())?,
                (None, Some(_)) => bail!("--to needs --from"),
            };
            let report = stats::report(&db.status_events()?, window);
            print_report(&report);
        }
    }
    Ok(())
}

fn parse_status(raw: &str) -> Result<Status> {
    if let Some(status) = Status::parse(&raw.to_ascii_lowercase()) {
        return Ok(status);
    }
    match raw.chars().next().filter(|_| raw.len() == 1).and_then(Status::from_key) {
        Some(status) => Ok(status),
        None => bail!("unknown status '{raw}' (saved, applied, interview, accepted, rejected, withdrawn or 1-6)"),
    }
}

fn print_report(r: &stats::Report) {
    let day = |t: chrono::DateTime<chrono::Utc>| t.format("%Y-%m-%d").to_string();
    println!(
        "Period: {} → {}",
        day(r.window.from),
        day(r.window.to - chrono::Duration::days(1))
    );
    println!();
    for (status, n) in &r.changes {
        println!("  {:<10} {n}", status.label());
    }
    println!();
    println!("Applied in period:        {}", r.applications);
    println!("Rejected (of those):      {}", r.rejected_applications);
    match r.rejection_rate {
        Some(rate) => println!("Rejection rate:           {:.0}%", rate * 100.0),
        None => println!("Rejection rate:           –"),
    }
    match r.median_days_to_reject {
        Some(days) => println!("Median days to rejection: {days:.1}"),
        None => println!("Median days to rejection: –"),
    }
    if !r.rejects_by_month.is_empty() {
        println!();
        println!("Rejections by month:");
        let max = r
            .rejects_by_month
            .iter()
            .map(|(_, n)| *n)
            .max()
            .unwrap_or(1)
            .max(1);
        for (month, n) in &r.rejects_by_month {
            let bar = "█".repeat((*n * 30).div_ceil(max));
            println!("  {month}  {n:>3}  {bar}");
        }
    }
}

/// The date and time of a stored timestamp, to the minute.
fn short_time(stamp: &str) -> String {
    stamp.get(..16).unwrap_or(stamp).replace('T', " ")
}

/// Prints a progress line as each step of an import or LLM call runs.
fn print_progress(message: String) {
    println!("  {message}");
}
