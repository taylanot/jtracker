// Copyright (C) 2026 taylanot
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Taking stored attachments back out of the database: saving them to a folder, or opening them
//! with the program the desktop uses for that kind of file.

use crate::db::{Attachment, Db};
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The name to write a file under: the last part only, without separators or control characters,
/// so a stored name can never point outside the folder it is written to.
pub fn safe_name(stored: &str) -> String {
    let base = stored.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base.chars().filter(|c| !c.is_control()).collect();
    let cleaned = cleaned.trim().trim_start_matches('.').to_string();
    if cleaned.is_empty() {
        "attachment".to_string()
    } else {
        cleaned
    }
}

/// `dir/name`, or `dir/name (1).ext`, `dir/name (2).ext`, … when the name is taken.
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    (1..)
        .map(|n| dir.join(format!("{stem} ({n}){ext}")))
        .find(|p| !p.exists())
        .expect("an unused name exists")
}

/// `~/Downloads` when it exists, else the current folder.
pub fn downloads_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(|h| PathBuf::from(h).join("Downloads"))
        .filter(|d| d.is_dir())
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Saves an attachment. `dest` may be a folder (the file keeps its name), a new file path, or
/// nothing (the downloads folder). An existing file is never overwritten.
pub fn save_attachment(db: &Db, att: &Attachment, dest: Option<&Path>) -> Result<PathBuf> {
    let name = safe_name(&att.file_name);
    let path = match dest {
        None => unique_path(&downloads_dir(), &name),
        Some(d) if d.is_dir() => unique_path(d, &name),
        Some(file) => {
            if file.exists() {
                bail!(
                    "{} already exists; choose another name or a folder",
                    file.display()
                );
            }
            if let Some(parent) = file.parent().filter(|p| !p.as_os_str().is_empty()) {
                if !parent.is_dir() {
                    bail!("the folder {} does not exist", parent.display());
                }
            }
            file.to_path_buf()
        }
    };
    db.export_attachment(att.id, &path)?;
    Ok(path)
}

/// Copies an attachment to a private temporary folder and opens it with the desktop's program.
pub fn open_attachment(db: &Db, att: &Attachment) -> Result<PathBuf> {
    let dir = std::env::temp_dir().join(format!("jtracker-open-{}", std::process::id()));
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    let path = unique_path(&dir, &safe_name(&att.file_name));
    db.export_attachment(att.id, &path)?;
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let mut child = Command::new(opener)
        .arg(&path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("could not start {opener}"))?;
    // Reap the opener in the background so it does not linger as a zombie.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::{AttachmentKind, SaveOutcome};
    use crate::posting::Posting;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("jtracker-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn stored_names_cannot_point_outside_the_folder() {
        assert_eq!(safe_name("cv.pdf"), "cv.pdf");
        assert_eq!(safe_name("../../etc/passwd"), "passwd");
        assert_eq!(safe_name("C:\\Users\\me\\cv.pdf"), "cv.pdf");
        assert_eq!(safe_name(".bashrc"), "bashrc");
        assert_eq!(safe_name("a\u{1b}[31mb.pdf"), "a[31mb.pdf");
        assert_eq!(safe_name(""), "attachment");
        assert_eq!(safe_name("dir/"), "attachment");
    }

    #[test]
    fn a_stored_pdf_comes_back_byte_for_byte_and_never_overwrites() {
        let dir = scratch("roundtrip");
        let original = dir.join("cv.pdf");
        let bytes: Vec<u8> = (0..=255u8).cycle().take(5000).collect();
        std::fs::write(&original, &bytes).unwrap();

        let mut db = Db::open_in_memory().unwrap();
        let posting = Posting {
            url: "https://a.example/1".into(),
            title: "T".into(),
            company: None,
            location: None,
            contract_type: None,
            salary: None,
            experience: None,
            description: None,
            requirements: None,
            nice_to_have: None,
            offer: None,
            contact: None,
            date_posted: None,
            valid_through: None,
            apply_url: None,
            raw_json: None,
        };
        let SaveOutcome::Created(id) = db.save_posting(&posting).unwrap() else {
            panic!()
        };
        let att = db
            .add_attachment(id, AttachmentKind::Cv, &original)
            .unwrap();
        std::fs::remove_file(&original).unwrap();

        let out = scratch("out");
        let first = save_attachment(&db, &att, Some(&out)).unwrap();
        assert_eq!(first, out.join("cv.pdf"));
        assert_eq!(std::fs::read(&first).unwrap(), bytes);
        let second = save_attachment(&db, &att, Some(&out)).unwrap();
        assert_eq!(second, out.join("cv (1).pdf"));
        // A named file is written once; an existing one is refused.
        let named = out.join("mine.pdf");
        save_attachment(&db, &att, Some(&named)).unwrap();
        assert!(save_attachment(&db, &att, Some(&named)).is_err());
        assert!(save_attachment(&db, &att, Some(&out.join("missing/x.pdf"))).is_err());
        assert_eq!(db.attachment(att.id).unwrap().unwrap().file_name, "cv.pdf");
        assert!(db.attachment(999).unwrap().is_none());
    }
}
