# jtracker

**A job application tracker for the terminal.** Paste the link of a job posting and jtracker saves it, so you stop losing job descriptions, forgetting which CV you sent, or wondering which motivation letter went where.

If you live in the terminal and know your way around `vim`, I welcome you to a yet another tool.

> [!WARNING]
> **jtracker is under active development.** Features, keys, commands and the database layout can change between versions, and there are bugs. Read results against the original posting, and **back up your database** (it is one file, see Install) before updating.

## What it does

- **Saves a posting from its URL.** The page is fetched and its text is kept exactly as written, from the job title on. Nothing is summarised, and the original link stays with the job.
- **Sorts the text into fields.** Requirements, nice-to-have skills, the offer, the contact person, salary, experience, location, contract and closing date, each shown as bullet points you can edit.
- **Remembers each company once.** Its about text is looked up on its own site (or the web) the first time and stored, and the Companies tab shows every role you applied for there, and when.
- **Follows each application.** Statuses from saved to accepted or rejected, with a history, and statistics on rejections: how many, what rate, and how long they take.
- **Keeps your paperwork together.** Any number of Markdown notes per job, and attached files (CV, motivation letter, anything else) can be stored and exported when needed.

## Requirements

- Linux (x86_64 or arm64) or macOS on Apple Silicon for the prebuilt binaries. On an Intel Mac, or anything else, build it yourself with [Rust](https://rustup.rs) (see Install and update).
- The [`claude` CLI](https://docs.claude.com/en/docs/claude-code), installed and logged in. For now it is what sorts a posting's text into fields. It gets no tools and only the page text. I would like to make the language model replaceable (a local model or another provider), so jtracker does not depend on one tool.
- Optional: a clipboard tool, so that copy and paste in the field editor reach your other programs. See [Clipboard setup](#clipboard-setup) for which one to install.

## Quick start

```sh
curl -fsSL https://raw.githubusercontent.com/taylanot/jtracker/main/install.sh | sh
jtracker add https://example.com/jobs/123     # save a posting
jtracker                                      # open the tracker
```

Press `a` in the tracker to add more postings, `l` to read one, `E` to edit a field, `1`–`6` to set its status and `q` to quit. The full list of keys is below.

## Install and update

Prebuilt binaries for Linux and macOS are attached to each [GitHub Release](https://github.com/taylanot/jtracker/releases). The install script picks the right one for your system, checks its checksum and puts it in `~/.local/bin/jtracker`:

```sh
curl -fsSL https://raw.githubusercontent.com/taylanot/jtracker/main/install.sh | sh
```

**To update, run the same command again.** It replaces the binary only when a newer release exists and never touches the database (back it up anyway, see below). `JTRACKER_VERSION=v0.2.0` installs a specific release, and `JTRACKER_INSTALL_DIR=/some/dir` installs elsewhere. `~/.local/bin` must be on your `PATH`; the script tells you if it is not. Remove jtracker with `rm ~/.local/bin/jtracker`.

**From source**, with Rust installed:

```sh
cd jtracker                   # your clone of the repository
cargo install --path .        # builds a release binary and copies it to ~/.cargo/bin/jtracker
```

`~/.cargo/bin` must be on your `PATH` (rustup adds it). Update with `cargo install --path . --force`, remove with `cargo uninstall jtracker`. Keep only one of the two installs, or make sure the one you want comes first on your `PATH`.

The database lives in `$XDG_DATA_HOME/jtracker/jtracker.db` (usually `~/.local/share/jtracker/jtracker.db`), whatever directory you run from. Use `--db FILE` or the `JTRACKER_DB` variable to use another file, for example `export JTRACKER_DB=~/path/to/old/jtracker.db` to keep using an existing database. Back up the tracker by copying that one file. The tools used for fetching and sorting are `claude` (on your `PATH`) and, for the clipboard, `wl-clipboard`, `xclip`, `xsel` or `pbcopy`.

## Clipboard setup

The field editor (`E`) copies to and pastes from your system clipboard through a small command-line tool. jtracker uses the first one it finds, so you only need the one that matches your desktop. Without any of them the editor still works, but copy and paste stay inside jtracker and never reach other programs.

**Which one do I need?** Find out which kind of session you are running:

```sh
echo $XDG_SESSION_TYPE        # prints wayland or x11
```

| Your session | Install | Provides | Notes |
| --- | --- | --- | --- |
| `wayland` (GNOME and KDE on current Fedora, Ubuntu 22.04 and later, and Arch, plus Sway and Hyprland) | `wl-clipboard` | `wl-copy`, `wl-paste` | Needs both commands, and the one package has both. |
| `x11` (older or minimal desktops, i3, many remote desktops) | `xclip` | `xclip` | The usual choice. |
| `x11`, if you prefer it or `xclip` is not packaged | `xsel` | `xsel` | Used only when `xclip` is missing. |
| macOS | nothing | `pbcopy`, `pbpaste` | Part of the system. |

**Install commands**

```sh
# Debian, Ubuntu, Mint
sudo apt install wl-clipboard      # Wayland
sudo apt install xclip             # X11

# Fedora
sudo dnf install wl-clipboard      # Wayland
sudo dnf install xclip             # X11

# Arch, Manjaro
sudo pacman -S wl-clipboard        # Wayland
sudo pacman -S xclip               # X11

# openSUSE
sudo zypper install wl-clipboard   # Wayland
sudo zypper install xclip          # X11

# macOS: nothing to install
```

Not sure, or running over SSH or in a container? Install both `wl-clipboard` and `xclip`: jtracker picks the Wayland tool when a Wayland display is set and an X11 tool when an X display is set. Over plain SSH without X forwarding there is no desktop clipboard to reach, so copy and paste stay inside jtracker.

**Check that it is found**

```sh
command -v wl-copy wl-paste xclip xsel pbcopy     # each line printed is an installed tool
```

Then in the editor press `yy` on a line, leave with `:q!`, and run `wl-paste` (Wayland) or `xclip -o -selection clipboard` (X11) in a terminal: you should see the line. Pasting works the other way round: copy text in another program and press `p` in the editor.

## Usage

```sh
jtracker add https://example.com/jobs/123     # fetch, sort with claude and save one posting
jtracker refresh 1                            # read a tracked posting again (keeps status, notes, files)
jtracker                                      # open the interactive tracker (same as `jtracker tui`)
jtracker list
jtracker set 1 applied                        # saved, applied, interview, accepted, rejected, withdrawn (or 1-6)
jtracker note 1 Recruiter replied on Monday
jtracker note 1 --edit                        # write a note in $VISUAL or $EDITOR (Markdown)
jtracker note 1 --file prep.md                # add a Markdown file as a note
jtracker companies                          # each company once: roles, applications, first and last time
jtracker applications                         # each role applied for, with the time (--company NAME to narrow)
jtracker notes 1                             # list a job's notes, with their ids
jtracker note-rm 4                            # delete one note
jtracker rm 1                                 # delete a job with its notes, files and history (asks first; --yes skips)
jtracker attach 1 ~/cv.pdf --kind cv         # cv, motivation or other
jtracker stats --from 2026-01-01 --to 2026-06-30
jtracker stats --days 90                      # default: the last 90 days
```

## Interactive tracker

| Key | Action |
| --- | --- |
| `j` `k` | move through the list (or scroll the reader when it has focus) |
| `g` `G` | jump to the top or bottom of the list (or of the reader) |
| `l` | focus the reader pane |
| `Enter` | focus the reader and maximize it (press again to restore) |
| `h` | leave the reader and return to the list |
| `[` `]` | in the reader: jump to the previous or next section |
| `PgUp` `PgDn` | scroll the reader by a page |
| `/` | search title, company, location and description (live); `Esc` clears |
| `F` | cycle the status filter |
| `o` | open the job's link in the browser |
| `r` | read the selected job's page again |
| `a` | add a job by URL |
| `n` | write a new note in your editor (Markdown) |
| `{` `}` | in the reader's Notes section: pick the previous or next note |
| `E` | choose a field (Overview, Requirements, Nice to have, Offer, Contact, Description or Company) and edit it with the built-in vim-style editor |
| `e` | edit the picked note in your editor (the newest one is picked by default) |
| `x` | in the reader: delete the picked note. In the job list: delete the selected job, with its notes, files and history |

Deleting asks for `y`; any other key cancels.
| `(` `)` | pick the previous or next attachment (the newest is picked by default) |
| `s` | save the picked attachment to `~/Downloads` (or the current folder); an existing file is never overwritten |
| `O` | open the picked attachment with your desktop's program |
| `f` | attach a file: type `cv`, `motivation` or `other`, a space, then the path |
| `1`–`6` | set status: saved, applied, interview, accepted, rejected, withdrawn |
| `Tab` | cycle Jobs, Companies and Stats |
| `[` `]` | on Stats: change the period |
| `q` | quit |

Text wraps to the window: the help bar and the status line take as many rows as they need, job titles and the reader wrap, and below 90 columns the job list sits above the details (and the Stats charts are stacked).

The reader is split into sections: Overview, Requirements, Nice to have, Offer, Contact, Description, Company, Notes, Attachments and History. The section bar at the top of the reader shows the current one.

## What is stored

- **Companies:** stored once each. "Datacation" and "Datacation B.V." are the same company (names are matched without case, punctuation and legal form). Its website and "about" text are kept in one place, and every job points to it. The database has two views you can query directly with `sqlite3`: `company_overview` (one row per company) and `applications` (one row per role applied for, with the time).
- **Job:** title, location, contract type, salary, experience, the full job text, posting date, closing date, and the link you added (the only link shown or opened).
- **Categories:** requirements, nice-to-have skills, the offer (conditions and benefits) and the contact person or address are stored separately. `claude` sorts the advertisement into them whenever a posting is read with `add` or `refresh`. The closing date is the earliest date still to come, and a past date never replaces one that is still open.
- **How the sorting works:** `claude` copies each sentence or bullet of the advertisement into requirements, nice to have, offer, contact, closing date, salary and experience. A second, short `claude` call then checks which list each item belongs in, and drops slogans and duplicates. Each item must share most of its words with the advertisement text, so invented items are dropped and listed as "left out". The sorting can still put an item in the wrong category, so check the result, and fix it with `E`.
- **Salary and experience:** read by the LLM together with the rest of the posting. The prompt asks for the pay exactly as written, with currency and period, and for the years of experience asked for. Both are checked against the text like the other values.
- **Limits:** the details are only as good as the model's reading of the page. Use `refresh` to read the page again, or `E` to fix a field by hand (a refresh replaces fields you edited).
- **History:** every status change with its time. Setting the status a job already has records nothing. Statistics are computed from this history, and count each job once per status, at the first time it got that status.
- **Notes:** any number per job. Each is Markdown text, with a title taken from its first heading or line, and an edited date once it has been changed. Notes are written and edited in your editor (`$VISUAL`, then `$EDITOR`, then `vi`), or added from a file. They are shown rendered as Markdown: headings, bullet and numbered lists, block quotes, code blocks, rules, and **bold**, *italic*, `code` and links. Deleting a job removes its notes, files and status history, but not its company.
- **Attachments:** files are copied into the database as they are (the bytes of the PDF itself), up to 20 MB each. Get them back with `jtracker attachments`, `jtracker export <ID> [--to FOLDER_OR_FILE]` and `jtracker open <ID>`, or with `s` and `O` in the TUI.

## Fetching and LLMs

- Every add and refresh downloads the posting's page directly (20 s limit, at most 5 redirects, each redirect checked the same way as the first URL). The page's visible text is kept, with menus, headers, footers, scripts and forms removed.
- The URL is checked before anything is downloaded. Only public http and https addresses are accepted: no IP addresses, `localhost`, local-network names, or credentials in the URL.
- The description is the page's text from the job title onward, copied as it is, without length limit. Requirements, offer and contact are copied in the same way.
- `claude` (model `claude-haiku-5-5`) only sorts that text into fields such as title, salary, experience and closing date. It gets no tools, no MCP servers, no user, project or local settings, no hooks and no CLAUDE.md. Each call runs in an empty temporary directory with a cleared environment, has a 150 s limit and a 0.50 USD budget cap.
- A value the model returns is kept only if its words appear in the page text, so invented wording is dropped. The company's about text is kept only when the page supports it.
- Text from the page is treated as data. Model answers are cleaned of terminal escape sequences and control characters before they are stored.
- Company information (name, website, about) is stored once in the companies table and looked up only for a company that has no about text yet. First its own site is tried: links on the job page that point to an about page, then `/about`, `/about-us`, `/over-ons` and similar. If that gives nothing, the web is searched for the company name (DuckDuckGo, without job boards and social sites) and the top results are tried the same way. Our own code fetches every page; `claude` only copies the company's description out of a page's text, with no tools. A page is used only if it names the company and the copied text is found in it. At most 3 pages are sent to `claude` per company. The overview reads the stored text; later jobs from the same company do not search again.
- A posting read by the LLM gets a note saying so. Check its details against the posting.
- Each step is shown as it happens, both on the command line and in the status line of the TUI. If nothing can be read, the message says why, and nothing is saved.

## Companies

- The Companies tab (Tab key) lists each company once, with its number of roles and how many were applied to. The selected company shows its website, its about text, and each role with its status and the time it was applied to.
- `jtracker companies` and `jtracker applications [--company NAME]` print the same information.

## Editing fields

`E` asks which field to edit (`j` `k` or `1`–`7` choose, `Enter` opens, `Esc` cancels), with the section you are reading preselected, then opens it in a small vim-style editor that starts in normal mode.

- **Overview** is a form with one `Name: value` line each for Title, Company, Location, Contract, Salary, Experience and Closes (a date). Removing a line clears that field; the title cannot be empty.
- **Requirements, Nice to have, Offer, Contact** are lists with one item per line. The reader shows each item as a bullet point.
- **Description** is free text. **Company** is the company's about text; every job of that company shows it.

| Keys | Action |
| --- | --- |
| `h j k l`, arrows | move; `w` `b` `e` by word, `0` `^` `$` in the line, `gg` `G` in the text; counts such as `3j` work |
| `i` `a` `I` `A` `o` `O` | insert before or after the cursor, at the start or end of the line, on a new line below or above; `Esc` returns to normal mode |
| `v` `V` | select by characters or by lines; move to extend, `o` swaps the ends, `Esc` cancels |
| `y` `d` `c` | copy, cut or change the selection, or after a motion: `yw`, `d$`, `cw`, `dG`; doubled for lines: `yy`, `dd`, `cc` |
| `x` `X` `D` `C` `J` `r` | delete a character, delete to the end of the line, change to the end of the line, join lines, replace a character |
| `p` `P` | paste after or before the cursor; text that ends with a newline is pasted as whole lines |
| `u` `Ctrl-r` | undo and redo |
| `:w` `Ctrl-s` | save and keep editing |
| `:wq` `ZZ` | save and close |
| `:q` | close (refused while there are unsaved changes) |
| `:q!` `ZQ` | close and drop the changes |

Copy and cut go to the system clipboard, and paste comes from it, so text moves between jtracker and other programs. Which tool to install for your desktop is explained in [Clipboard setup](#clipboard-setup); without one, copy and paste work inside the editor only. A save that fails (for example an empty title or a date it cannot read) shows the reason and keeps the editor open.

Reading a job's page again with `r` replaces the fields it reads, including ones you edited.

## Statistics

- *Applied in period*: jobs that left `saved` inside the period.
- *Rejected in period*: rejections recorded inside the period.
- *Rejection rate*: of the applications in the period, the share that were later rejected.
- *Median days to rejection*: from the `applied` time, or from when the job was saved if no application was recorded.

## Limits

- Everything about a posting comes from the LLM's reading of its page. Pages that need a login, or that load their content only in a browser, may not be readable.
- A company's about text is found once, from the first posting of that company, and is not refreshed afterwards. A web search can fail or find the wrong company; the page must name the company, but check the text.

## Build and test

```sh
cargo build --bins
cargo test
```

## Development

Install the pre-commit hook once, after `git init` or cloning:

```sh
git config core.hooksPath .githooks
```

Before each commit it refuses staged database files and Rust files without the licence header, then runs `cargo fmt --check`, `cargo clippy -- -D warnings` and `cargo test`. It runs them with rustup's stable Rust, the version CI uses, even if another Rust (for example Homebrew's) comes first on your `PATH`, and warns when that Rust is out of date (`rustup update stable`). Without rustup it falls back to the `cargo` on your `PATH`. CI (`.github/workflows/ci.yml`) runs the same checks on pull requests to `main` and `develop` and on pushes to `develop`.

### Releasing

On `main`, with a clean working tree:

```sh
scripts/release.sh patch      # or minor, major, or an explicit version such as 0.3.0
```

It bumps the version in `Cargo.toml`, runs the checks, commits `Release vX.Y.Z`, tags it and, after you confirm, pushes the branch and tag. The tag starts `.github/workflows/release.yml`, which checks the code again, builds the three binaries (Linux x86_64 and arm64, macOS Apple Silicon) and publishes them as a GitHub Release. When it is green, run the install command on your machines to update. A tag with a suffix such as `v0.3.0-rc1` is published as a prerelease, which the install script only uses when asked for it with `JTRACKER_VERSION`.

## Contributing

Bug reports, ideas and code are welcome. Everything starts with an issue.

**Reporting a bug.** Open an issue with the *Bug report* template: what you did, what you expected, what happened, the output as text, and your version (`jtracker --version`), system and terminal. For a posting that was read wrongly, give its URL if it is public. Never attach your database or CV: they hold your notes and application history. Search the existing issues first, and add to one if it is the same problem.

**Suggesting a feature.** Open an issue with the *Feature request* template and describe the problem before the solution. Please wait for a short discussion before writing a large change, so the work is not wasted if the idea does not fit. Small fixes and documentation changes can go straight to a pull request.

**Sending code.**

1. Fork the repository (or, with write access, branch in it) and **always start from `develop`**: `git switch develop && git pull`, then `git switch -c fix/short-name` (or `feature/short-name`).
2. Install the pre-commit hook (see Development) and keep to the existing style. Commits should be small, with a message that says why.
3. Add a test with the change: a new behaviour needs one, and a bug fix needs one that failed before the fix. The tests run offline; keep them that way, and never point them at a real database.
4. Update this README if keys, commands or behaviour change, and start every new `.rs` file with the licence header (the hook and CI check it).
5. Open the pull request **against `develop`**, fill in the template and link the issue (`Closes #123`). CI must be green. Expect a review; push further commits to the same branch to answer it.

`main` holds released versions only. The maintainer merges `develop` into it when a release is ready, so pull requests to `main` will be asked to retarget.

By contributing you agree that your work is licensed under the same terms as the project, the AGPL-3.0-or-later. For a security problem, do not open a public issue: use the repository's *Security* tab (private vulnerability report) instead.

## License

Copyright (C) 2026 taylanot. jtracker is free software under the [GNU Affero General Public License, version 3 or later](LICENSE): you may use, change and share it, and anyone who shares a changed version, or lets people use one over a network, must make its source available under the same licence.

