// Copyright (C) 2026 taylanot
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The interactive tracker: a searchable job list, a reader for each job, and a statistics tab.
//!
//! Keys on the Jobs tab depend on where the focus is:
//! - the list: `j`/`k` move, `g`/`G` jump, `l` or `Enter` open the job for reading;
//! - the details: `j`/`k` and `PgUp`/`PgDn` scroll, `[`/`]` jump between sections, `g`/`G`
//!   go to the top or end, `Enter` expands the reader to the full screen, `h` or `Esc` go back.

use crate::clipboard;
use crate::db::{
    Attachment, AttachmentKind, CompanyRole, CompanyRow, Db, Job, Note, SaveOutcome, Status,
};
use crate::editor;
use crate::fieldedit::{self, Target};
use crate::files;
use crate::import::{import_in_background, Imported};
use crate::llm::Update;
use crate::reader;
use crate::stats::{report, Report, Window};
use crate::theme::{self, BORDER_TYPE};
use crate::vimedit::{Outcome, VimEditor};
use anyhow::Result;
use chrono::Utc;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Bar, BarChart, BarGroup, Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap,
};
use ratatui::{Frame, Terminal};
use std::io;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::Duration;

/// Periods offered on the statistics tab. `None` means all recorded history.
const PERIODS: [(&str, Option<i64>); 4] = [
    ("Last 30 days", Some(30)),
    ("Last 90 days", Some(90)),
    ("Last year", Some(365)),
    ("All time", None),
];
const DEFAULT_PERIOD: usize = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Jobs,
    Companies,
    Stats,
}

/// Where keys go on the Jobs tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    List,
    Detail,
}

/// A deletion waiting for the user to press `y`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Confirm {
    Job { id: i64, title: String },
    Note { id: i64 },
}

/// A note to write in the editor: a new one for a job, or an existing one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditRequest {
    New(i64),
    Existing(i64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Prompt {
    AddUrl,
    Attach,
    Search,
}

/// The fields `E` can open, in the order of the reader's sections; each is the section number.
const FIELD_CHOICES: [usize; 7] = [0, 1, 2, 3, 4, 5, 6];

/// A job field open in the vim-style editor.
struct FieldEdit {
    editor: VimEditor,
    target: Target,
    job_id: i64,
    job_title: String,
}

pub struct App {
    tab: Tab,
    jobs: Vec<Job>,
    filter: Option<Status>,
    /// Text search over the jobs; empty means no search.
    query: String,
    list: ListState,
    focus: Focus,
    /// The reader fills the whole screen.
    maximized: bool,
    history: Vec<(Status, String)>,
    notes: Vec<Note>,
    /// Index of the note that `e` edits. `usize::MAX` means the newest one.
    note_index: usize,
    /// The attachment picked in the Attachments section (past the end means the newest).
    attachment_index: usize,
    /// Set by a key that wants the editor; the event loop opens it with the terminal suspended.
    editing: Option<EditRequest>,
    /// A deletion that needs `y` to go ahead.
    confirm: Option<Confirm>,
    attachments: Vec<Attachment>,
    /// First visible line of the details, in the wrapped layout.
    detail_scroll: usize,
    /// Heading line of each section in the wrapped layout, from the last draw.
    detail_starts: Vec<usize>,
    /// The section the reader is on. Set by `[`/`]`, and by scrolling.
    section: usize,
    /// Total lines and visible rows of the details, from the last draw.
    detail_lines: usize,
    detail_view: usize,
    prompt: Option<(Prompt, String)>,
    /// A field being edited with the vim-style editor, which takes over the screen and the keys.
    field_edit: Option<FieldEdit>,
    /// The field chosen in the picker that `E` opens: an index into `FIELD_CHOICES`.
    field_pick: Option<usize>,
    /// Every company, once, with what was applied for there.
    companies: Vec<CompanyRow>,
    company_list: ListState,
    /// The roles of the company selected on the Companies tab.
    company_roles: Vec<CompanyRole>,
    period: usize,
    report: Report,
    status: String,
    fetching: Option<Receiver<Update<Imported>>>,
    /// The job being read again, when the running fetch is a refresh rather than a new add.
    refreshing: Option<i64>,
    /// A Claude reading of a job's text, while it is running: the job id and the result channel.
    quit: bool,
}

impl App {
    pub fn new(db: &Db) -> Result<Self> {
        let mut app = Self {
            tab: Tab::Jobs,
            field_edit: None,
            field_pick: None,
            companies: Vec::new(),
            company_list: ListState::default(),
            company_roles: Vec::new(),
            jobs: Vec::new(),
            filter: None,
            query: String::new(),
            list: ListState::default(),
            focus: Focus::List,
            maximized: false,
            history: Vec::new(),
            notes: Vec::new(),
            note_index: usize::MAX,
            attachment_index: usize::MAX,
            editing: None,
            confirm: None,
            attachments: Vec::new(),
            detail_scroll: 0,
            detail_starts: Vec::new(),
            section: 0,
            detail_lines: 0,
            detail_view: 0,
            prompt: None,
            period: DEFAULT_PERIOD,
            report: report(&[], Window::all_time(Utc::now())),
            status: "Ready. Press / to search, a to add a job by URL.".to_string(),
            fetching: None,
            refreshing: None,
            quit: false,
        };
        app.reload(db, None)?;
        Ok(app)
    }

    /// Reloads jobs, statistics and the selected job's details. `keep` selects that job id if
    /// it is still listed.
    fn reload(&mut self, db: &Db, keep: Option<i64>) -> Result<()> {
        self.jobs = db.list_jobs()?;
        let visible = self.visible_indices();
        let selected = keep
            .and_then(|id| visible.iter().position(|&i| self.jobs[i].id == id))
            .or_else(|| {
                (!visible.is_empty())
                    .then(|| self.list.selected().unwrap_or(0).min(visible.len() - 1))
            });
        self.list.select(selected);
        self.load_detail(db)?;
        self.load_companies(db)?;
        self.compute_report(db)
    }

    fn load_companies(&mut self, db: &Db) -> Result<()> {
        self.companies = db.company_rows()?;
        let len = self.companies.len();
        let selected = self
            .company_list
            .selected()
            .unwrap_or(0)
            .min(len.saturating_sub(1));
        self.company_list.select((len > 0).then_some(selected));
        self.load_company_roles(db)
    }

    fn load_company_roles(&mut self, db: &Db) -> Result<()> {
        self.company_roles = match self
            .company_list
            .selected()
            .and_then(|i| self.companies.get(i))
        {
            Some(company) => db.company_roles(&company.name)?,
            None => Vec::new(),
        };
        Ok(())
    }

    fn step_company(&mut self, delta: isize, db: &Db) -> Result<()> {
        let len = self.companies.len();
        if len == 0 {
            return Ok(());
        }
        let current = self.company_list.selected().unwrap_or(0) as isize;
        let next = (current + delta).clamp(0, len as isize - 1) as usize;
        self.company_list.select(Some(next));
        self.load_company_roles(db)
    }

    /// Reloads the list after a search or filter change, keeping the selected job if possible.
    fn refresh_list(&mut self, db: &Db) -> Result<()> {
        let keep = self.selected_job().map(|j| j.id);
        self.reload(db, keep)
    }

    fn load_detail(&mut self, db: &Db) -> Result<()> {
        let id = self.selected_job().map(|j| j.id);
        self.notes = match id {
            Some(id) => db.notes(id)?,
            None => Vec::new(),
        };
        self.note_index = self.note_index.min(self.notes.len().saturating_sub(1));
        self.attachments = match id {
            Some(id) => db.attachments(id)?,
            None => Vec::new(),
        };
        self.attachment_index = self
            .attachment_index
            .min(self.attachments.len().saturating_sub(1));
        self.history = match id {
            Some(id) => db.job_history(id)?,
            None => Vec::new(),
        };
        Ok(())
    }

    fn compute_report(&mut self, db: &Db) -> Result<()> {
        let events = db.status_events()?;
        self.report = report(&events, self.window());
        Ok(())
    }

    fn window(&self) -> Window {
        let now = Utc::now();
        match PERIODS[self.period].1 {
            Some(days) => Window::last_days(days, now),
            None => Window::all_time(now),
        }
    }

    fn visible_indices(&self) -> Vec<usize> {
        let query = self.query.trim().to_lowercase();
        self.jobs
            .iter()
            .enumerate()
            .filter(|(_, j)| self.filter.is_none_or(|f| j.status == f))
            .filter(|(_, j)| query.is_empty() || matches_query(j, &query))
            .map(|(i, _)| i)
            .collect()
    }

    fn selected_job(&self) -> Option<&Job> {
        let visible = self.visible_indices();
        self.list
            .selected()
            .and_then(|pos| visible.get(pos))
            .map(|&i| &self.jobs[i])
    }

    /// Selects a position in the visible list and loads its details.
    fn select_pos(&mut self, pos: Option<usize>, db: &Db) -> Result<()> {
        self.list.select(pos);
        self.detail_scroll = 0;
        self.section = 0;
        self.note_index = usize::MAX;
        self.attachment_index = usize::MAX;
        self.load_detail(db)
    }

    fn step(&mut self, delta: isize, db: &Db) -> Result<()> {
        let len = self.visible_indices().len();
        if len == 0 {
            return Ok(());
        }
        let current = self.list.selected().unwrap_or(0) as isize;
        let next = (current + delta).clamp(0, len as isize - 1) as usize;
        if Some(next) != self.list.selected() {
            self.select_pos(Some(next), db)?;
        }
        Ok(())
    }

    fn max_scroll(&self) -> usize {
        self.detail_lines.saturating_sub(self.detail_view)
    }

    fn scroll_by(&mut self, delta: isize) {
        let next = (self.detail_scroll as isize + delta).max(0) as usize;
        self.detail_scroll = next.min(self.max_scroll());
        self.section = reader::current_section(&self.detail_starts, self.detail_scroll);
    }

    fn scroll_to(&mut self, line: usize) {
        self.detail_scroll = line.min(self.max_scroll());
        self.section = reader::current_section(&self.detail_starts, self.detail_scroll);
    }

    /// Moves to the next or previous section. The section stays selected even when the text
    /// cannot scroll that far, so the highlight always follows the jump.
    fn jump_section(&mut self, forward: bool) {
        let count = self.detail_starts.len();
        if count == 0 {
            return;
        }
        self.section = if forward {
            (self.section + 1).min(count - 1)
        } else {
            self.section.saturating_sub(1)
        };
        let line = self.detail_starts[self.section];
        self.detail_scroll = line.min(self.max_scroll());
    }

    fn cycle_filter(&mut self) {
        self.filter = match self.filter {
            None => Some(Status::Saved),
            Some(s) => Status::ALL
                .iter()
                .position(|&x| x == s)
                .and_then(|i| Status::ALL.get(i + 1).copied()),
        };
    }

    fn open_link(&mut self) {
        let Some(url) = self.selected_job().map(|j| j.url.clone()) else {
            self.status = "Select a job first".to_string();
            return;
        };
        let opener = if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        let spawned = Command::new(opener)
            .arg(&url)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        self.status = match spawned {
            Ok(mut child) => {
                // Reap the opener in the background so it does not linger as a zombie.
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                format!("Opened {url}")
            }
            Err(err) => format!("Could not open a browser with {opener}: {err}"),
        };
    }

    /// Follows the background import: progress lines go to the status line, and the posting is
    /// saved (or refreshed) once the import has finished.
    fn poll_fetch(&mut self, db: &mut Db) -> Result<()> {
        let mut done = None;
        if let Some(rx) = &self.fetching {
            loop {
                match rx.try_recv() {
                    Ok(Update::Progress(message)) => self.status = message,
                    Ok(Update::Done(result)) => {
                        done = Some(result);
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        done = Some(Err("the import ended unexpectedly".to_string()));
                        break;
                    }
                }
            }
        }
        let Some(result) = done else {
            return Ok(());
        };
        self.fetching = None;
        match (result, self.refreshing.take()) {
            (Ok(imported), Some(id)) => {
                db.update_posting(id, &imported.posting)?;
                db.add_note(id, &imported.note())?;
                self.status = format!(
                    "Refreshed: {} (read by {})",
                    imported.posting.title,
                    imported.engine.name()
                );
                self.reload(db, Some(id))?;
            }
            (Err(message), Some(_)) => {
                self.status = format!("Could not refresh the job: {message}")
            }
            (Ok(imported), None) => match db.save_posting(&imported.posting)? {
                SaveOutcome::Created(id) => {
                    db.add_note(id, &imported.note())?;
                    self.status = format!(
                        "Saved: {} (read by {})",
                        imported.posting.title,
                        imported.engine.name()
                    );
                    self.filter = None;
                    self.query.clear();
                    self.reload(db, Some(id))?;
                }
                SaveOutcome::AlreadyTracked(id) => {
                    self.status = format!(
                        "Already tracked: {}. Nothing was changed.",
                        imported.posting.title
                    );
                    self.reload(db, Some(id))?;
                }
            },
            (Err(message), None) => self.status = format!("Could not add the job: {message}"),
        }
        Ok(())
    }
}

fn matches_query(job: &Job, query: &str) -> bool {
    [
        Some(job.title.as_str()),
        job.company.as_deref(),
        job.location.as_deref(),
        job.description.as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|field| field.to_lowercase().contains(query))
}

/// Runs the tracker until the user quits.
pub fn run(db: &mut Db) -> Result<()> {
    let mut app = App::new(db)?;

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout))?;

    let result = event_loop(&mut terminal, &mut app, db);

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;
    result
}

fn event_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut App,
    db: &mut Db,
) -> Result<()> {
    loop {
        app.poll_fetch(db)?;
        terminal.draw(|f| draw(f, app))?;
        if app.quit {
            break;
        }
        if event::poll(Duration::from_millis(100))? {
            if let Event::Key(key) = event::read()? {
                if key.kind == KeyEventKind::Press {
                    handle_key(app, key, db)?;
                }
            }
        }
        if let Some(request) = app.editing.take() {
            run_editor(terminal, app, db, request)?;
        }
    }
    Ok(())
}

/// Opens a note in the editor. The TUI leaves the alternate screen while the editor runs, and
/// comes back afterwards. The saved text is stored as the note.
fn run_editor(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    app: &mut App,
    db: &mut Db,
    request: EditRequest,
) -> Result<()> {
    let initial = match request {
        EditRequest::New(_) => String::new(),
        EditRequest::Existing(note_id) => db.note(note_id)?.body,
    };
    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    let edited = editor::edit_text(&initial);
    enable_raw_mode()?;
    execute!(terminal.backend_mut(), EnterAlternateScreen)?;
    terminal.clear()?;

    match edited {
        Err(err) => app.status = format!("The note was not saved: {err:#}"),
        Ok(None) => app.status = "Nothing changed; the note was not saved.".to_string(),
        Ok(Some(text)) => {
            match request {
                EditRequest::New(job_id) => {
                    db.add_note(job_id, &text)?;
                    app.status = "Note added".to_string();
                    app.note_index = usize::MAX;
                }
                EditRequest::Existing(note_id) => {
                    db.update_note(note_id, &text)?;
                    app.status = "Note saved".to_string();
                }
            }
            app.load_detail(db)?;
        }
    }
    Ok(())
}

fn handle_key(app: &mut App, key: KeyEvent, db: &mut Db) -> Result<()> {
    if app.field_edit.is_some() {
        return field_edit_key(app, key, db);
    }
    if app.field_pick.is_some() {
        return field_pick_key(app, key, db);
    }
    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
        app.quit = true;
        return Ok(());
    }
    if let Some((prompt, _)) = app.prompt.clone() {
        return handle_prompt_key(app, key, db, prompt);
    }
    if let Some(pending) = app.confirm.take() {
        if matches!(key.code, KeyCode::Char('y') | KeyCode::Char('Y')) {
            return perform_delete(app, db, pending);
        }
        app.status = "Delete cancelled.".to_string();
        return Ok(());
    }

    match key.code {
        KeyCode::Char('q') => app.quit = true,
        KeyCode::Tab => {
            app.tab = match app.tab {
                Tab::Jobs => Tab::Companies,
                Tab::Companies => Tab::Stats,
                Tab::Stats => Tab::Jobs,
            };
        }
        _ if app.tab == Tab::Companies => companies_key(app, key, db)?,
        _ if app.tab == Tab::Stats => stats_key(app, key, db)?,
        _ => jobs_key(app, key, db)?,
    }
    Ok(())
}

/// `E`: asks which field of the selected job to edit. The section being read is preselected.
fn start_field_pick(app: &mut App) {
    if app.selected_job().is_none() {
        app.status = "Select a job first".to_string();
        return;
    }
    let current = FIELD_CHOICES
        .iter()
        .position(|&s| s == app.section)
        .unwrap_or(0);
    app.field_pick = Some(current);
    app.status = "Choose the field to edit: j k or 1-7 move, Enter edits, Esc cancels.".to_string();
}

fn field_pick_key(app: &mut App, key: KeyEvent, db: &Db) -> Result<()> {
    let Some(index) = app.field_pick else {
        return Ok(());
    };
    let last = FIELD_CHOICES.len() - 1;
    match key.code {
        KeyCode::Char('j') | KeyCode::Down => app.field_pick = Some((index + 1).min(last)),
        KeyCode::Char('k') | KeyCode::Up => app.field_pick = Some(index.saturating_sub(1)),
        KeyCode::Char(d @ '1'..='7') => app.field_pick = Some(d as usize - '1' as usize),
        KeyCode::Enter => {
            app.field_pick = None;
            start_field_edit(app, db, FIELD_CHOICES[index])?;
        }
        KeyCode::Esc | KeyCode::Char('q') => {
            app.field_pick = None;
            app.status = "Edit cancelled.".to_string();
        }
        _ => {}
    }
    Ok(())
}

/// Opens the field behind `section` of the selected job in the editor.
fn start_field_edit(app: &mut App, db: &Db, section: usize) -> Result<()> {
    let Some(id) = app.selected_job().map(|j| j.id) else {
        app.status = "Select a job first".to_string();
        return Ok(());
    };
    let Some(target) = fieldedit::target_for_section(section) else {
        return Ok(());
    };
    let Some(job) = db.job(id)? else {
        return Ok(());
    };
    let text = fieldedit::initial_text(&job, target);
    app.field_edit = Some(FieldEdit {
        editor: VimEditor::new(&text, clipboard::open()),
        target,
        job_id: id,
        job_title: job.title,
    });
    app.status = format!(
        "Editing {}. Press i to type, :w to save, :wq to save and close.",
        fieldedit::label(target)
    );
    Ok(())
}

fn field_edit_key(app: &mut App, key: KeyEvent, db: &mut Db) -> Result<()> {
    let Some(edit) = app.field_edit.as_mut() else {
        return Ok(());
    };
    edit.editor.handle_key(key);
    match edit.editor.take_outcome() {
        Some(Outcome::Save { close }) => {
            let (id, target) = (edit.job_id, edit.target);
            match fieldedit::save(db, id, target, &edit.editor.text()) {
                Ok(()) => {
                    edit.editor.mark_saved();
                    if close {
                        app.field_edit = None;
                    }
                    app.status = format!("Saved {}.", fieldedit::label(target));
                    app.reload(db, Some(id))?;
                }
                Err(err) => edit.editor.set_message(&format!("Not saved: {err:#}")),
            }
        }
        Some(Outcome::Discard) => {
            app.field_edit = None;
            app.status = "Edit discarded.".to_string();
        }
        None => {}
    }
    Ok(())
}

/// The attachment picked with `(` and `)`; the newest one until another is picked.
fn picked_attachment(app: &App) -> Option<crate::db::Attachment> {
    app.attachments
        .get(
            app.attachment_index
                .min(app.attachments.len().saturating_sub(1)),
        )
        .cloned()
}

fn companies_key(app: &mut App, key: KeyEvent, db: &Db) -> Result<()> {
    let last = app.companies.len().saturating_sub(1) as isize;
    match key.code {
        KeyCode::Char('j') | KeyCode::Down => app.step_company(1, db)?,
        KeyCode::Char('k') | KeyCode::Up => app.step_company(-1, db)?,
        KeyCode::Char('g') => app.step_company(-last, db)?,
        KeyCode::Char('G') => app.step_company(last, db)?,
        _ => {}
    }
    Ok(())
}

fn stats_key(app: &mut App, key: KeyEvent, db: &Db) -> Result<()> {
    match key.code {
        KeyCode::Char('[') => {
            app.period = app.period.saturating_sub(1);
            app.compute_report(db)?;
        }
        KeyCode::Char(']') => {
            app.period = (app.period + 1).min(PERIODS.len() - 1);
            app.compute_report(db)?;
        }
        _ => {}
    }
    Ok(())
}

fn jobs_key(app: &mut App, key: KeyEvent, db: &mut Db) -> Result<()> {
    let detail = app.focus == Focus::Detail;
    let page = app.detail_view.saturating_sub(2).max(1) as isize;
    let last_pos = app.visible_indices().len().checked_sub(1);
    match key.code {
        KeyCode::Down | KeyCode::Char('j') => {
            if detail {
                app.scroll_by(1)
            } else {
                app.step(1, db)?
            }
        }
        KeyCode::Up | KeyCode::Char('k') => {
            if detail {
                app.scroll_by(-1)
            } else {
                app.step(-1, db)?
            }
        }
        KeyCode::PageDown => {
            if detail {
                app.scroll_by(page)
            } else {
                app.step(10, db)?
            }
        }
        KeyCode::PageUp => {
            if detail {
                app.scroll_by(-page)
            } else {
                app.step(-10, db)?
            }
        }
        KeyCode::Home | KeyCode::Char('g') => {
            if detail {
                app.scroll_to(0)
            } else {
                app.select_pos(Some(0), db)?
            }
        }
        KeyCode::End | KeyCode::Char('G') => {
            if detail {
                app.scroll_to(usize::MAX)
            } else {
                app.select_pos(last_pos, db)?
            }
        }
        KeyCode::Right | KeyCode::Char('l') => app.focus = Focus::Detail,
        KeyCode::Left | KeyCode::Char('h') => {
            app.focus = Focus::List;
            app.maximized = false;
        }
        KeyCode::Enter => {
            if app.focus == Focus::List {
                app.focus = Focus::Detail;
                app.maximized = true;
            } else {
                app.maximized = !app.maximized;
            }
        }
        KeyCode::Char(']') if detail => app.jump_section(true),
        KeyCode::Char('[') if detail => app.jump_section(false),
        KeyCode::Esc => {
            if !app.query.is_empty() {
                app.query.clear();
                app.refresh_list(db)?;
            } else if app.maximized {
                app.maximized = false;
            } else if detail {
                app.focus = Focus::List;
            }
        }
        KeyCode::Char('/') => app.prompt = Some((Prompt::Search, app.query.clone())),
        KeyCode::Char('o') => app.open_link(),
        KeyCode::Char('F') => {
            app.cycle_filter();
            let first = (!app.visible_indices().is_empty()).then_some(0);
            app.select_pos(first, db)?;
        }
        KeyCode::Char('a') => app.prompt = Some((Prompt::AddUrl, String::new())),
        KeyCode::Char('r') => match app.selected_job().map(|j| (j.id, j.url.clone())) {
            Some((id, url)) => {
                app.status = format!("Reading {url} again …");
                app.refreshing = Some(id);
                app.fetching = Some(import_in_background(url, db.companies_with_about()?));
            }
            None => app.status = "Select a job first".to_string(),
        },
        KeyCode::Char('n') => match app.selected_job().map(|j| j.id) {
            Some(id) => app.editing = Some(EditRequest::New(id)),
            None => app.status = "Select a job first".to_string(),
        },
        KeyCode::Char('E') => start_field_pick(app),
        KeyCode::Char('e') => match app
            .notes
            .get(app.note_index.min(app.notes.len().saturating_sub(1)))
        {
            Some(note) => app.editing = Some(EditRequest::Existing(note.id)),
            None => app.status = "No note to edit. Press n to write one.".to_string(),
        },
        KeyCode::Char('x') => match app.focus {
            Focus::List => match app.selected_job().map(|j| (j.id, j.title.clone())) {
                Some((id, title)) => {
                    app.status = format!(
                        "Delete job #{id} \"{title}\" with its notes, files and history? y confirms, any other key cancels."
                    );
                    app.confirm = Some(Confirm::Job { id, title });
                }
                None => app.status = "Select a job first".to_string(),
            },
            Focus::Detail => match app
                .notes
                .get(app.note_index.min(app.notes.len().saturating_sub(1)))
            {
                Some(note) => {
                    app.status = "Delete this note? y confirms, any other key cancels.".to_string();
                    app.confirm = Some(Confirm::Note { id: note.id });
                }
                None => app.status = "No note to delete.".to_string(),
            },
        },
        KeyCode::Char('(') => {
            app.attachment_index = app
                .attachment_index
                .min(app.attachments.len())
                .saturating_sub(1)
        }
        KeyCode::Char(')') => {
            if !app.attachments.is_empty() {
                app.attachment_index = (app.attachment_index.min(app.attachments.len() - 1) + 1)
                    .min(app.attachments.len() - 1);
            }
        }
        KeyCode::Char('s') => match picked_attachment(app) {
            Some(att) => {
                app.status = match files::save_attachment(db, &att, None) {
                    Ok(path) => format!("Saved {}", path.display()),
                    Err(err) => format!("Could not save {}: {err:#}", att.file_name),
                };
            }
            None => app.status = "No attachment to save. Press f to attach one.".to_string(),
        },
        KeyCode::Char('O') => match picked_attachment(app) {
            Some(att) => {
                app.status = match files::open_attachment(db, &att) {
                    Ok(_) => format!("Opened {}", att.file_name),
                    Err(err) => format!("Could not open {}: {err:#}", att.file_name),
                };
            }
            None => app.status = "No attachment to open. Press f to attach one.".to_string(),
        },
        KeyCode::Char('{') => {
            app.note_index = app.note_index.min(app.notes.len()).saturating_sub(1)
        }
        KeyCode::Char('}') => {
            if !app.notes.is_empty() {
                app.note_index =
                    (app.note_index.min(app.notes.len() - 1) + 1).min(app.notes.len() - 1);
            }
        }
        KeyCode::Char('f') => {
            if app.selected_job().is_some() {
                app.prompt = Some((Prompt::Attach, String::new()));
            } else {
                app.status = "Select a job first".to_string();
            }
        }
        KeyCode::Char(c) => {
            if let Some(status) = Status::from_key(c) {
                if let Some((id, title)) = app.selected_job().map(|j| (j.id, j.title.clone())) {
                    app.status = if db.set_status(id, status, Utc::now())? {
                        format!("{title}: {}", status.label())
                    } else {
                        format!("{title}: already {}", status.label())
                    };
                    app.refresh_list(db)?;
                } else {
                    app.status = "Select a job first".to_string();
                }
            }
        }
        _ => {}
    }
    Ok(())
}

/// Deletes what the user confirmed. A job takes its notes, files and status history with it.
fn perform_delete(app: &mut App, db: &mut Db, pending: Confirm) -> Result<()> {
    match pending {
        Confirm::Job { id, title } => {
            db.delete_job(id)?;
            app.status = format!("Deleted job #{id}: {title}");
            app.focus = Focus::List;
            app.reload(db, None)?;
        }
        Confirm::Note { id } => {
            db.delete_note(id)?;
            app.status = "Note deleted.".to_string();
            app.load_detail(db)?;
        }
    }
    Ok(())
}

fn handle_prompt_key(app: &mut App, key: KeyEvent, db: &mut Db, prompt: Prompt) -> Result<()> {
    let mut text = app.prompt.take().map(|(_, t)| t).unwrap_or_default();
    match key.code {
        KeyCode::Esc => {
            if prompt == Prompt::Search {
                app.query.clear();
                app.refresh_list(db)?;
            }
        }
        KeyCode::Enter => {
            if prompt == Prompt::Search {
                app.query = text.trim().to_string();
                app.refresh_list(db)?;
            } else {
                submit(app, db, prompt, &text)?;
            }
        }
        KeyCode::Backspace => {
            text.pop();
            keep_prompt(app, prompt, text, db)?;
        }
        KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
            text.push(c);
            keep_prompt(app, prompt, text, db)?;
        }
        _ => app.prompt = Some((prompt, text)),
    }
    Ok(())
}

/// Keeps an open prompt, and for search applies the text to the list as it is typed.
fn keep_prompt(app: &mut App, prompt: Prompt, text: String, db: &Db) -> Result<()> {
    if prompt == Prompt::Search {
        app.query = text.clone();
        app.refresh_list(db)?;
    }
    app.prompt = Some((prompt, text));
    Ok(())
}

fn submit(app: &mut App, db: &mut Db, prompt: Prompt, text: &str) -> Result<()> {
    let text = text.trim();
    match prompt {
        Prompt::AddUrl => {
            if text.is_empty() {
                app.status = "No URL entered".to_string();
            } else {
                app.status = format!("Fetching {text} …");
                app.fetching = Some(import_in_background(
                    text.to_string(),
                    db.companies_with_about()?,
                ));
            }
        }
        Prompt::Attach => {
            let Some(id) = app.selected_job().map(|j| j.id) else {
                return Ok(());
            };
            let (kind, path) = match text.split_once(' ') {
                Some((word, rest)) if AttachmentKind::parse(word).is_some() => (
                    AttachmentKind::parse(word).unwrap_or(AttachmentKind::Other),
                    rest.trim(),
                ),
                _ => (AttachmentKind::Other, text),
            };
            match db.add_attachment(id, kind, &expand_home(path)) {
                Ok(att) => {
                    app.status = format!("Attached {} ({})", att.file_name, kind.label());
                    app.load_detail(db)?;
                }
                Err(err) => app.status = format!("{err:#}"),
            }
        }
        Prompt::Search => {}
    }
    Ok(())
}

fn expand_home(raw: &str) -> PathBuf {
    match raw.strip_prefix("~/") {
        Some(rest) => std::env::var_os("HOME")
            .map(|home| PathBuf::from(home).join(rest))
            .unwrap_or_else(|| PathBuf::from(raw)),
        None => PathBuf::from(raw),
    }
}

// ---------------------------------------------------------------------------
// Drawing
// ---------------------------------------------------------------------------

pub fn draw(f: &mut Frame, app: &mut App) {
    let width = f.area().width.max(1) as usize;
    let header = header_lines(app, width);
    let help = help_lines(&help_pairs(app), width);
    let status = if let Some(edit) = &app.field_edit {
        edit.editor.status_line()
    } else if app.fetching.is_some() {
        format!("⟳ {}", app.status)
    } else {
        app.status.clone()
    };
    // The help bar and the status line take as many rows as their text needs at this width.
    let status_rows = reader::wrap_text(&status, width).len().max(1) as u16;
    let rows = Layout::vertical([
        Constraint::Length(header.len() as u16),
        Constraint::Min(0),
        Constraint::Length(help.len() as u16),
        Constraint::Length(status_rows),
    ])
    .split(f.area());

    f.render_widget(Paragraph::new(header), rows[0]);
    match app.tab {
        Tab::Jobs => draw_jobs(f, app, rows[1]),
        Tab::Companies => draw_companies(f, app, rows[1]),
        Tab::Stats => draw_stats(f, app, rows[1]),
    }
    f.render_widget(Paragraph::new(help), rows[2]);
    f.render_widget(
        Paragraph::new(Span::styled(status, theme::text())).wrap(Wrap { trim: false }),
        rows[3],
    );

    if let Some(edit) = app.field_edit.as_mut() {
        draw_field_edit(f, rows[1], edit);
    }
    if let Some(index) = app.field_pick {
        draw_field_pick(f, rows[1], index);
    }
    if let Some((prompt, text)) = &app.prompt {
        draw_prompt(f, rows[1], *prompt, text);
    }
}

/// The list of editable fields, centred over the work area.
fn draw_field_pick(f: &mut Frame, body: Rect, index: usize) {
    let height = (FIELD_CHOICES.len() as u16 + 2).min(body.height);
    let width = 34.min(body.width);
    let area = Rect {
        x: body.x + body.width.saturating_sub(width) / 2,
        y: body.y + body.height.saturating_sub(height) / 2,
        width,
        height,
    };
    let items: Vec<ListItem> = FIELD_CHOICES
        .iter()
        .enumerate()
        .map(|(n, &section)| {
            let label = fieldedit::target_for_section(section).map_or("", fieldedit::label);
            ListItem::new(Line::from(vec![
                Span::styled(format!("{} ", n + 1), theme::muted()),
                Span::styled(label.to_string(), theme::text()),
            ]))
        })
        .collect();
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BORDER_TYPE)
        .border_style(theme::border(true))
        .title(Line::from(Span::styled(
            " Edit which field? ",
            theme::accent(theme::ORANGE),
        )));
    let mut state = ListState::default();
    state.select(Some(index));
    f.render_widget(Clear, area);
    f.render_stateful_widget(
        List::new(items)
            .block(block)
            .highlight_style(theme::selected())
            .highlight_symbol("▍ "),
        area,
        &mut state,
    );
}

/// The editor, drawn over the whole work area.
fn draw_field_edit(f: &mut Frame, area: Rect, edit: &mut FieldEdit) {
    f.render_widget(Clear, area);
    let title = format!(
        " Edit {} · {} ",
        fieldedit::label(edit.target),
        edit.job_title
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BORDER_TYPE)
        .border_style(theme::border(true))
        .title(Line::from(Span::styled(title, theme::title())));
    let inner = block.inner(area);
    f.render_widget(block, area);
    let rows = edit
        .editor
        .view(inner.width as usize, inner.height as usize);
    f.render_widget(Paragraph::new(rows), inner);
}

/// The header rows: the title and tabs, then the summary on its own row if it does not fit beside
/// them, then a rule. Returns the lines for the given width.
fn header_lines(app: &App, width: usize) -> Vec<Line<'static>> {
    let tab_span = |label: &str, active: bool| {
        if active {
            Span::styled(format!(" {label} "), theme::accent(theme::TEAL))
        } else {
            Span::styled(format!(" {label} "), theme::muted())
        }
    };
    let total = app.jobs.len();
    let in_progress = app
        .jobs
        .iter()
        .filter(|j| matches!(j.status, Status::Applied | Status::Interview))
        .count();
    let rejected = app
        .jobs
        .iter()
        .filter(|j| j.status == Status::Rejected)
        .count();
    let summary = format!("{total} tracked · {in_progress} in progress · {rejected} rejected");
    let title = vec![
        Span::styled("  ◆ jtracker  ", theme::accent(theme::ORANGE)),
        tab_span("Jobs", app.tab == Tab::Jobs),
        Span::styled("│", theme::muted()),
        tab_span("Companies", app.tab == Tab::Companies),
        tab_span("Stats", app.tab == Tab::Stats),
    ];
    let title_width: usize = title.iter().map(|s| s.content.chars().count()).sum();
    let mut lines = Vec::new();
    if title_width + 4 + summary.chars().count() <= width {
        let mut row = title;
        row.push(Span::styled(format!("    {summary}"), theme::muted()));
        lines.push(Line::from(row));
    } else {
        lines.push(Line::from(title));
        lines.push(Line::from(Span::styled(
            format!("  {summary}"),
            theme::muted(),
        )));
    }
    lines.push(Line::from(Span::styled(
        "─".repeat(width),
        Style::default().fg(theme::GREY),
    )));
    lines
}

/// How many rows `text` takes when it is drawn at `width`, breaking only at spaces. Unlike
/// `wrap_text`, the spaces in the text are kept, because they are drawn.
fn drawn_rows(text: &str, width: usize) -> usize {
    let width = width.max(1);
    let mut rows = 1;
    let mut col = 0;
    for (i, word) in text.split(' ').enumerate() {
        if i > 0 {
            col += 1;
        }
        let len = word.chars().count();
        if len == 0 {
            continue;
        }
        if col + len > width && col > 0 {
            rows += 1;
            col = 0;
        }
        col += len;
        // A word wider than the pane is broken across rows.
        while col > width {
            rows += 1;
            col -= width;
        }
    }
    rows
}

/// The keys shown in the help bar for the current screen.
fn help_pairs(app: &App) -> Vec<(&'static str, &'static str)> {
    if app.field_pick.is_some() {
        return vec![
            ("j k", "choose"),
            ("1–7", "jump"),
            ("Enter", "edit"),
            ("Esc", "cancel"),
        ];
    }
    if app.field_edit.is_some() {
        return vec![
            ("i a o", "insert"),
            ("Esc", "normal"),
            ("v V", "select"),
            ("y d c", "copy/cut/change"),
            ("p P", "paste"),
            ("u", "undo"),
            (":w", "save"),
            (":wq", "save+close"),
            (":q!", "discard"),
        ];
    }
    match (app.tab, app.focus) {
        (Tab::Stats, _) => vec![("[ ]", "period"), ("tab", "jobs"), ("q", "quit")],
        (Tab::Companies, _) => vec![
            ("j k", "move"),
            ("g G", "top/end"),
            ("tab", "stats"),
            ("q", "quit"),
        ],
        (Tab::Jobs, Focus::Detail) => vec![
            ("j k", "scroll"),
            ("[ ]", "section"),
            ("g G", "top/end"),
            ("h", "back"),
            ("Enter", "expand"),
            ("o", "open link"),
            ("n", "new note"),
            ("E", "edit field"),
            ("e", "edit note"),
            ("{ }", "pick note"),
            ("x", "delete note"),
            ("f", "attach"),
            ("( )", "pick file"),
            ("s", "save file"),
            ("O", "open file"),
            ("1–6", "status"),
            ("q", "quit"),
        ],
        (Tab::Jobs, Focus::List) => vec![
            ("j k", "move"),
            ("g G", "top/end"),
            ("l", "read"),
            ("/", "search"),
            ("a", "add URL"),
            ("n", "new note"),
            ("E", "edit field"),
            ("e", "edit note"),
            ("{ }", "pick note"),
            ("x", "delete job"),
            ("f", "attach"),
            ("1–6", "status"),
            ("F", "filter"),
            ("o", "open link"),
            ("tab", "stats"),
            ("q", "quit"),
        ],
    }
}

/// Lays the help entries out in rows no wider than `width`, so that none is cut off.
fn help_lines(pairs: &[(&str, &str)], width: usize) -> Vec<Line<'static>> {
    let mut rows: Vec<Vec<Span<'static>>> = vec![Vec::new()];
    let mut used = 0;
    for (key, label) in pairs {
        let key_text = format!(" {key} ");
        let label_text = format!("{label}   ");
        let needed = key_text.chars().count() + label_text.chars().count();
        if used > 0 && used + needed > width {
            rows.push(Vec::new());
            used = 0;
        }
        let row = rows.last_mut().expect("at least one row");
        row.push(Span::styled(key_text, theme::key()));
        row.push(Span::styled(label_text, theme::muted()));
        used += needed;
    }
    rows.into_iter().map(Line::from).collect()
}

fn draw_jobs(f: &mut Frame, app: &mut App, area: Rect) {
    let has_jobs = !app.visible_indices().is_empty();
    if app.maximized && has_jobs {
        draw_detail(f, app, area);
        return;
    }
    // Side by side when there is room; the list goes above the details in a narrow window, so
    // that job titles keep a readable width.
    if area.width < NARROW_WIDTH {
        let rows =
            Layout::vertical([Constraint::Percentage(40), Constraint::Percentage(60)]).split(area);
        draw_job_list(f, app, rows[0]);
        draw_detail(f, app, rows[1]);
    } else {
        let cols = Layout::horizontal([Constraint::Percentage(38), Constraint::Percentage(62)])
            .split(area);
        draw_job_list(f, app, cols[0]);
        draw_detail(f, app, cols[1]);
    }
}

/// The Companies tab: every company once on the left; its details and roles on the right.
fn draw_companies(f: &mut Frame, app: &mut App, area: Rect) {
    let (left, right) = if area.width < NARROW_WIDTH {
        let rows =
            Layout::vertical([Constraint::Percentage(40), Constraint::Percentage(60)]).split(area);
        (rows[0], rows[1])
    } else {
        let cols = Layout::horizontal([Constraint::Percentage(38), Constraint::Percentage(62)])
            .split(area);
        (cols[0], cols[1])
    };

    let list_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BORDER_TYPE)
        .border_style(theme::border(true))
        .title(Line::from(Span::styled(
            format!(" Companies · {} ", app.companies.len()),
            theme::title(),
        )));
    if app.companies.is_empty() {
        let lines = vec![
            Line::raw(""),
            Line::from(Span::styled("  No companies yet.", theme::muted())),
            Line::from(Span::styled(
                "  A company appears when you add one of its jobs.",
                theme::muted(),
            )),
        ];
        f.render_widget(Paragraph::new(lines).block(list_block), left);
    } else {
        let inner = (left.width as usize).saturating_sub(4).max(10);
        let items: Vec<ListItem> = app
            .companies
            .iter()
            .map(|c| {
                let mut lines = Vec::new();
                for part in reader::wrap_text(&c.name, inner) {
                    lines.push(Line::from(Span::styled(part, theme::title())));
                }
                let meta = format!("{} roles · {} applied", c.roles, c.applications);
                lines.push(Line::from(Span::styled(meta, theme::muted())));
                lines.push(Line::raw(""));
                ListItem::new(lines)
            })
            .collect();
        let list = List::new(items)
            .block(list_block)
            .highlight_style(theme::selected())
            .highlight_symbol("▍ ");
        f.render_stateful_widget(list, left, &mut app.company_list);
    }

    let detail_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BORDER_TYPE)
        .border_style(theme::border(false))
        .title(Line::from(Span::styled(" Company ", theme::title())));
    let Some(company) = app
        .company_list
        .selected()
        .and_then(|i| app.companies.get(i))
    else {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "  Nothing selected",
                theme::muted(),
            )))
            .block(detail_block),
            right,
        );
        return;
    };
    let width = (right.width as usize).saturating_sub(2).max(10);
    let mut lines: Vec<Line> = Vec::new();
    for part in reader::wrap_text(&company.name, width) {
        lines.push(Line::from(Span::styled(part, theme::accent(theme::TEAL))));
    }
    if let Some(site) = &company.website {
        for part in reader::wrap_text(site, width) {
            lines.push(Line::from(Span::styled(part, theme::muted())));
        }
    }
    lines.push(Line::raw(""));
    lines.push(Line::from(Span::styled(
        "About",
        theme::accent(theme::ORANGE),
    )));
    match &company.about {
        Some(about) => {
            for line in about.lines() {
                for part in reader::wrap_text(line, width) {
                    lines.push(Line::from(Span::styled(part, theme::text())));
                }
            }
        }
        None => lines.push(Line::from(Span::styled(
            "No company text stored yet.",
            theme::muted(),
        ))),
    }
    lines.push(Line::raw(""));
    lines.push(Line::from(Span::styled(
        "Roles",
        theme::accent(theme::GREEN),
    )));
    if app.company_roles.is_empty() {
        lines.push(Line::from(Span::styled("No roles yet.", theme::muted())));
    }
    for role in &app.company_roles {
        for part in reader::wrap_text(&role.title, width) {
            lines.push(Line::from(Span::styled(part, theme::title())));
        }
        let when = match &role.applied_at {
            Some(stamp) => format!(
                "applied {}",
                stamp.get(..16).unwrap_or(stamp).replace('T', " ")
            ),
            None => "not applied".to_string(),
        };
        lines.push(Line::from(Span::styled(
            format!("  {} · {when}", role.status),
            theme::muted(),
        )));
        lines.push(Line::raw(""));
    }
    f.render_widget(
        Paragraph::new(lines)
            .block(detail_block)
            .wrap(Wrap { trim: false }),
        right,
    );
}

/// Below this width the job list and the details are stacked instead of side by side.
const NARROW_WIDTH: u16 = 90;

fn draw_job_list(f: &mut Frame, app: &mut App, area: Rect) {
    let focused = app.focus == Focus::List;
    let filter = app
        .filter
        .map_or("all".to_string(), |s| s.label().to_lowercase());
    let search = if app.query.is_empty() {
        String::new()
    } else {
        format!(" · /{}", app.query)
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BORDER_TYPE)
        .border_style(theme::border(focused))
        .title(Line::from(Span::styled(
            format!(" Jobs · {filter}{search} "),
            theme::title(),
        )));

    let visible = app.visible_indices();
    if visible.is_empty() {
        let message = if app.jobs.is_empty() {
            vec!["  No jobs yet.", "  Press a and paste a job URL."]
        } else {
            vec!["  No jobs match.", "  Esc clears the search, F the filter."]
        };
        let mut lines = vec![Line::raw("")];
        lines.extend(
            message
                .into_iter()
                .map(|m| Line::from(Span::styled(m, theme::muted()))),
        );
        f.render_widget(Paragraph::new(lines).block(block), area);
        return;
    }

    // Inside the borders and beside the two-column highlight symbol.
    let inner = (area.width as usize).saturating_sub(4).max(10);
    let items: Vec<ListItem> = visible
        .iter()
        .map(|&i| {
            let job = &app.jobs[i];
            let company = job
                .company
                .clone()
                .unwrap_or_else(|| "unknown company".to_string());
            let place = job.location.clone().unwrap_or_default();
            let badge = format!(" {} ", job.status.label());
            let indent = badge.chars().count() + 1;
            let mut lines = Vec::new();
            for (n, part) in reader::wrap_text(&job.title, inner.saturating_sub(indent))
                .into_iter()
                .enumerate()
            {
                let lead = if n == 0 {
                    vec![
                        Span::styled(badge.clone(), theme::badge(job.status)),
                        Span::raw(" "),
                    ]
                } else {
                    vec![Span::raw(" ".repeat(indent))]
                };
                let mut spans = lead;
                spans.push(Span::styled(part, theme::title()));
                lines.push(Line::from(spans));
            }
            let meta = format!(
                "{company}{}",
                if place.is_empty() {
                    String::new()
                } else {
                    format!(" · {place}")
                }
            );
            for part in reader::wrap_text(&meta, inner.saturating_sub(4)) {
                lines.push(Line::from(Span::styled(
                    format!("    {part}"),
                    theme::muted(),
                )));
            }
            lines.push(Line::raw(""));
            ListItem::new(lines)
        })
        .collect();

    let list = List::new(items)
        .block(block)
        .highlight_style(theme::selected())
        .highlight_symbol("▍ ");
    f.render_stateful_widget(list, area, &mut app.list);
}

fn draw_detail(f: &mut Frame, app: &mut App, area: Rect) {
    let focused = app.focus == Focus::Detail;
    let hint = if app.maximized {
        " reading · Esc back "
    } else {
        ""
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BORDER_TYPE)
        .border_style(theme::border(focused))
        .title(Line::from(vec![
            Span::styled(" Details ", theme::title()),
            Span::styled(hint, theme::muted()),
        ]));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let Some(job) = app.selected_job().cloned() else {
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "  Nothing selected",
                theme::muted(),
            ))),
            inner,
        );
        return;
    };

    let selected_note = app.note_index.min(app.notes.len().saturating_sub(1));
    let sections = reader::build_sections(
        &job,
        &app.notes,
        selected_note,
        &app.attachments,
        app.attachment_index
            .min(app.attachments.len().saturating_sub(1)),
        &app.history,
        inner.width as usize,
    );
    let (lines, starts) = reader::flatten(&sections);
    app.detail_lines = lines.len();
    app.detail_starts = starts.clone();

    // Section tabs, with the section under the scroll position highlighted. They take as many
    // rows as the pane's width needs.
    app.section = app.section.min(sections.len().saturating_sub(1));
    let current = app.section;
    let max = app.max_scroll();
    let mut tabs: Vec<Span> = Vec::new();
    for (i, section) in sections.iter().enumerate() {
        let style = if i == current {
            theme::accent(section.color)
        } else {
            theme::muted()
        };
        tabs.push(Span::styled(format!(" {} ", section.title), style));
    }
    let position = (app.detail_scroll * 100)
        .checked_div(max)
        .map_or_else(|| "all".to_string(), |percent| format!("{percent}%"));
    tabs.push(Span::styled(format!("  {position}"), theme::muted()));
    let tab_text: String = tabs.iter().map(|t| t.content.as_ref()).collect();
    let tab_rows = drawn_rows(&tab_text, inner.width as usize) as u16;

    app.detail_view = inner.height.saturating_sub(tab_rows) as usize;
    app.detail_scroll = app.detail_scroll.min(app.max_scroll());
    let rows = Layout::vertical([Constraint::Length(tab_rows), Constraint::Min(0)]).split(inner);
    f.render_widget(
        Paragraph::new(Line::from(tabs)).wrap(Wrap { trim: false }),
        rows[0],
    );

    let visible: Vec<Line> = lines
        .into_iter()
        .skip(app.detail_scroll)
        .take(app.detail_view)
        .collect();
    f.render_widget(Paragraph::new(visible), rows[1]);
}

fn draw_stats(f: &mut Frame, app: &App, area: Rect) {
    if area.width < NARROW_WIDTH {
        // Narrow window: the summary and the status chart are stacked, each at full width.
        let rows = Layout::vertical([
            Constraint::Length(3),
            Constraint::Length(14),
            Constraint::Length(12),
            Constraint::Min(6),
        ])
        .split(area);
        draw_period(f, app, rows[0]);
        draw_summary(f, app, rows[1]);
        draw_status_chart(f, app, rows[2]);
        draw_rejects_chart(f, app, rows[3]);
        return;
    }
    let rows = Layout::vertical([
        Constraint::Length(3),
        Constraint::Length(12),
        Constraint::Min(6),
    ])
    .split(area);
    draw_period(f, app, rows[0]);
    let cols =
        Layout::horizontal([Constraint::Percentage(42), Constraint::Percentage(58)]).split(rows[1]);
    draw_summary(f, app, cols[0]);
    draw_status_chart(f, app, cols[1]);
    draw_rejects_chart(f, app, rows[2]);
}

fn draw_period(f: &mut Frame, app: &App, area: Rect) {
    let window = app.report.window;
    let period_block = Block::default()
        .borders(Borders::ALL)
        .border_type(BORDER_TYPE)
        .border_style(theme::border(true))
        .title(Line::from(Span::styled(" Period ", theme::title())));
    let period_line = Line::from(vec![
        Span::styled(" ◂ ", theme::key()),
        Span::styled(
            PERIODS[app.period].0.to_string(),
            theme::accent(theme::TEAL),
        ),
        Span::styled(" ▸ ", theme::key()),
        Span::styled(
            format!(
                "   {} → {}",
                window.from.format("%Y-%m-%d"),
                (window.to - chrono::Duration::days(1)).format("%Y-%m-%d")
            ),
            theme::muted(),
        ),
    ]);
    f.render_widget(Paragraph::new(period_line).block(period_block), area);
}

fn draw_summary(f: &mut Frame, app: &App, area: Rect) {
    let r = &app.report;
    let rate = r
        .rejection_rate
        .map_or("–".to_string(), |x| format!("{:.0}%", x * 100.0));
    let median = r
        .median_days_to_reject
        .map_or("–".to_string(), |d| format!("{d:.1} days"));
    let row = |label: &str, value: String, color| {
        Line::from(vec![
            Span::styled(format!("  {label:<26}"), theme::muted()),
            Span::styled(value, theme::accent(color)),
        ])
    };
    let lines = vec![
        Line::raw(""),
        row("Applied in period", r.applications.to_string(), theme::TEAL),
        row(
            "Rejected in period",
            r.count(Status::Rejected).to_string(),
            theme::PINK,
        ),
        row("Rejection rate", rate, theme::PINK),
        row("Median days to rejection", median, theme::ORANGE),
        row(
            "Interviews in period",
            r.count(Status::Interview).to_string(),
            theme::YELLOW,
        ),
        row(
            "Accepted in period",
            r.count(Status::Accepted).to_string(),
            theme::GREEN,
        ),
        row(
            "Withdrawn in period",
            r.count(Status::Withdrawn).to_string(),
            theme::BROWN,
        ),
        Line::raw(""),
        Line::from(Span::styled(
            "  Rate = applications in the period that were later rejected.",
            theme::muted(),
        )),
    ];
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BORDER_TYPE)
        .border_style(theme::border(false))
        .title(Line::from(Span::styled(" Summary ", theme::title())));
    f.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        area,
    );
}

fn draw_status_chart(f: &mut Frame, app: &App, area: Rect) {
    let bars: Vec<Bar> = Status::ALL
        .iter()
        .map(|&s| {
            Bar::default()
                .value(app.report.count(s) as u64)
                .label(Line::from(s.label()))
                .style(Style::default().fg(theme::status_color(s)))
                .value_style(
                    Style::default()
                        .fg(theme::TEXT)
                        .add_modifier(Modifier::BOLD),
                )
        })
        .collect();
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BORDER_TYPE)
        .border_style(theme::border(false))
        .title(Line::from(Span::styled(
            " Status changes in period ",
            theme::title(),
        )));
    let chart = BarChart::default()
        .block(block)
        .data(BarGroup::default().bars(&bars))
        .bar_width(9)
        .bar_gap(2);
    f.render_widget(chart, area);
}

fn draw_rejects_chart(f: &mut Frame, app: &App, area: Rect) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BORDER_TYPE)
        .border_style(theme::border(false))
        .title(Line::from(Span::styled(
            " Rejections by month ",
            theme::title(),
        )));
    if app.report.rejects_by_month.is_empty() {
        let text = Paragraph::new(Line::from(Span::styled(
            "  No rejections in this period.",
            theme::muted(),
        )))
        .block(block);
        f.render_widget(text, area);
        return;
    }
    let bars: Vec<Bar> = app
        .report
        .rejects_by_month
        .iter()
        .map(|(month, n)| {
            Bar::default()
                .value(*n as u64)
                .label(Line::from(month.clone()))
                .style(Style::default().fg(theme::PINK))
                .value_style(
                    Style::default()
                        .fg(theme::TEXT)
                        .add_modifier(Modifier::BOLD),
                )
        })
        .collect();
    let chart = BarChart::default()
        .block(block)
        .data(BarGroup::default().bars(&bars))
        .bar_width(7)
        .bar_gap(2);
    f.render_widget(chart, area);
}

fn draw_prompt(f: &mut Frame, body: Rect, prompt: Prompt, text: &str) {
    let area = Rect {
        x: body.x,
        y: body.y + body.height.saturating_sub(3),
        width: body.width,
        height: 3.min(body.height),
    };
    let title = match prompt {
        Prompt::AddUrl => " Add a job · paste the URL, Enter to fetch, Esc to cancel ",
        Prompt::Attach => " Attach a file · cv|motivation|other, then the path (e.g. cv ~/cv.pdf) ",
        Prompt::Search => {
            " Search title, company, location and description · Enter keeps, Esc clears "
        }
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BORDER_TYPE)
        .border_style(theme::border(true))
        .title(Line::from(Span::styled(
            title,
            theme::accent(theme::ORANGE),
        )));
    let line = Line::from(vec![
        Span::styled(" › ", theme::key()),
        Span::styled(text.to_string(), theme::text()),
        Span::styled("▏", theme::accent(theme::TEAL)),
    ]);
    f.render_widget(Clear, area);
    f.render_widget(Paragraph::new(line).block(block), area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::SaveOutcome;
    use crate::posting::{CompanyInfo, Posting};
    use ratatui::backend::TestBackend;

    fn posting(n: u32, company: &str, description: &str) -> Posting {
        Posting {
            url: format!("https://{company}.example/o/{n}"),
            title: format!("Role {n}"),
            company: Some(CompanyInfo {
                name: company.to_string(),
                website: Some(format!("https://{company}.example")),
                logo_url: None,
                about: Some("Weather stations for farmers.".to_string()),
            }),
            location: Some("Delft".to_string()),
            contract_type: None,
            salary: None,
            experience: None,
            description: Some(description.to_string()),
            requirements: None,
            nice_to_have: None,
            offer: None,
            contact: None,
            date_posted: None,
            valid_through: None,
            apply_url: None,
            raw_json: None,
        }
    }

    fn screen(app: &mut App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| draw(f, app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn press(app: &mut App, db: &mut Db, code: KeyCode) {
        handle_key(app, KeyEvent::from(code), db).unwrap();
    }

    fn type_text(app: &mut App, db: &mut Db, text: &str) {
        for c in text.chars() {
            press(app, db, KeyCode::Char(c));
        }
    }

    #[test]
    fn reader_shows_every_section_and_jumps_between_them() {
        let mut db = Db::open_in_memory().unwrap();
        let SaveOutcome::Created(id) = db
            .save_posting(&posting(
                1,
                "Acme",
                &"Build the data pipelines for the station network. ".repeat(6),
            ))
            .unwrap()
        else {
            panic!()
        };
        db.set_status(id, Status::Applied, Utc::now()).unwrap();
        db.add_note(id, "Recruiter Sam replied on Monday").unwrap();
        let mut app = App::new(&db).unwrap();

        // Open the reader and jump to the Notes section.
        press(&mut app, &mut db, KeyCode::Enter);
        assert!(app.maximized);
        assert_eq!(app.focus, Focus::Detail);
        let text = screen(&mut app, 100, 30);
        assert!(text.contains("Overview"));
        assert!(text.contains("History"));
        // Overview, Requirements, Nice to have, Offer, Contact, Description, Company, Notes.
        for _ in 0..7 {
            press(&mut app, &mut db, KeyCode::Char(']'));
            screen(&mut app, 100, 30);
        }
        assert_eq!(app.section, 7);
        press(&mut app, &mut db, KeyCode::Char('['));
        assert_eq!(app.section, 6);
        let text = screen(&mut app, 100, 30);
        assert!(text.contains("▍ Company"), "{text}");
    }

    #[test]
    fn scrolling_stops_at_the_ends_of_the_text() {
        let mut db = Db::open_in_memory().unwrap();
        db.save_posting(&posting(1, "Acme", &"word ".repeat(400)))
            .unwrap();
        let mut app = App::new(&db).unwrap();
        press(&mut app, &mut db, KeyCode::Char('l'));
        screen(&mut app, 100, 24);
        press(&mut app, &mut db, KeyCode::Char('G'));
        screen(&mut app, 100, 24);
        assert_eq!(app.detail_scroll, app.max_scroll());
        assert!(app.max_scroll() > 0);
        press(&mut app, &mut db, KeyCode::Char('j'));
        screen(&mut app, 100, 24);
        assert_eq!(app.detail_scroll, app.max_scroll());
        press(&mut app, &mut db, KeyCode::Char('g'));
        screen(&mut app, 100, 24);
        assert_eq!(app.detail_scroll, 0);
        press(&mut app, &mut db, KeyCode::Esc);
        assert_eq!(app.focus, Focus::List);
    }

    #[test]
    fn search_filters_the_list_as_you_type() {
        let mut db = Db::open_in_memory().unwrap();
        db.save_posting(&posting(1, "Acme", "Pipelines for weather data."))
            .unwrap();
        db.save_posting(&posting(2, "Globex", "Machine learning for ships."))
            .unwrap();
        db.save_posting(&posting(3, "Initech", "Reports for accountants."))
            .unwrap();
        let mut app = App::new(&db).unwrap();
        assert_eq!(app.visible_indices().len(), 3);

        press(&mut app, &mut db, KeyCode::Char('/'));
        type_text(&mut app, &mut db, "ships");
        assert_eq!(app.visible_indices().len(), 1);
        press(&mut app, &mut db, KeyCode::Enter);
        assert_eq!(app.selected_job().map(|j| j.title.as_str()), Some("Role 2"));

        press(&mut app, &mut db, KeyCode::Esc);
        assert_eq!(app.visible_indices().len(), 3);
    }

    #[test]
    fn stats_tab_renders_summary_and_charts() {
        let mut db = Db::open_in_memory().unwrap();
        let SaveOutcome::Created(id) = db.save_posting(&posting(2, "Acme", "Pipelines.")).unwrap()
        else {
            panic!()
        };
        let now = Utc::now();
        db.set_status(id, Status::Applied, now - chrono::Duration::days(20))
            .unwrap();
        db.set_status(id, Status::Rejected, now - chrono::Duration::days(5))
            .unwrap();
        let mut app = App::new(&db).unwrap();
        press(&mut app, &mut db, KeyCode::Tab);
        press(&mut app, &mut db, KeyCode::Tab);
        let text = screen(&mut app, 110, 30);
        assert!(text.contains("Rejected in period"));
        assert!(text.contains("Rejections by month"));
    }

    #[test]
    fn number_keys_set_status_and_persist_history() {
        let mut db = Db::open_in_memory().unwrap();
        db.save_posting(&posting(3, "Acme", "Pipelines.")).unwrap();
        let mut app = App::new(&db).unwrap();
        press(&mut app, &mut db, KeyCode::Char('5'));
        let job = db.list_jobs().unwrap().remove(0);
        assert_eq!(job.status, Status::Rejected);
        assert_eq!(db.status_events().unwrap().len(), 2);
    }

    #[test]
    fn every_screen_fits_at_any_window_size() {
        let mut db = Db::open_in_memory().unwrap();
        let SaveOutcome::Created(id) = db
            .save_posting(&posting(
                21,
                "AVeryLongCompanyNameForAWrappingTest",
                "Description text.",
            ))
            .unwrap()
        else {
            panic!()
        };
        db.add_note(
            id,
            "# A heading that is quite long\n\n- a bullet with **bold** text that wraps",
        )
        .unwrap();
        let mut app = App::new(&db).unwrap();
        for (width, height) in [(30, 14), (50, 24), (80, 30), (120, 40)] {
            // Every screen draws at every size without panicking.
            let jobs = screen(&mut app, width, height);
            press(&mut app, &mut db, KeyCode::Enter);
            let reader = screen(&mut app, width, height);
            press(&mut app, &mut db, KeyCode::Esc);
            press(&mut app, &mut db, KeyCode::Tab);
            press(&mut app, &mut db, KeyCode::Tab);
            let stats = screen(&mut app, width, height);
            press(&mut app, &mut db, KeyCode::Tab);
            // From a usable size up, the titles of the screens and the help bar are visible.
            if width >= 50 {
                assert!(jobs.contains("Jobs"), "{width}x{height}");
                assert!(
                    reader.contains("Overview") && reader.contains("History"),
                    "{width}x{height}"
                );
                assert!(stats.contains("Summary"), "{width}x{height}");
                assert!(jobs.contains("quit"), "{width}x{height}");
            }
        }
    }

    #[test]
    fn help_bar_wraps_onto_as_many_rows_as_it_needs() {
        let pairs = [
            ("a", "add URL"),
            ("n", "new note"),
            ("x", "delete job"),
            ("q", "quit"),
        ];
        assert_eq!(help_lines(&pairs, 200).len(), 1);
        let narrow = help_lines(&pairs, 20);
        assert!(narrow.len() >= 3);
        // Every entry is still there once the rows are joined.
        let text: String = narrow
            .iter()
            .flat_map(|l| l.spans.iter().map(|s| s.content.to_string()))
            .collect();
        for (key, label) in pairs {
            assert!(text.contains(key) && text.contains(label));
        }
    }

    #[test]
    fn drawn_rows_counts_breaks_at_spaces() {
        assert_eq!(drawn_rows("Overview  Requirements", 80), 1);
        assert_eq!(drawn_rows("Overview  Requirements", 12), 2);
        assert_eq!(drawn_rows("aaaaaaaaaaaaaaaaaaaaaaaa", 10), 3);
        assert_eq!(drawn_rows("", 10), 1);
    }

    #[test]
    fn jobs_screen_shows_list_and_details() {
        let mut db = Db::open_in_memory().unwrap();
        db.save_posting(&posting(1, "Acme", "Pipelines for weather data."))
            .unwrap();
        let mut app = App::new(&db).unwrap();
        let text = screen(&mut app, 110, 30);
        assert!(text.contains("jtracker"));
        assert!(text.contains("Role 1"));
        assert!(text.contains("Description"));
    }

    #[test]
    fn the_companies_tab_lists_each_company_once_with_its_roles() {
        let mut db = Db::open_in_memory().unwrap();
        for n in [1, 2] {
            db.save_posting(&posting(n, "Acme", "Text.")).unwrap();
        }
        db.save_posting(&posting(3, "Other", "Text.")).unwrap();
        let mut app = App::new(&db).unwrap();
        press(&mut app, &mut db, KeyCode::Tab);
        assert_eq!(app.tab, Tab::Companies);
        assert_eq!(app.companies.len(), 2);
        let wide = screen(&mut app, 120, 30);
        assert!(wide.contains("Companies"));
        assert!(wide.contains("Acme"));
        assert!(wide.contains("Weather stations for farmers."));
        assert!(wide.contains("Role 1") && wide.contains("Role 2"));
        let narrow = screen(&mut app, 50, 40);
        assert!(narrow.contains("Acme") && narrow.contains("About"));
    }

    #[test]
    fn companies_keys_move_between_companies_and_show_their_roles() {
        let mut db = Db::open_in_memory().unwrap();
        db.save_posting(&posting(1, "Acme", "Text.")).unwrap();
        db.save_posting(&posting(2, "Zeta", "Text.")).unwrap();
        let mut app = App::new(&db).unwrap();
        press(&mut app, &mut db, KeyCode::Tab);
        assert_eq!(app.company_list.selected(), Some(0));
        press(&mut app, &mut db, KeyCode::Char('j'));
        assert_eq!(app.company_list.selected(), Some(1));
        press(&mut app, &mut db, KeyCode::Char('j'));
        assert_eq!(
            app.company_list.selected(),
            Some(1),
            "stops at the last company"
        );
        press(&mut app, &mut db, KeyCode::Char('g'));
        assert_eq!(app.company_list.selected(), Some(0));
        press(&mut app, &mut db, KeyCode::Char('G'));
        assert_eq!(app.company_list.selected(), Some(1));
        assert_eq!(app.company_roles.len(), 1);
        assert_eq!(app.company_roles[0].title, "Role 2");
    }

    fn type_keys(app: &mut App, db: &mut Db, keys: &str) {
        for c in keys.chars() {
            let code = match c {
                '\u{1b}' => KeyCode::Esc,
                '\n' => KeyCode::Enter,
                c => KeyCode::Char(c),
            };
            press(app, db, code);
        }
    }

    #[test]
    fn a_field_is_edited_with_vim_keys_and_stored() {
        let mut db = Db::open_in_memory().unwrap();
        let SaveOutcome::Created(id) = db
            .save_posting(&posting(1, "Acme", "Old text.\nSecond line."))
            .unwrap()
        else {
            panic!()
        };
        let mut app = App::new(&db).unwrap();
        press(&mut app, &mut db, KeyCode::Char('l'));
        screen(&mut app, 80, 30);
        for _ in 0..5 {
            press(&mut app, &mut db, KeyCode::Char(']'));
        }
        press(&mut app, &mut db, KeyCode::Char('E'));
        press(&mut app, &mut db, KeyCode::Enter);
        assert!(app.field_edit.is_some());
        let text = screen(&mut app, 80, 20);
        assert!(text.contains("Edit Description") && text.contains("Old text."));
        // Keys that mean something in the tracker are plain editor keys now.
        type_keys(&mut app, &mut db, "q");
        assert!(!app.quit && app.field_edit.is_some());
        // Cut the first line, then type a new one, then save and close.
        type_keys(&mut app, &mut db, "ddiNew start.\n\u{1b}:wq\n");
        assert!(app.field_edit.is_none());
        assert_eq!(
            db.job(id).unwrap().unwrap().description.as_deref(),
            Some("New start.\nSecond line.")
        );
        assert_eq!(app.selected_job().unwrap().id, id);
    }

    #[test]
    fn an_edit_that_cannot_be_saved_stays_open_and_can_be_discarded() {
        let mut db = Db::open_in_memory().unwrap();
        let SaveOutcome::Created(id) = db.save_posting(&posting(1, "Acme", "Text.")).unwrap()
        else {
            panic!()
        };
        let mut app = App::new(&db).unwrap();
        press(&mut app, &mut db, KeyCode::Char('E'));
        press(&mut app, &mut db, KeyCode::Enter);
        assert!(screen(&mut app, 80, 20).contains("Title: Role 1"));
        // Remove the title line: the title cannot be empty.
        type_keys(&mut app, &mut db, "dd:w\n");
        assert!(app.field_edit.is_some());
        assert!(screen(&mut app, 80, 20).contains("Not saved"));
        assert_eq!(db.job(id).unwrap().unwrap().title, "Role 1");
        type_keys(&mut app, &mut db, ":q!\n");
        assert!(app.field_edit.is_none());
    }

    #[test]
    fn the_editor_draws_at_any_window_size() {
        let mut db = Db::open_in_memory().unwrap();
        db.save_posting(&posting(1, &"Long".repeat(10), &"word ".repeat(200)))
            .unwrap();
        let mut app = App::new(&db).unwrap();
        press(&mut app, &mut db, KeyCode::Char('l'));
        screen(&mut app, 80, 30);
        for _ in 0..5 {
            press(&mut app, &mut db, KeyCode::Char(']'));
        }
        press(&mut app, &mut db, KeyCode::Char('E'));
        press(&mut app, &mut db, KeyCode::Enter);
        for (w, h) in [(30, 10), (50, 20), (120, 40)] {
            let text = screen(&mut app, w, h);
            if w >= 50 {
                assert!(
                    text.contains("Edit Description") && text.contains("save"),
                    "{w}x{h}"
                );
            }
        }
        type_keys(&mut app, &mut db, ":q!\n");
        // The picker draws too, at any size.
        press(&mut app, &mut db, KeyCode::Char('E'));
        for (w, h) in [(30, 10), (80, 30)] {
            let text = screen(&mut app, w, h);
            if w >= 50 {
                assert!(text.contains("Edit which field?") && text.contains("Requirements"));
            }
        }
    }

    #[test]
    fn the_picker_edits_any_field_whatever_section_is_on_screen() {
        let mut db = Db::open_in_memory().unwrap();
        let mut job = posting(1, "Acme", "Text.");
        job.requirements = Some("Python • SQL".to_string());
        let SaveOutcome::Created(id) = db.save_posting(&job).unwrap() else {
            panic!()
        };
        let mut app = App::new(&db).unwrap();
        // From the list, with no section chosen: pick Requirements by its number.
        press(&mut app, &mut db, KeyCode::Char('E'));
        assert!(screen(&mut app, 80, 30).contains("Edit which field?"));
        press(&mut app, &mut db, KeyCode::Char('2'));
        press(&mut app, &mut db, KeyCode::Enter);
        let text = screen(&mut app, 80, 20);
        assert!(
            text.contains("Edit Requirements") && text.contains("Python") && text.contains("SQL")
        );
        type_keys(&mut app, &mut db, "Go\u{1b}Orust\u{1b}:wq\n");
        assert_eq!(
            db.job(id).unwrap().unwrap().requirements.as_deref(),
            Some("Python • SQL • rust")
        );
        // Escape leaves the picker without editing.
        press(&mut app, &mut db, KeyCode::Char('E'));
        press(&mut app, &mut db, KeyCode::Esc);
        assert!(app.field_pick.is_none() && app.field_edit.is_none());
        // The reader shows the list as bullets.
        press(&mut app, &mut db, KeyCode::Char('l'));
        screen(&mut app, 80, 30);
        press(&mut app, &mut db, KeyCode::Char(']'));
        let shown = screen(&mut app, 80, 30);
        assert!(
            shown.contains("• rust") && shown.contains("• Python"),
            "{shown}"
        );
    }

    #[test]
    fn attachments_are_picked_with_brackets() {
        let dir = std::env::temp_dir().join(format!("jtracker-tui-att-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["cv.pdf", "letter.pdf"] {
            std::fs::write(dir.join(name), b"%PDF-1.4 test").unwrap();
        }
        let mut db = Db::open_in_memory().unwrap();
        let SaveOutcome::Created(id) = db.save_posting(&posting(1, "Acme", "Text.")).unwrap()
        else {
            panic!()
        };
        db.add_attachment(id, crate::db::AttachmentKind::Cv, &dir.join("cv.pdf"))
            .unwrap();
        db.add_attachment(
            id,
            crate::db::AttachmentKind::Motivation,
            &dir.join("letter.pdf"),
        )
        .unwrap();
        let mut app = App::new(&db).unwrap();
        // The newest is picked first; ( goes back, ) goes forward, both stop at the ends.
        assert_eq!(picked_attachment(&app).unwrap().file_name, "letter.pdf");
        press(&mut app, &mut db, KeyCode::Char('('));
        assert_eq!(picked_attachment(&app).unwrap().file_name, "cv.pdf");
        press(&mut app, &mut db, KeyCode::Char('('));
        assert_eq!(picked_attachment(&app).unwrap().file_name, "cv.pdf");
        press(&mut app, &mut db, KeyCode::Char(')'));
        press(&mut app, &mut db, KeyCode::Char(')'));
        assert_eq!(picked_attachment(&app).unwrap().file_name, "letter.pdf");
    }
}
