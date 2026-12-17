// Copyright (C) 2026 taylanot
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Edits text in the user's own editor: `$VISUAL`, then `$EDITOR`, then `vi`. The text is written
//! to a temporary Markdown file, the editor runs on it in the terminal, and the saved result is
//! read back. The file is removed afterwards.

use anyhow::{bail, Context, Result};
use std::fs;
use std::path::PathBuf;
use std::process::Command;

/// The editor program and its arguments, from the environment. A value such as `code --wait`
/// keeps its arguments.
pub fn editor_command() -> Vec<String> {
    let raw = ["VISUAL", "EDITOR"]
        .iter()
        .filter_map(|key| std::env::var(key).ok())
        .find(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "vi".to_string());
    split_command(&raw)
}

fn split_command(raw: &str) -> Vec<String> {
    raw.split_whitespace().map(str::to_string).collect()
}

/// A temporary file that is removed when it goes out of scope.
struct TempNote(PathBuf);

impl Drop for TempNote {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Opens `initial` in the editor and returns the saved text. Returns `None` when the text is
/// empty or was not changed. The caller must have left the TUI's terminal mode first.
pub fn edit_text(initial: &str) -> Result<Option<String>> {
    let command = editor_command();
    let (program, args) = command.split_first().context("no editor is set")?;

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let path =
        std::env::temp_dir().join(format!("jtracker-note-{}-{nanos}.md", std::process::id()));
    fs::write(&path, initial).context("could not write the note to a temporary file")?;
    let file = TempNote(path);

    let status = Command::new(program)
        .args(args)
        .arg(&file.0)
        .status()
        .with_context(|| format!("could not start the editor '{program}'"))?;
    if !status.success() {
        bail!("the editor '{program}' did not finish cleanly");
    }

    let saved = fs::read_to_string(&file.0).context("could not read the note back")?;
    let text = saved.trim();
    if text.is_empty() || text == initial.trim() {
        return Ok(None);
    }
    Ok(Some(text.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_arguments_are_kept() {
        assert_eq!(
            split_command("code --wait"),
            vec!["code".to_string(), "--wait".to_string()]
        );
        assert_eq!(split_command("  nvim "), vec!["nvim".to_string()]);
    }
}
