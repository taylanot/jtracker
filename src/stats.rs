// Copyright (C) 2026 taylanot
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Statistics over the status history: how many applications were rejected in a time window,
//! how often applications end in rejection, and how long rejections take.

use crate::db::{Status, StatusEvent};
use anyhow::{bail, Context, Result};
use chrono::{DateTime, Duration, NaiveDate, TimeZone, Utc};
use std::collections::{BTreeMap, HashMap};

/// A half-open time range `[from, to)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
}

impl Window {
    /// The last `days` days, up to and including today.
    pub fn last_days(days: i64, now: DateTime<Utc>) -> Self {
        Self {
            from: now - Duration::days(days),
            to: now + Duration::days(1),
        }
    }

    /// Everything recorded so far.
    pub fn all_time(now: DateTime<Utc>) -> Self {
        Self {
            from: Utc.with_ymd_and_hms(1970, 1, 1, 0, 0, 0).unwrap(),
            to: now + Duration::days(1),
        }
    }

    /// From the start of `from` up to and including the day `to`.
    pub fn between(from: NaiveDate, to: NaiveDate) -> Result<Self> {
        if to < from {
            bail!("--to ({to}) is before --from ({from})");
        }
        let start = from.and_hms_opt(0, 0, 0).context("invalid start date")?;
        let end = to
            .succ_opt()
            .context("invalid end date")?
            .and_hms_opt(0, 0, 0)
            .context("invalid end date")?;
        Ok(Self {
            from: Utc.from_utc_datetime(&start),
            to: Utc.from_utc_datetime(&end),
        })
    }

    pub fn contains(&self, at: DateTime<Utc>) -> bool {
        at >= self.from && at < self.to
    }
}

/// Parses a `YYYY-MM-DD` date.
pub fn parse_day(s: &str) -> Result<NaiveDate> {
    NaiveDate::parse_from_str(s, "%Y-%m-%d")
        .with_context(|| format!("'{s}' is not a date (use YYYY-MM-DD)"))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub window: Window,
    /// Jobs that first reached each status inside the window, in `Status::ALL` order. A job
    /// counts once per status, however often that status was set.
    pub changes: Vec<(Status, usize)>,
    /// Jobs with an application (`applied`) inside the window.
    pub applications: usize,
    /// Of those, the ones that were rejected at any time.
    pub rejected_applications: usize,
    /// `rejected_applications / applications`, when there are applications.
    pub rejection_rate: Option<f64>,
    /// Median days from applying to rejection, over rejected applications.
    pub median_days_to_reject: Option<f64>,
    /// Jobs first rejected inside the window, grouped by `YYYY-MM`.
    pub rejects_by_month: Vec<(String, usize)>,
}

impl Report {
    pub fn count(&self, status: Status) -> usize {
        self.changes
            .iter()
            .find(|(s, _)| *s == status)
            .map_or(0, |(_, n)| *n)
    }
}

/// Builds the report for `window` from the full status history.
pub fn report(events: &[StatusEvent], window: Window) -> Report {
    // Parse timestamps once; ignore any that do not parse.
    let parsed: Vec<(i64, Status, DateTime<Utc>)> = events
        .iter()
        .filter_map(|e| {
            DateTime::parse_from_rfc3339(&e.at)
                .ok()
                .map(|t| (e.job_id, e.status, t.with_timezone(&Utc)))
        })
        .collect();

    let changes: Vec<(Status, usize)> = Status::ALL
        .into_iter()
        .map(|status| {
            let mut first: HashMap<i64, DateTime<Utc>> = HashMap::new();
            for (job_id, _, at) in parsed.iter().filter(|(_, s, _)| *s == status) {
                first
                    .entry(*job_id)
                    .and_modify(|t| *t = (*t).min(*at))
                    .or_insert(*at);
            }
            let n = first.values().filter(|at| window.contains(**at)).count();
            (status, n)
        })
        .collect();

    // Earliest time each job left `saved` (its application), and earliest rejection, across
    // all history. A rejection always implies an application, even if `applied` was never set.
    let mut first_applied: HashMap<i64, DateTime<Utc>> = HashMap::new();
    let mut first_rejected: HashMap<i64, DateTime<Utc>> = HashMap::new();
    // "Days to rejection" is measured from the explicit `applied` time, or from when the job
    // was saved if no application was recorded.
    let mut first_saved: HashMap<i64, DateTime<Utc>> = HashMap::new();
    let mut first_explicit_applied: HashMap<i64, DateTime<Utc>> = HashMap::new();
    let earliest = |map: &mut HashMap<i64, DateTime<Utc>>, id: i64, at: DateTime<Utc>| {
        map.entry(id)
            .and_modify(|t| *t = (*t).min(at))
            .or_insert(at);
    };
    for (job_id, status, at) in &parsed {
        match status {
            Status::Saved => earliest(&mut first_saved, *job_id, *at),
            Status::Applied => {
                earliest(&mut first_applied, *job_id, *at);
                earliest(&mut first_explicit_applied, *job_id, *at);
            }
            _ => earliest(&mut first_applied, *job_id, *at),
        }
        if *status == Status::Rejected {
            earliest(&mut first_rejected, *job_id, *at);
        }
    }

    // Applications are the jobs that started inside the window.
    let applications: Vec<i64> = first_applied
        .iter()
        .filter(|(_, at)| window.contains(**at))
        .map(|(id, _)| *id)
        .collect();

    let mut days = Vec::new();
    let mut rejected_applications = 0;
    for id in &applications {
        let started = first_applied[id];
        if let Some(rejected) = first_rejected.get(id).filter(|r| **r >= started) {
            rejected_applications += 1;
            let from = first_explicit_applied
                .get(id)
                .or_else(|| first_saved.get(id))
                .copied()
                .unwrap_or(started);
            days.push((*rejected - from).num_seconds() as f64 / 86_400.0);
        }
    }

    let mut by_month: BTreeMap<String, usize> = BTreeMap::new();
    for at in first_rejected.values() {
        if window.contains(*at) {
            *by_month.entry(at.format("%Y-%m").to_string()).or_insert(0) += 1;
        }
    }

    let rejection_rate = (!applications.is_empty())
        .then_some(rejected_applications as f64 / applications.len() as f64);

    Report {
        window,
        changes,
        applications: applications.len(),
        rejected_applications,
        rejection_rate,
        median_days_to_reject: median(&mut days),
        rejects_by_month: by_month.into_iter().collect(),
    }
}

fn median(values: &mut [f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mid = values.len() / 2;
    Some(if values.len().is_multiple_of(2) {
        (values[mid - 1] + values[mid]) / 2.0
    } else {
        values[mid]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(job_id: i64, status: Status, at: &str) -> StatusEvent {
        StatusEvent {
            job_id,
            status,
            at: at.to_string(),
        }
    }

    #[test]
    fn counts_rejections_inside_the_window_only() {
        let events = vec![
            ev(1, Status::Saved, "2026-01-05T09:00:00Z"),
            ev(1, Status::Applied, "2026-01-06T09:00:00Z"),
            ev(1, Status::Rejected, "2026-01-16T09:00:00Z"),
            ev(2, Status::Applied, "2026-02-01T09:00:00Z"),
            ev(2, Status::Rejected, "2026-02-03T09:00:00Z"),
            ev(3, Status::Applied, "2026-02-10T09:00:00Z"),
        ];
        let window = Window::between(
            NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
            NaiveDate::from_ymd_opt(2026, 1, 31).unwrap(),
        )
        .unwrap();
        let r = report(&events, window);
        assert_eq!(r.count(Status::Rejected), 1);
        assert_eq!(r.count(Status::Applied), 1);
        assert_eq!(r.rejects_by_month, vec![("2026-01".to_string(), 1)]);
        // Job 1 was applied in January and rejected 10 days later.
        assert_eq!(r.applications, 1);
        assert_eq!(r.rejected_applications, 1);
        assert_eq!(r.rejection_rate, Some(1.0));
        assert_eq!(r.median_days_to_reject, Some(10.0));
    }

    #[test]
    fn a_status_set_twice_counts_the_job_once() {
        let events = vec![
            ev(1, Status::Saved, "2026-01-05T09:00:00Z"),
            ev(1, Status::Saved, "2026-02-05T09:00:00Z"),
            ev(1, Status::Rejected, "2026-02-10T09:00:00Z"),
            ev(1, Status::Rejected, "2026-03-10T09:00:00Z"),
        ];
        let now = Utc.with_ymd_and_hms(2026, 4, 1, 0, 0, 0).unwrap();
        let r = report(&events, Window::all_time(now));
        assert_eq!(r.count(Status::Saved), 1);
        assert_eq!(r.count(Status::Rejected), 1);
        assert_eq!(r.rejects_by_month, vec![("2026-02".to_string(), 1)]);

        // The repeat does not count again in a later period either.
        let march = Window::between(
            NaiveDate::from_ymd_opt(2026, 3, 1).unwrap(),
            NaiveDate::from_ymd_opt(2026, 3, 31).unwrap(),
        )
        .unwrap();
        let r = report(&events, march);
        assert_eq!(r.count(Status::Rejected), 0);
        assert!(r.rejects_by_month.is_empty());
    }

    #[test]
    fn rate_and_median_over_several_applications() {
        let events = vec![
            ev(1, Status::Applied, "2026-03-01T00:00:00Z"),
            ev(1, Status::Rejected, "2026-03-03T00:00:00Z"), // 2 days
            ev(2, Status::Applied, "2026-03-01T00:00:00Z"),
            ev(2, Status::Rejected, "2026-03-11T00:00:00Z"), // 10 days
            ev(3, Status::Applied, "2026-03-01T00:00:00Z"),
            ev(4, Status::Applied, "2026-03-02T00:00:00Z"),
        ];
        let now = Utc.with_ymd_and_hms(2026, 4, 1, 0, 0, 0).unwrap();
        let r = report(&events, Window::all_time(now));
        assert_eq!(r.applications, 4);
        assert_eq!(r.rejected_applications, 2);
        assert_eq!(r.rejection_rate, Some(0.5));
        assert_eq!(r.median_days_to_reject, Some(6.0));
    }

    #[test]
    fn rejection_without_recorded_application_still_counts() {
        // Job 1 went straight from saved to rejected: it is an application that was rejected.
        let events = vec![
            ev(1, Status::Saved, "2026-05-01T00:00:00Z"),
            ev(1, Status::Rejected, "2026-05-08T00:00:00Z"),
            ev(2, Status::Saved, "2026-05-01T00:00:00Z"),
        ];
        let now = Utc.with_ymd_and_hms(2026, 6, 1, 0, 0, 0).unwrap();
        let r = report(&events, Window::all_time(now));
        assert_eq!(r.applications, 1);
        assert_eq!(r.rejected_applications, 1);
        assert_eq!(r.median_days_to_reject, Some(7.0));
    }

    #[test]
    fn empty_history_has_no_rates() {
        let now = Utc.with_ymd_and_hms(2026, 4, 1, 0, 0, 0).unwrap();
        let r = report(&[], Window::last_days(30, now));
        assert_eq!(r.applications, 0);
        assert_eq!(r.rejection_rate, None);
        assert_eq!(r.median_days_to_reject, None);
    }

    #[test]
    fn rejects_bad_ranges() {
        let from = NaiveDate::from_ymd_opt(2026, 5, 2).unwrap();
        let to = NaiveDate::from_ymd_opt(2026, 5, 1).unwrap();
        assert!(Window::between(from, to).is_err());
        assert!(parse_day("2026-13-40").is_err());
    }
}
