// Copyright (C) 2026 taylanot
// SPDX-License-Identifier: AGPL-3.0-or-later

//! The system clipboard, reached through the tools a desktop already has (`wl-copy`/`wl-paste`
//! on Wayland, `xclip` or `xsel` on X11, `pbcopy`/`pbpaste` on macOS). The editor copies to it and
//! pastes from it, so text moves between jtracker and other programs. When no tool works, an
//! in-memory register keeps copy and paste working inside the editor.

use std::io::Write;
use std::process::{Command, Stdio};

/// Somewhere to copy text to and paste text from.
pub trait Clipboard {
    fn copy(&mut self, text: &str);
    fn paste(&mut self) -> Option<String>;
}

/// A clipboard that only lives as long as the program. Used when the system has none, and in tests.
#[derive(Default)]
pub struct MemoryClipboard(Option<String>);

impl Clipboard for MemoryClipboard {
    fn copy(&mut self, text: &str) {
        self.0 = Some(text.to_string());
    }
    fn paste(&mut self) -> Option<String> {
        self.0.clone()
    }
}

/// One way to reach the system clipboard: the program and arguments that write, and that read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tool {
    pub write: (&'static str, &'static [&'static str]),
    pub read: (&'static str, &'static [&'static str]),
}

const WAYLAND: Tool = Tool {
    write: ("wl-copy", &[]),
    read: ("wl-paste", &["--no-newline"]),
};
const XCLIP: Tool = Tool {
    write: ("xclip", &["-selection", "clipboard", "-in"]),
    read: ("xclip", &["-selection", "clipboard", "-out"]),
};
const XSEL: Tool = Tool {
    write: ("xsel", &["--clipboard", "--input"]),
    read: ("xsel", &["--clipboard", "--output"]),
};
const MAC: Tool = Tool {
    write: ("pbcopy", &[]),
    read: ("pbpaste", &[]),
};

/// The tools that suit the session, best first. `wayland` and `x11` say what the session offers.
pub fn candidates(wayland: bool, x11: bool) -> Vec<Tool> {
    let mut tools = Vec::new();
    if cfg!(target_os = "macos") {
        tools.push(MAC);
    }
    if wayland {
        tools.push(WAYLAND);
    }
    if x11 {
        tools.push(XCLIP);
        tools.push(XSEL);
    }
    tools
}

fn installed(program: &str) -> bool {
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|dir| dir.join(program).is_file()))
        .unwrap_or(false)
}

/// The system clipboard through the first tool that is installed.
pub struct SystemClipboard {
    tool: Tool,
}

impl SystemClipboard {
    /// `None` when this session has no clipboard tool installed.
    pub fn detect() -> Option<Self> {
        let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
        let x11 = std::env::var_os("DISPLAY").is_some();
        candidates(wayland, x11)
            .into_iter()
            .find(|t| installed(t.write.0) && installed(t.read.0))
            .map(|tool| Self { tool })
    }
}

impl Clipboard for SystemClipboard {
    fn copy(&mut self, text: &str) {
        let (program, args) = self.tool.write;
        let Ok(mut child) = Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        let _ = child.wait();
    }

    fn paste(&mut self) -> Option<String> {
        let (program, args) = self.tool.read;
        let output = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        output
            .status
            .success()
            .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

/// The clipboard to use: the system's if there is one, else a register inside the program.
pub fn open() -> Box<dyn Clipboard> {
    match SystemClipboard::detect() {
        Some(system) => Box::new(system),
        None => Box::new(MemoryClipboard::default()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tools_follow_what_the_session_offers() {
        assert!(candidates(false, false)
            .iter()
            .all(|t| t.write.0 == "pbcopy"));
        assert_eq!(
            candidates(true, false).first().map(|t| t.write.0),
            Some("wl-copy")
        );
        let x = candidates(false, true);
        assert_eq!(x.first().map(|t| t.write.0), Some("xclip"));
        assert_eq!(x.last().map(|t| t.write.0), Some("xsel"));
    }

    #[test]
    fn the_memory_clipboard_returns_what_was_copied() {
        let mut clip = MemoryClipboard::default();
        assert_eq!(clip.paste(), None);
        clip.copy("hello");
        assert_eq!(clip.paste().as_deref(), Some("hello"));
    }

    /// Needs a desktop session with a clipboard tool: `cargo test -- --ignored system_clipboard`.
    #[test]
    #[ignore]
    fn system_clipboard_round_trip() {
        let mut clip = SystemClipboard::detect().expect("a clipboard tool is installed");
        clip.copy("jtracker clipboard check\nsecond line");
        assert_eq!(
            clip.paste().as_deref(),
            Some("jtracker clipboard check\nsecond line")
        );
    }
}
