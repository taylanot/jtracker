// Copyright (C) 2026 taylanot
// SPDX-License-Identifier: AGPL-3.0-or-later

//! A small vim-style text editor for the fields of a job: moving, selecting, copying, deleting,
//! changing and pasting, with undo. Copies go to the system clipboard and pastes come from it, so
//! text moves between jtracker and other programs.
//!
//! Normal mode: `h j k l` (and arrows), `w b e`, `0 ^ $`, `gg G`, counts such as `3j` or `2dd`;
//! `i a I A o O` start inserting; `x X r D C J`; operators `d y c` with a motion or doubled
//! (`dd yy cc dw d$ yG …`); `p P`; `u` and Ctrl-r; `v` and `V` select. Visual mode: motions, `o`,
//! `d x y c p`. Command line: `:w` saves, `:wq` or `ZZ` saves and closes, `:q` closes when nothing
//! changed, `:q!` or `ZQ` discards. Ctrl-s saves.

use crate::clipboard::Clipboard;
use crate::theme;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Normal,
    Insert,
    Visual,
    VisualLine,
}

/// What the editor asks of its owner.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    /// Store the text. `close` says whether to leave the editor afterwards.
    Save { close: bool },
    /// Leave without storing.
    Discard,
}

type Pos = (usize, usize);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Exclusive,
    Inclusive,
    Linewise,
}

struct Snapshot {
    lines: Vec<Vec<char>>,
    pos: Pos,
}

pub struct VimEditor {
    lines: Vec<Vec<char>>,
    row: usize,
    col: usize,
    mode: Mode,
    anchor: Pos,
    op: Option<char>,
    prefix: Option<char>,
    count: Option<usize>,
    command: Option<String>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    saved: Vec<Vec<char>>,
    clip: Box<dyn Clipboard>,
    register: String,
    message: String,
    outcome: Option<Outcome>,
    scroll: usize,
}

fn to_lines(text: &str) -> Vec<Vec<char>> {
    let text = text.replace("\r\n", "\n");
    let mut lines: Vec<Vec<char>> = text.split('\n').map(|l| l.chars().collect()).collect();
    if lines.is_empty() {
        lines.push(Vec::new());
    }
    lines
}

impl VimEditor {
    pub fn new(text: &str, clip: Box<dyn Clipboard>) -> Self {
        let lines = to_lines(text);
        Self {
            saved: lines.clone(),
            lines,
            row: 0,
            col: 0,
            mode: Mode::Normal,
            anchor: (0, 0),
            op: None,
            prefix: None,
            count: None,
            command: None,
            undo: Vec::new(),
            redo: Vec::new(),
            clip,
            register: String::new(),
            message: String::new(),
            outcome: None,
            scroll: 0,
        }
    }

    pub fn text(&self) -> String {
        self.lines
            .iter()
            .map(|l| l.iter().collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn modified(&self) -> bool {
        self.lines != self.saved
    }

    /// Records that the current text was stored.
    pub fn mark_saved(&mut self) {
        self.saved = self.lines.clone();
        self.message = "Saved.".to_string();
    }

    pub fn set_message(&mut self, message: &str) {
        self.message = message.to_string();
    }

    pub fn take_outcome(&mut self) -> Option<Outcome> {
        self.outcome.take()
    }

    pub fn cursor(&self) -> Pos {
        (self.row, self.col)
    }

    // ----- keys -----

    pub fn handle_key(&mut self, key: KeyEvent) {
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('s') => {
                    self.outcome = Some(Outcome::Save { close: false });
                    return;
                }
                KeyCode::Char('c') => return self.escape(),
                _ => {}
            }
        }
        if self.command.is_some() {
            return self.command_key(key);
        }
        match self.mode {
            Mode::Insert => self.insert_key(key),
            Mode::Normal => self.normal_key(key),
            Mode::Visual | Mode::VisualLine => self.visual_key(key),
        }
    }

    fn escape(&mut self) {
        self.command = None;
        self.op = None;
        self.prefix = None;
        self.count = None;
        if self.mode == Mode::Insert {
            self.col = self.col.saturating_sub(1);
        }
        self.mode = Mode::Normal;
        self.clamp();
    }

    fn command_key(&mut self, key: KeyEvent) {
        let Some(text) = self.command.as_mut() else {
            return;
        };
        match key.code {
            KeyCode::Esc => self.command = None,
            KeyCode::Backspace => {
                if text.pop().is_none() {
                    self.command = None;
                }
            }
            KeyCode::Char(c) => text.push(c),
            KeyCode::Enter => {
                let line = self.command.take().unwrap_or_default();
                self.run_command(line.trim());
            }
            _ => {}
        }
    }

    fn run_command(&mut self, line: &str) {
        match line {
            "w" => self.outcome = Some(Outcome::Save { close: false }),
            "wq" | "x" => self.outcome = Some(Outcome::Save { close: true }),
            "q" if self.modified() => {
                self.message =
                    "No write since the last change (:q! discards it, :wq saves).".to_string()
            }
            "q" | "q!" => self.outcome = Some(Outcome::Discard),
            "" => {}
            other => self.message = format!("Not an editor command: {other}"),
        }
    }

    fn insert_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => self.escape(),
            KeyCode::Char('v') if ctrl => {
                if let Some(text) = self.clipboard_text() {
                    self.insert_text((self.row, self.col), &text);
                }
            }
            KeyCode::Char(c) if !ctrl => {
                self.lines[self.row].insert(self.col, c);
                self.col += 1;
            }
            KeyCode::Tab => {
                for _ in 0..2 {
                    self.lines[self.row].insert(self.col, ' ');
                    self.col += 1;
                }
            }
            KeyCode::Enter => {
                let tail = self.lines[self.row].split_off(self.col);
                self.lines.insert(self.row + 1, tail);
                self.row += 1;
                self.col = 0;
            }
            KeyCode::Backspace => {
                if self.col > 0 {
                    self.lines[self.row].remove(self.col - 1);
                    self.col -= 1;
                } else if self.row > 0 {
                    let line = self.lines.remove(self.row);
                    self.row -= 1;
                    self.col = self.lines[self.row].len();
                    self.lines[self.row].extend(line);
                }
            }
            KeyCode::Delete => {
                if self.col < self.lines[self.row].len() {
                    self.lines[self.row].remove(self.col);
                } else if self.row + 1 < self.lines.len() {
                    let next = self.lines.remove(self.row + 1);
                    self.lines[self.row].extend(next);
                }
            }
            KeyCode::Left => self.col = self.col.saturating_sub(1),
            KeyCode::Right => self.col = (self.col + 1).min(self.lines[self.row].len()),
            KeyCode::Up if self.row > 0 => {
                self.row -= 1;
                self.col = self.col.min(self.lines[self.row].len());
            }
            KeyCode::Down if self.row + 1 < self.lines.len() => {
                self.row += 1;
                self.col = self.col.min(self.lines[self.row].len());
            }
            KeyCode::Home => self.col = 0,
            KeyCode::End => self.col = self.lines[self.row].len(),
            _ => {}
        }
    }

    /// The motion a key stands for, if it is one.
    fn motion_char(code: KeyCode) -> Option<char> {
        match code {
            KeyCode::Char(
                c @ ('h' | 'j' | 'k' | 'l' | 'w' | 'b' | 'e' | '0' | '^' | '$' | 'G'),
            ) => Some(c),
            KeyCode::Left => Some('h'),
            KeyCode::Right => Some('l'),
            KeyCode::Up => Some('k'),
            KeyCode::Down => Some('j'),
            KeyCode::Home => Some('0'),
            KeyCode::End => Some('$'),
            _ => None,
        }
    }

    fn normal_key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if let Some(prefix) = self.prefix.take() {
            let n = self.count.take();
            match (prefix, key.code) {
                ('g', KeyCode::Char('g')) => self.motion_or_operate('g', n),
                ('Z', KeyCode::Char('Z')) => self.outcome = Some(Outcome::Save { close: true }),
                ('Z', KeyCode::Char('Q')) => self.outcome = Some(Outcome::Discard),
                ('r', KeyCode::Char(c)) => self.replace_char(c, n.unwrap_or(1)),
                _ => self.op = None,
            }
            return;
        }
        match key.code {
            KeyCode::Esc => return self.escape(),
            KeyCode::Char(d @ '1'..='9') => {
                self.count =
                    Some(self.count.unwrap_or(0) * 10 + d.to_digit(10).unwrap_or(0) as usize);
                return;
            }
            KeyCode::Char('0') if self.count.is_some() => {
                self.count = Some(self.count.unwrap_or(0) * 10);
                return;
            }
            KeyCode::Char('r') if ctrl => return self.redo(),
            _ => {}
        }
        if let Some(m) = Self::motion_char(key.code) {
            let n = self.count.take();
            return self.motion_or_operate(m, n);
        }
        let n = self.count.take();
        match key.code {
            KeyCode::Char('g') => {
                self.prefix = Some('g');
                self.count = n;
            }
            KeyCode::Char(c @ ('d' | 'y' | 'c')) => match self.op {
                Some(op) if op == c => {
                    self.op = None;
                    self.operate_lines(c, n.unwrap_or(1));
                }
                None => {
                    self.op = Some(c);
                    self.count = n;
                }
                Some(_) => self.op = None,
            },
            _ if self.op.is_some() => self.op = None,
            KeyCode::Char('i') => self.start_insert(self.col),
            KeyCode::Char('a') => self.start_insert((self.col + 1).min(self.lines[self.row].len())),
            KeyCode::Char('I') => self.start_insert(self.first_non_blank(self.row)),
            KeyCode::Char('A') => self.start_insert(self.lines[self.row].len()),
            KeyCode::Char('o') => {
                self.checkpoint();
                self.lines.insert(self.row + 1, Vec::new());
                self.row += 1;
                self.mode = Mode::Insert;
                self.col = 0;
            }
            KeyCode::Char('O') => {
                self.checkpoint();
                self.lines.insert(self.row, Vec::new());
                self.mode = Mode::Insert;
                self.col = 0;
            }
            KeyCode::Char('x') => {
                let end = (self.col + n.unwrap_or(1)).min(self.lines[self.row].len());
                if end > self.col {
                    self.apply_range('d', (self.row, self.col), (self.row, end));
                }
            }
            KeyCode::Char('X') => {
                let start = self.col.saturating_sub(n.unwrap_or(1));
                if start < self.col {
                    self.apply_range('d', (self.row, start), (self.row, self.col));
                }
            }
            KeyCode::Char('D') => self.apply_range(
                'd',
                (self.row, self.col),
                (self.row, self.lines[self.row].len()),
            ),
            KeyCode::Char('C') => self.apply_range(
                'c',
                (self.row, self.col),
                (self.row, self.lines[self.row].len()),
            ),
            KeyCode::Char('Y') => self.operate_lines('y', n.unwrap_or(1)),
            KeyCode::Char('J') => self.join_lines(),
            KeyCode::Char('r') => {
                self.prefix = Some('r');
                self.count = n;
            }
            KeyCode::Char('Z') => self.prefix = Some('Z'),
            KeyCode::Char('p') => self.paste(true, n.unwrap_or(1)),
            KeyCode::Char('P') => self.paste(false, n.unwrap_or(1)),
            KeyCode::Char('u') => self.undo(),
            KeyCode::Char('v') => self.start_visual(Mode::Visual),
            KeyCode::Char('V') => self.start_visual(Mode::VisualLine),
            KeyCode::Char(':') => self.command = Some(String::new()),
            _ => {}
        }
    }

    fn visual_key(&mut self, key: KeyEvent) {
        let linewise = self.mode == Mode::VisualLine;
        if let Some(prefix) = self.prefix.take() {
            let n = self.count.take();
            if let ('g', KeyCode::Char('g')) = (prefix, key.code) {
                self.move_cursor('g', n);
            }
            return;
        }
        match key.code {
            KeyCode::Esc => return self.escape(),
            KeyCode::Char(d @ '1'..='9') => {
                self.count =
                    Some(self.count.unwrap_or(0) * 10 + d.to_digit(10).unwrap_or(0) as usize);
                return;
            }
            KeyCode::Char('0') if self.count.is_some() => {
                self.count = Some(self.count.unwrap_or(0) * 10);
                return;
            }
            _ => {}
        }
        if let Some(m) = Self::motion_char(key.code) {
            let n = self.count.take();
            return self.move_cursor(m, n);
        }
        self.count = None;
        let (from, to) = self.selection();
        let (a, b) = (from.0, to.0);
        match key.code {
            KeyCode::Char('g') => self.prefix = Some('g'),
            KeyCode::Char('v') => {
                if linewise {
                    self.mode = Mode::Visual
                } else {
                    self.escape()
                }
            }
            KeyCode::Char('V') => {
                if linewise {
                    self.escape()
                } else {
                    self.mode = Mode::VisualLine
                }
            }
            KeyCode::Char('o') => {
                let cursor = (self.row, self.col);
                (self.row, self.col) = self.anchor;
                self.anchor = cursor;
            }
            KeyCode::Char(op @ ('d' | 'x' | 'y' | 'c')) => {
                let op = if op == 'x' { 'd' } else { op };
                self.mode = Mode::Normal;
                if linewise {
                    self.row = a;
                    self.col = 0;
                    self.apply_lines(op, a, b);
                } else {
                    let end = (to.0, (to.1 + 1).min(self.lines[to.0].len()));
                    self.apply_range(op, from, end);
                }
            }
            KeyCode::Char('p' | 'P') => {
                let text = self.clipboard_text().unwrap_or_default();
                self.mode = Mode::Normal;
                self.checkpoint();
                if linewise {
                    self.lines.drain(a..=b);
                    let emptied = self.lines.is_empty();
                    if emptied {
                        self.lines.push(Vec::new());
                    }
                    if !text.is_empty() {
                        let text = if text.ends_with('\n') {
                            text
                        } else {
                            format!("{text}\n")
                        };
                        let before = a < self.lines.len() && !emptied;
                        self.row = if before { a } else { self.lines.len() - 1 };
                        self.col = 0;
                        self.put(&text, !before, 1);
                        if emptied {
                            // The one empty line left by the deletion is not wanted.
                            self.lines.remove(0);
                            self.row = 0;
                        }
                    }
                } else {
                    let end = (to.0, (to.1 + 1).min(self.lines[to.0].len()));
                    self.delete_range(from, end);
                    self.row = from.0;
                    self.col = from.1;
                    if !text.is_empty() {
                        self.insert_text(from, &text);
                        self.col = self.col.saturating_sub(1);
                    }
                }
                self.clamp();
            }
            _ => {}
        }
    }

    // ----- motions -----

    fn move_cursor(&mut self, m: char, n: Option<usize>) {
        if let Some(((r, c), _)) = self.target(m, n) {
            self.row = r;
            self.col = c;
            self.clamp();
        }
    }

    /// A motion on its own moves the cursor; after an operator it sets the range to act on.
    fn motion_or_operate(&mut self, m: char, n: Option<usize>) {
        let Some(op) = self.op.take() else {
            return self.move_cursor(m, n);
        };
        let from = (self.row, self.col);
        // `cw` changes to the end of the word, like `ce`.
        let m = if op == 'c' && m == 'w' && self.class(from.0, from.1) != 0 {
            'e'
        } else {
            m
        };
        let Some((mut to, kind)) = self.target(m, n) else {
            return;
        };
        // `dw` and `yw` stop at the end of the line.
        if m == 'w' && to.0 > from.0 {
            to = (from.0, self.lines[from.0].len());
        }
        match kind {
            Kind::Linewise => {
                let (a, b) = (from.0.min(to.0), from.0.max(to.0));
                self.apply_lines(op, a, b);
            }
            Kind::Exclusive | Kind::Inclusive => {
                let (lo, mut hi) = if from <= to { (from, to) } else { (to, from) };
                if kind == Kind::Inclusive {
                    hi = (hi.0, (hi.1 + 1).min(self.lines[hi.0].len()));
                }
                if lo != hi {
                    self.apply_range(op, lo, hi);
                }
            }
        }
    }

    /// Where motion `m` goes from the cursor, and what kind of motion it is.
    fn target(&self, m: char, n: Option<usize>) -> Option<(Pos, Kind)> {
        let count = n.unwrap_or(1).max(1);
        let (r, c) = (self.row, self.col);
        let last = self.lines.len() - 1;
        let len = self.lines[r].len();
        Some(match m {
            'h' => ((r, c.saturating_sub(count)), Kind::Exclusive),
            'l' => ((r, (c + count).min(len)), Kind::Exclusive),
            'j' => (self.vertical((r + count).min(last)), Kind::Linewise),
            'k' => (self.vertical(r.saturating_sub(count)), Kind::Linewise),
            '0' => ((r, 0), Kind::Exclusive),
            '^' => ((r, self.first_non_blank(r)), Kind::Exclusive),
            '$' => ((r, len.saturating_sub(1)), Kind::Inclusive),
            'G' => {
                let row = n.map_or(last, |n| (n - 1).min(last));
                ((row, self.first_non_blank(row)), Kind::Linewise)
            }
            'g' => {
                let row = n.map_or(0, |n| (n - 1).min(last));
                ((row, self.first_non_blank(row)), Kind::Linewise)
            }
            'w' => (self.word_forward((r, c), count), Kind::Exclusive),
            'b' => (self.word_back((r, c), count), Kind::Exclusive),
            'e' => (self.word_end((r, c), count), Kind::Inclusive),
            _ => return None,
        })
    }

    /// The position on `row` in the cursor's column, or its last character if the row is shorter.
    fn vertical(&self, row: usize) -> Pos {
        (row, self.col.min(self.lines[row].len().saturating_sub(1)))
    }

    fn class(&self, r: usize, c: usize) -> u8 {
        match self.lines[r].get(c) {
            None => 0,
            Some(ch) if ch.is_whitespace() => 0,
            Some(ch) if ch.is_alphanumeric() || *ch == '_' => 1,
            Some(_) => 2,
        }
    }

    fn next_pos(&self, (r, c): Pos) -> Option<Pos> {
        if c < self.lines[r].len() {
            Some((r, c + 1))
        } else if r + 1 < self.lines.len() {
            Some((r + 1, 0))
        } else {
            None
        }
    }

    fn prev_pos(&self, (r, c): Pos) -> Option<Pos> {
        if c > 0 {
            Some((r, c - 1))
        } else if r > 0 {
            Some((r - 1, self.lines[r - 1].len()))
        } else {
            None
        }
    }

    fn word_forward(&self, mut p: Pos, count: usize) -> Pos {
        for _ in 0..count {
            let k = self.class(p.0, p.1);
            if k != 0 {
                while self.class(p.0, p.1) == k {
                    match self.next_pos(p) {
                        Some(q) => p = q,
                        None => return p,
                    }
                }
            }
            while self.class(p.0, p.1) == 0 {
                match self.next_pos(p) {
                    Some(q) => p = q,
                    None => break,
                }
            }
        }
        p
    }

    fn word_back(&self, mut p: Pos, count: usize) -> Pos {
        for _ in 0..count {
            match self.prev_pos(p) {
                Some(q) => p = q,
                None => break,
            }
            while self.class(p.0, p.1) == 0 {
                match self.prev_pos(p) {
                    Some(q) => p = q,
                    None => break,
                }
            }
            let k = self.class(p.0, p.1);
            if k != 0 {
                while let Some(q) = self.prev_pos(p) {
                    if self.class(q.0, q.1) == k {
                        p = q;
                    } else {
                        break;
                    }
                }
            }
        }
        p
    }

    fn word_end(&self, mut p: Pos, count: usize) -> Pos {
        for _ in 0..count {
            match self.next_pos(p) {
                Some(q) => p = q,
                None => break,
            }
            while self.class(p.0, p.1) == 0 {
                match self.next_pos(p) {
                    Some(q) => p = q,
                    None => break,
                }
            }
            let k = self.class(p.0, p.1);
            if k != 0 {
                while let Some(q) = self.next_pos(p) {
                    if self.class(q.0, q.1) == k {
                        p = q;
                    } else {
                        break;
                    }
                }
            }
        }
        p
    }

    fn first_non_blank(&self, row: usize) -> usize {
        let line = &self.lines[row];
        line.iter().position(|c| !c.is_whitespace()).unwrap_or(0)
    }

    fn clamp(&mut self) {
        self.row = self.row.min(self.lines.len() - 1);
        let len = self.lines[self.row].len();
        self.col = if self.mode == Mode::Insert {
            self.col.min(len)
        } else {
            self.col.min(len.saturating_sub(1))
        };
    }

    // ----- editing -----

    fn checkpoint(&mut self) {
        self.undo.push(Snapshot {
            lines: self.lines.clone(),
            pos: (self.row, self.col),
        });
        self.redo.clear();
    }

    fn undo(&mut self) {
        match self.undo.pop() {
            Some(snap) => {
                self.redo.push(Snapshot {
                    lines: std::mem::replace(&mut self.lines, snap.lines),
                    pos: (self.row, self.col),
                });
                (self.row, self.col) = snap.pos;
                self.message = "Undone.".to_string();
                self.clamp();
            }
            None => self.message = "Already at the oldest change.".to_string(),
        }
    }

    fn redo(&mut self) {
        match self.redo.pop() {
            Some(snap) => {
                self.undo.push(Snapshot {
                    lines: std::mem::replace(&mut self.lines, snap.lines),
                    pos: (self.row, self.col),
                });
                (self.row, self.col) = snap.pos;
                self.message = "Redone.".to_string();
                self.clamp();
            }
            None => self.message = "Already at the newest change.".to_string(),
        }
    }

    fn start_insert(&mut self, col: usize) {
        self.checkpoint();
        self.mode = Mode::Insert;
        self.col = col;
    }

    fn start_visual(&mut self, mode: Mode) {
        self.mode = mode;
        self.anchor = (self.row, self.col);
    }

    /// The selected range, ordered, as inclusive start and end positions.
    fn selection(&self) -> (Pos, Pos) {
        let a = self.anchor;
        let b = (self.row, self.col);
        if a <= b {
            (a, b)
        } else {
            (b, a)
        }
    }

    fn replace_char(&mut self, c: char, count: usize) {
        let len = self.lines[self.row].len();
        if self.col + count > len || count == 0 {
            return;
        }
        self.checkpoint();
        for i in 0..count {
            self.lines[self.row][self.col + i] = c;
        }
        self.col += count - 1;
    }

    fn join_lines(&mut self) {
        if self.row + 1 >= self.lines.len() {
            return;
        }
        self.checkpoint();
        let next = self.lines.remove(self.row + 1);
        let line = &mut self.lines[self.row];
        let at = line.len();
        let trimmed: Vec<char> = next.into_iter().skip_while(|c| c.is_whitespace()).collect();
        if !line.is_empty() && !trimmed.is_empty() {
            line.push(' ');
        }
        line.extend(trimmed);
        self.col = at.min(self.lines[self.row].len().saturating_sub(1));
    }

    fn range_text(&self, from: Pos, to: Pos) -> String {
        if from.0 == to.0 {
            return self.lines[from.0][from.1..to.1].iter().collect();
        }
        let mut parts: Vec<String> = vec![self.lines[from.0][from.1..].iter().collect()];
        for line in &self.lines[from.0 + 1..to.0] {
            parts.push(line.iter().collect());
        }
        parts.push(self.lines[to.0][..to.1].iter().collect());
        parts.join("\n")
    }

    fn delete_range(&mut self, from: Pos, to: Pos) {
        if from.0 == to.0 {
            self.lines[from.0].drain(from.1..to.1);
        } else {
            let tail = self.lines[to.0][to.1..].to_vec();
            self.lines[from.0].truncate(from.1);
            self.lines[from.0].extend(tail);
            self.lines.drain(from.0 + 1..=to.0);
        }
    }

    /// Inserts `text` at `at` and leaves the cursor just after it.
    fn insert_text(&mut self, at: Pos, text: &str) {
        let text = text.replace("\r\n", "\n");
        let mut parts = text.split('\n');
        let first: Vec<char> = parts.next().unwrap_or("").chars().collect();
        let rest: Vec<Vec<char>> = parts.map(|p| p.chars().collect()).collect();
        let tail = self.lines[at.0].split_off(at.1);
        if rest.is_empty() {
            self.col = at.1 + first.len();
            self.row = at.0;
            self.lines[at.0].extend(first);
            self.lines[at.0].extend(tail);
        } else {
            self.lines[at.0].extend(first);
            let count = rest.len();
            for (i, line) in rest.into_iter().enumerate() {
                self.lines.insert(at.0 + 1 + i, line);
            }
            self.row = at.0 + count;
            self.col = self.lines[self.row].len();
            self.lines[self.row].extend(tail);
        }
    }

    fn yank(&mut self, text: String) {
        self.clip.copy(&text);
        self.register = text;
    }

    fn clipboard_text(&mut self) -> Option<String> {
        let text = self
            .clip
            .paste()
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| self.register.clone());
        (!text.is_empty()).then(|| text.replace("\r\n", "\n"))
    }

    /// Does `op` on the characters from `from` up to, not including, `to`.
    fn apply_range(&mut self, op: char, from: Pos, to: Pos) {
        let text = self.range_text(from, to);
        match op {
            'y' => {
                let n = text.chars().count();
                self.yank(text);
                self.row = from.0;
                self.col = from.1;
                self.message = format!("{n} characters copied.");
            }
            _ => {
                self.checkpoint();
                self.yank(text);
                self.delete_range(from, to);
                self.row = from.0;
                self.col = from.1;
                if op == 'c' {
                    self.mode = Mode::Insert;
                }
            }
        }
        self.clamp();
    }

    fn operate_lines(&mut self, op: char, count: usize) {
        let b = (self.row + count.max(1) - 1).min(self.lines.len() - 1);
        self.apply_lines(op, self.row, b);
    }

    /// Does `op` on whole lines `a` to `b`.
    fn apply_lines(&mut self, op: char, a: usize, b: usize) {
        let mut text: String = self.lines[a..=b]
            .iter()
            .map(|l| l.iter().collect::<String>())
            .collect::<Vec<_>>()
            .join("\n");
        text.push('\n');
        match op {
            'y' => {
                self.yank(text);
                self.row = a;
                self.message = format!("{} line(s) copied.", b - a + 1);
            }
            _ => {
                self.checkpoint();
                self.yank(text);
                self.lines.drain(a..=b);
                if op == 'c' {
                    self.lines.insert(a, Vec::new());
                    self.mode = Mode::Insert;
                } else if self.lines.is_empty() {
                    self.lines.push(Vec::new());
                }
                self.row = a.min(self.lines.len() - 1);
                self.col = 0;
            }
        }
        self.clamp();
    }

    fn paste(&mut self, after: bool, count: usize) {
        let Some(text) = self.clipboard_text() else {
            self.message = "The clipboard is empty.".to_string();
            return;
        };
        self.checkpoint();
        self.put(&text, after, count);
    }

    /// Puts `text` after or before the cursor. Text that ends with a newline is put as whole lines.
    fn put(&mut self, text: &str, after: bool, count: usize) {
        let count = count.max(1);
        if let Some(body) = text.strip_suffix('\n') {
            let at = if after { self.row + 1 } else { self.row };
            for i in 0..count {
                for (j, line) in body.split('\n').enumerate() {
                    self.lines.insert(
                        at + i * (body.split('\n').count()) + j,
                        line.chars().collect(),
                    );
                }
            }
            self.row = at;
            self.col = 0;
        } else {
            let at = if after && !self.lines[self.row].is_empty() {
                self.col + 1
            } else {
                self.col
            };
            let text = text.repeat(count);
            self.insert_text((self.row, at), &text);
            self.col = self.col.saturating_sub(1);
        }
        self.clamp();
    }

    // ----- drawing -----

    /// The text to show in the status row: the mode, the command being typed, or a message.
    pub fn status_line(&self) -> String {
        if let Some(cmd) = &self.command {
            return format!(":{cmd}");
        }
        let mode = match self.mode {
            Mode::Normal => "",
            Mode::Insert => "-- INSERT -- ",
            Mode::Visual => "-- VISUAL -- ",
            Mode::VisualLine => "-- VISUAL LINE -- ",
        };
        let modified = if self.modified() { "[+] " } else { "" };
        format!(
            "{mode}{modified}{}  {}:{}",
            self.message,
            self.row + 1,
            self.col + 1
        )
    }

    /// The rows to draw in a box `width` by `height`. Long lines wrap by characters. The view
    /// scrolls to keep the cursor visible.
    pub fn view(&mut self, width: usize, height: usize) -> Vec<Line<'static>> {
        let width = width.max(1);
        let height = height.max(1);
        let selection = match self.mode {
            Mode::Visual | Mode::VisualLine => Some(self.selection()),
            _ => None,
        };
        let linewise = self.mode == Mode::VisualLine;
        let selected = |r: usize, c: usize| -> bool {
            let Some((from, to)) = selection else {
                return false;
            };
            if linewise {
                r >= from.0 && r <= to.0
            } else {
                (r, c) >= from && (r, c) <= to
            }
        };
        let select_style = Style::default().bg(theme::PURPLE).fg(Color::Black);
        let cursor_style = Style::default().add_modifier(Modifier::REVERSED);

        let mut rows: Vec<Line<'static>> = Vec::new();
        let mut cursor_row = 0;
        for (r, line) in self.lines.iter().enumerate() {
            let count = line.len() / width + 1;
            for part in 0..count {
                if r == self.row && self.col / width == part {
                    cursor_row = rows.len();
                }
                let mut spans: Vec<Span<'static>> = Vec::new();
                let mut run = String::new();
                let mut run_style = theme::text();
                let from = part * width;
                for (c, &ch) in line
                    .iter()
                    .enumerate()
                    .take((from + width).min(line.len()))
                    .skip(from)
                {
                    let style = if r == self.row && c == self.col {
                        cursor_style
                    } else if selected(r, c) {
                        select_style
                    } else {
                        theme::text()
                    };
                    if style != run_style && !run.is_empty() {
                        spans.push(Span::styled(std::mem::take(&mut run), run_style));
                    }
                    run_style = style;
                    run.push(ch);
                }
                if !run.is_empty() {
                    spans.push(Span::styled(run, run_style));
                }
                // The cursor can sit just past the end of a line (when inserting) or on an empty line.
                if r == self.row && self.col >= line.len() && self.col / width == part {
                    spans.push(Span::styled(" ", cursor_style));
                }
                rows.push(Line::from(spans));
            }
        }
        if cursor_row < self.scroll {
            self.scroll = cursor_row;
        } else if cursor_row >= self.scroll + height {
            self.scroll = cursor_row + 1 - height;
        }
        rows.into_iter().skip(self.scroll).take(height).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard::MemoryClipboard;

    fn editor(text: &str) -> VimEditor {
        VimEditor::new(text, Box::new(MemoryClipboard::default()))
    }

    /// Types `keys`: `\u{1b}` is Escape and `\n` is Enter.
    fn type_keys(ed: &mut VimEditor, keys: &str) {
        for c in keys.chars() {
            let code = match c {
                '\u{1b}' => KeyCode::Esc,
                '\n' => KeyCode::Enter,
                c => KeyCode::Char(c),
            };
            ed.handle_key(KeyEvent::from(code));
        }
    }

    fn run(text: &str, keys: &str) -> String {
        let mut ed = editor(text);
        type_keys(&mut ed, keys);
        ed.text()
    }

    #[test]
    fn words_lines_and_counts_move_the_cursor() {
        let mut ed = editor("one two  three\nfour five");
        type_keys(&mut ed, "w");
        assert_eq!(ed.cursor(), (0, 4));
        type_keys(&mut ed, "2w");
        assert_eq!(ed.cursor(), (1, 0));
        type_keys(&mut ed, "e");
        assert_eq!(ed.cursor(), (1, 3));
        type_keys(&mut ed, "b");
        assert_eq!(ed.cursor(), (1, 0));
        type_keys(&mut ed, "$");
        assert_eq!(ed.cursor(), (1, 8));
        type_keys(&mut ed, "gg");
        assert_eq!(ed.cursor(), (0, 0));
        type_keys(&mut ed, "G0");
        assert_eq!(ed.cursor(), (1, 0));
        type_keys(&mut ed, "3k");
        assert_eq!(ed.cursor().0, 0);
    }

    #[test]
    fn delete_copy_and_paste_by_motion_and_by_line() {
        assert_eq!(run("one two three", "dw"), "two three");
        assert_eq!(run("one two three", "wd$"), "one ");
        assert_eq!(run("one two three", "wD"), "one ");
        assert_eq!(run("one two three", "2dw"), "three");
        assert_eq!(run("a\nb\nc", "dd"), "b\nc");
        assert_eq!(run("a\nb\nc", "2dd"), "c");
        assert_eq!(run("a\nb\nc", "ddp"), "b\na\nc");
        assert_eq!(run("a\nb\nc", "yyjp"), "a\nb\na\nc");
        assert_eq!(run("a\nb\nc", "yyP"), "a\na\nb\nc");
        assert_eq!(run("one two", "yw$p"), "one twoone ");
        assert_eq!(run("abc", "xp"), "bac");
        assert_eq!(run("a\nb\nc", "dG"), "");
        assert_eq!(run("a\nb\nc", "jdgg"), "c");
        assert_eq!(run("a", "dd"), "");
    }

    #[test]
    fn change_and_insert() {
        assert_eq!(run("one two three", "cwuno\u{1b}"), "uno two three");
        assert_eq!(run("one two three", "wcwTWO\u{1b}"), "one TWO three");
        assert_eq!(run("one two", "ccnew\u{1b}"), "new");
        assert_eq!(run("one", "Aabc\u{1b}Idef\u{1b}"), "defoneabc");
        assert_eq!(run("a\nb", "ox\u{1b}"), "a\nx\nb");
        assert_eq!(run("a\nb", "Ox\u{1b}"), "x\na\nb");
        assert_eq!(run("ab", "a\n\u{1b}"), "a\nb");
        assert_eq!(run("abc", "rx"), "xbc");
        assert_eq!(run("a\nb", "J"), "a b");
        // Backspace joins lines in insert mode.
        let mut ed = editor("a\nb");
        type_keys(&mut ed, "ji");
        ed.handle_key(KeyEvent::from(KeyCode::Backspace));
        assert_eq!(ed.text(), "ab");
    }

    #[test]
    fn visual_mode_selects_copies_and_deletes() {
        assert_eq!(run("hello world", "vllld"), "o world");
        assert_eq!(run("hello world", "vey$p"), "hello worldhello");
        assert_eq!(run("hello world", "wvey0P"), "worldhello world");
        assert_eq!(run("a\nb\nc", "Vjd"), "c");
        assert_eq!(run("a\nb\nc", "Vjyjjp"), "a\nb\nc\na\nb");
        assert_eq!(run("hello world", "vecHi\u{1b}"), "Hi world");
        assert_eq!(run("hello world", "veyw"), "hello world");
        // Replacing a selection with what was copied.
        assert_eq!(run("one two", "veywvep"), "one one");
    }

    #[test]
    fn undo_and_redo_restore_the_text() {
        let mut ed = editor("one two");
        type_keys(&mut ed, "dwdw");
        assert_eq!(ed.text(), "");
        type_keys(&mut ed, "u");
        assert_eq!(ed.text(), "two");
        type_keys(&mut ed, "u");
        assert_eq!(ed.text(), "one two");
        ed.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
        assert_eq!(ed.text(), "two");
    }

    #[test]
    fn what_is_copied_goes_to_the_clipboard_and_pastes_come_from_it() {
        let mut ed = editor("one two");
        type_keys(&mut ed, "yw");
        assert_eq!(ed.clip.paste().as_deref(), Some("one "));
        // Something copied elsewhere is what gets pasted.
        ed.clip.copy("EXTERNAL");
        type_keys(&mut ed, "$p");
        assert_eq!(ed.text(), "one twoEXTERNAL");
        // Whole lines are recognised by their trailing newline.
        ed.clip.copy("line\n");
        type_keys(&mut ed, "p");
        assert_eq!(ed.text(), "one twoEXTERNAL\nline");
    }

    #[test]
    fn commands_save_and_close() {
        let mut ed = editor("a");
        type_keys(&mut ed, ":w\n");
        assert_eq!(ed.take_outcome(), Some(Outcome::Save { close: false }));
        type_keys(&mut ed, "x:q\n");
        assert_eq!(
            ed.take_outcome(),
            None,
            "a changed text is not closed by :q"
        );
        assert!(ed.status_line().contains("No write"));
        type_keys(&mut ed, ":wq\n");
        assert_eq!(ed.take_outcome(), Some(Outcome::Save { close: true }));
        type_keys(&mut ed, ":q!\n");
        assert_eq!(ed.take_outcome(), Some(Outcome::Discard));
        type_keys(&mut ed, "ZZ");
        assert_eq!(ed.take_outcome(), Some(Outcome::Save { close: true }));
        type_keys(&mut ed, "ZQ");
        assert_eq!(ed.take_outcome(), Some(Outcome::Discard));
        ed.mark_saved();
        assert!(!ed.modified());
        type_keys(&mut ed, ":q\n");
        assert_eq!(ed.take_outcome(), Some(Outcome::Discard));
    }

    #[test]
    fn long_lines_wrap_and_the_view_follows_the_cursor() {
        let mut ed = editor(&format!("{}\nsecond", "x".repeat(25)));
        let rows = ed.view(10, 10);
        assert_eq!(
            rows.len(),
            4,
            "25 characters take 3 rows, then the second line"
        );
        type_keys(&mut ed, "G");
        let small = ed.view(10, 2);
        assert_eq!(small.len(), 2);
        let last: String = small[1]
            .spans
            .iter()
            .map(|s| s.content.to_string())
            .collect();
        assert!(last.starts_with("second"));
    }
}
