// Copyright (C) 2026 taylanot
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Fetches a posting's web page directly and turns it into the text a person sees. Scripts,
//! navigation, headers, footers and forms are left out; the text of everything else is kept
//! exactly as the page has it.

use crate::import::validate_url;
use anyhow::{anyhow, Context, Result};
use reqwest::redirect::Policy;
use scraper::{ElementRef, Html, Node};
use std::time::Duration;

/// How long the page may take to answer.
pub const FETCH_LIMIT_SECS: u64 = 20;

/// Redirects are followed at most this many times.
const MAX_REDIRECTS: usize = 5;

/// Fetches the HTML of `url`. Every redirect must lead to a public web address.
pub async fn fetch_html(url: &url::Url) -> Result<String> {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(FETCH_LIMIT_SECS))
        .user_agent("jtracker")
        .redirect(Policy::custom(|attempt| {
            if attempt.previous().len() >= MAX_REDIRECTS {
                attempt.error("too many redirects")
            } else if validate_url(attempt.url().as_str()).is_err() {
                attempt.error("a redirect led to a non-public address")
            } else {
                attempt.follow()
            }
        }))
        .build()
        .context("could not prepare the web request")?;
    let response = client
        .get(url.clone())
        .header("accept", "text/html,application/xhtml+xml")
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                anyhow!("the page did not answer within {FETCH_LIMIT_SECS} s")
            } else {
                anyhow!("the page could not be fetched ({e})")
            }
        })?;
    let status = response.status();
    if !status.is_success() {
        return Err(anyhow!("the page answered HTTP {}", status.as_u16()));
    }
    response
        .text()
        .await
        .map_err(|e| anyhow!("the page could not be read ({e})"))
}

/// What a page says about itself outside its visible text: its title, its site name, and the
/// employer named in its job-posting data (schema.org `hiringOrganization`).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct PageHints {
    pub title: Option<String>,
    pub site_name: Option<String>,
    pub employer: Option<String>,
}

pub fn page_hints(html: &str) -> PageHints {
    let document = Html::parse_document(html);
    let pick = |css: &str, attr: Option<&str>| -> Option<String> {
        let selector = scraper::Selector::parse(css).ok()?;
        let el = document.select(&selector).next()?;
        let raw = match attr {
            Some(a) => el.value().attr(a)?.to_string(),
            None => el.text().collect::<String>(),
        };
        let clean = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        (!clean.is_empty()).then_some(clean)
    };
    let mut employer = None;
    if let Ok(selector) = scraper::Selector::parse(r#"script[type="application/ld+json"]"#) {
        for script in document.select(&selector) {
            let text: String = script.text().collect();
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) {
                employer = employer.or_else(|| hiring_organization(&value));
            }
        }
    }
    PageHints {
        title: pick("title", None),
        site_name: pick(r#"meta[property="og:site_name"]"#, Some("content")),
        employer,
    }
}

/// The name in the first `hiringOrganization` found anywhere in the JSON.
fn hiring_organization(value: &serde_json::Value) -> Option<String> {
    use serde_json::Value;
    match value {
        Value::Object(map) => {
            if let Some(org) = map.get("hiringOrganization") {
                let name = match org {
                    Value::String(s) => Some(s.as_str()),
                    Value::Object(o) => o.get("name").and_then(Value::as_str),
                    _ => None,
                };
                if let Some(name) = name.map(str::trim).filter(|n| !n.is_empty()) {
                    return Some(name.to_string());
                }
            }
            map.values().find_map(hiring_organization)
        }
        Value::Array(items) => items.iter().find_map(hiring_organization),
        _ => None,
    }
}

/// Elements whose text is not part of the posting.
const SKIPPED: [&str; 12] = [
    "script", "style", "noscript", "template", "svg", "nav", "header", "footer", "form", "button",
    "iframe", "select",
];

/// Elements that start a new line in the text.
const BLOCKS: [&str; 22] = [
    "p",
    "div",
    "section",
    "article",
    "li",
    "ul",
    "ol",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "br",
    "tr",
    "table",
    "dt",
    "dd",
    "label",
    "blockquote",
    "pre",
    "hr",
];

/// The visible text of a page, one block per line, with the spacing inside a line collapsed.
pub fn page_text(html: &str) -> String {
    let document = Html::parse_document(html);
    let root = document
        .select(&scraper::Selector::parse("body").expect("valid selector"))
        .next()
        .unwrap_or_else(|| document.root_element());
    let mut out = String::new();
    collect(root, &mut out);
    let lines: Vec<String> = out
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect();
    let kept: Vec<String> = lines.into_iter().filter(|l| !l.is_empty()).collect();
    kept.join("\n")
}

fn collect(element: ElementRef, out: &mut String) {
    for child in element.children() {
        match child.value() {
            Node::Text(text) => out.push_str(text),
            Node::Element(_) => {
                let Some(el) = ElementRef::wrap(child) else {
                    continue;
                };
                let name = el.value().name();
                if SKIPPED.contains(&name) || el.value().attr("aria-hidden") == Some("true") {
                    continue;
                }
                if BLOCKS.contains(&name) {
                    out.push('\n');
                }
                collect(el, out);
                if BLOCKS.contains(&name) {
                    out.push('\n');
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_text_keeps_the_posting_and_drops_the_page_furniture() {
        let html = r#"<html><body>
            <nav><a>Menu</a></nav>
            <script>var x = 1;</script>
            <h2>Your role</h2>
            <p>Build   AI solutions for our clients.</p>
            <ul><li>Python</li><li>SQL</li></ul>
            <form><label>Email *</label><input></form>
            <footer>Legal</footer>
        </body></html>"#;
        assert_eq!(
            page_text(html),
            "Your role\nBuild AI solutions for our clients.\nPython\nSQL"
        );
    }

    #[test]
    fn the_employer_is_read_from_the_job_posting_data() {
        let html = r#"<html><head><title>Scientific Programmer | Careers at UMC Utrecht</title>
            <meta property="og:site_name" content="Careers at UMC Utrecht">
            <script type="application/ld+json">{"@graph":[{"@type":"JobPosting","hiringOrganization":{"@type":"Organization","name":"UMC Utrecht"}}]}</script>
            </head><body><p>Text</p></body></html>"#;
        let hints = page_hints(html);
        assert_eq!(hints.employer.as_deref(), Some("UMC Utrecht"));
        assert_eq!(hints.site_name.as_deref(), Some("Careers at UMC Utrecht"));
        assert!(hints.title.unwrap().contains("Scientific Programmer"));
        assert_eq!(
            page_hints("<html><body>x</body></html>"),
            PageHints::default()
        );
    }
}
