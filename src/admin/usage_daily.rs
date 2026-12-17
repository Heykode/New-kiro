//! Calendar reports survive the dashboard's rolling window. Read the append-only
//! JSONL outside the request path. A snapshot replaces (never adds to) a day.
use super::usage_stats::{BucketStats, UsageRecord, UsageRecorder};
use chrono::{Local, NaiveDate};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
};

pub(super) struct DailyReports {
    root: PathBuf,
    // Coordinate readers with rotation; never hold the JSONL writer lock during aggregation.
    guard: Mutex<()>,
}

#[derive(Deserialize)]
struct Line {
    #[serde(flatten)]
    record: UsageRecord,
    #[serde(default, rename = "routingGroup")]
    group: Option<String>,
}
#[derive(Serialize, Deserialize)]
struct Daily {
    date: NaiveDate,
    bytes: u64,
    modified: Option<std::time::SystemTime>,
    rows: Vec<((u64, u64, Option<String>), BucketStats)>,
    invalid: u64,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Report {
    pub rows: Vec<ReportRow>,
    pub missing_days: Vec<NaiveDate>,
    pub invalid_records: u64,
    pub unknown_group_calls: u64,
    pub as_of: NaiveDate,
    pub covered_days: Vec<NaiveDate>,
}
#[derive(Serialize)]
pub(super) struct ReportRow {
    pub id: u64,
    #[serde(flatten)]
    pub usage: BucketStats,
}

impl DailyReports {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
            guard: Mutex::new(()),
        }
    }

    pub fn archive(&self, date: NaiveDate, purge: Option<&UsageRecorder>) -> anyhow::Result<()> {
        let _lock = self.guard.lock();
        let day = self.load(date, purge.is_some())?;
        if let Some(recorder) = purge
            && let Some(day) = day
        {
            anyhow::ensure!(
                date < Local::now().date_naive() && day.invalid == 0 && !day.rows.is_empty(),
                "记录为空、未结束或存在无法读取的记录"
            );
            let path = self.root.join("usage_daily").join(format!("{date}.json"));
            anyhow::ensure!(
                fs::read(&path)? == serde_json::to_vec(&day)?,
                "归档回读不一致"
            );
            #[cfg(unix)]
            File::open(path.parent().unwrap())?.sync_all()?;
            let modified = day
                .modified
                .ok_or_else(|| anyhow::anyhow!("缺少日志修改时间"))?;
            recorder.remove_archived_log(date, day.bytes, modified)?;
        }
        Ok(())
    }

    fn raw(&self, date: NaiveDate) -> PathBuf {
        self.root.join(format!("usage_log.{date}.jsonl"))
    }

    fn load(&self, date: NaiveDate, force: bool) -> anyhow::Result<Option<Daily>> {
        let path = self.root.join("usage_daily").join(format!("{date}.json"));
        let snapshot = || -> anyhow::Result<Option<Daily>> {
            match File::open(&path) {
                Ok(file) => {
                    let d: Daily = serde_json::from_reader(BufReader::new(file))?;
                    anyhow::ensure!(d.date == date, "归档日期不匹配");
                    Ok(Some(d))
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e.into()),
            }
        };
        let file = match File::open(self.raw(date)) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return snapshot(),
            Err(e) => return Err(e.into()),
        };
        let meta = file.metadata()?;
        let bytes = meta.len();
        let modified = meta.modified().ok();
        let prev = snapshot()?;
        if let Some(old) = prev.as_ref() {
            anyhow::ensure!(bytes >= old.bytes, "原始日志小于现有归档，拒绝覆盖");
            if !force && old.bytes == bytes && modified.is_some() && modified == old.modified {
                return Ok(prev);
            }
        }
        let mut counts = BTreeMap::<_, BucketStats>::new();
        let mut invalid = 0;
        // Freeze the read boundary; concurrent appends are picked up next time.
        for line in BufReader::new(file.take(bytes)).split(b'\n') {
            let line = line?;
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            match serde_json::from_slice::<Line>(&line) {
                Ok(Line { record: r, group })
                    if r.credits.is_finite()
                        && r.credits >= 0.0
                        && chrono::DateTime::parse_from_rfc3339(&r.ts).is_ok() =>
                {
                    counts
                        .entry((r.credential_id, r.key_id, group))
                        .or_default()
                        .add(&r);
                }
                _ => invalid += 1,
            }
        }
        let day = Daily {
            date,
            bytes,
            modified,
            rows: counts.into_iter().collect(),
            invalid,
        };
        if date < Local::now().date_naive() && invalid == 0 && !day.rows.is_empty() {
            fs::create_dir_all(path.parent().unwrap())?;
            crate::common::fs::write_atomic(&path, serde_json::to_vec(&day)?)?;
        }
        Ok(Some(day))
    }

    pub fn query(
        &self,
        start: NaiveDate,
        end: NaiveDate,
        by_key: bool,
        key: Option<u64>,
        group: Option<&str>,
    ) -> anyhow::Result<Report> {
        anyhow::ensure!(
            end >= start && (end - start).num_days() < 31,
            "报表最多查询 31 天"
        );
        let mut report = Report {
            rows: vec![],
            missing_days: vec![],
            invalid_records: 0,
            unknown_group_calls: 0,
            as_of: Local::now().date_naive(),
            covered_days: vec![],
        };
        let mut rows = BTreeMap::<_, BucketStats>::new();
        for date in start
            .iter_days()
            .take_while(|d| *d <= end && *d <= report.as_of)
        {
            let day = {
                let _lock = self.guard.lock();
                self.load(date, false)?
            };
            let Some(day) = day else {
                report.missing_days.push(date);
                continue;
            };
            report.invalid_records += day.invalid;
            if day.rows.is_empty() {
                report.missing_days.push(date);
                continue;
            }
            report.covered_days.push(date);
            for ((account, key_id, routed), usage) in day.rows {
                if key.is_some_and(|wanted| key_id != wanted) {
                    continue;
                }
                if routed.is_none() {
                    report.unknown_group_calls += usage.calls;
                }
                if group.is_some() && routed.as_deref() != group {
                    continue;
                }
                rows.entry(if by_key { key_id } else { account })
                    .or_default()
                    .add_stats(&usage);
            }
        }
        report.rows = rows
            .into_iter()
            .map(|(id, usage)| ReportRow { id, usage })
            .collect();
        report
            .rows
            .sort_by(|a, b| b.usage.credits.total_cmp(&a.usage.credits));
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    #[test]
    fn complete_month_survives_rolling_retention_restart_and_reassignment() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let start = NaiveDate::from_ymd_opt(2024, 11, 1).unwrap();
        let end = NaiveDate::from_ymd_opt(2024, 11, 30).unwrap();
        let writer = UsageRecorder::with_retention(root.clone(), 31);
        for (i, date) in start.iter_days().take(47).enumerate() {
            let record = UsageRecord {
                ts: Local
                    .from_local_datetime(&date.and_hms_opt(12, 0, 0).unwrap())
                    .single()
                    .unwrap()
                    .to_rfc3339(),
                key_id: 9,
                credential_id: 2,
                model: "fixture".into(),
                input_tokens: 2,
                output_tokens: 3,
                cache_creation_tokens: 4,
                cache_read_tokens: 5,
                credits: 1.,
                duration_ms: 1,
                status: if i == 3 { "error" } else { "success" }.into(),
            };
            writer.record_grouped(&record, Some(if i < 10 { "a" } else { "b" }));
        }
        let report = writer.daily.query(start, end, false, None, None).unwrap();
        assert_eq!(report.rows[0].usage.credits, 30.0);
        drop(writer);
        let reopened = UsageRecorder::with_retention(root.clone(), 31);
        reopened.cleanup_old_logs();
        reopened.cleanup_old_logs();
        assert!(!reopened.daily.raw(start).exists());
        let daily = DailyReports::new(&root);
        let report = daily.query(start, end, true, None, None).unwrap();
        assert_eq!(report.covered_days.len(), 30);
        assert!(report.missing_days.is_empty());
        assert_eq!(report.rows[0].id, 9);
        assert_eq!(report.rows[0].usage.credits, 30.0);
        assert_eq!(report.rows[0].usage.errors, 1);
        assert_eq!(report.rows[0].usage.cache_read_tokens, 150);
        let old_group = daily.query(start, end, false, Some(9), Some("a")).unwrap();
        assert_eq!(old_group.rows[0].usage.calls, 10);
        let new_group = daily.query(start, end, false, Some(9), Some("b")).unwrap();
        assert_eq!(new_group.rows[0].usage.calls, 20);
        assert!(
            daily
                .query(start, end, true, Some(12), None)
                .unwrap()
                .rows
                .is_empty()
        );
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn legacy_or_broken_records_are_never_silently_reassigned_or_purged() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        fs::create_dir_all(&root).unwrap();
        let daily = DailyReports::new(&root);
        let day = NaiveDate::from_ymd_opt(2024, 11, 1).unwrap();
        fs::write(daily.raw(day),r#"{"ts":"2024-11-01T12:00:00Z","keyId":1,"credentialId":2,"model":"test","inputTokens":10,"outputTokens":3,"credits":4,"status":"success"}
{broken
"#).unwrap();
        let recorder = UsageRecorder::with_retention(root.clone(), 31);
        assert!(daily.archive(day, Some(&recorder)).is_err());
        assert!(daily.raw(day).exists());
        let report = daily
            .query(day, day.succ_opt().unwrap(), false, None, Some("a"))
            .unwrap();
        assert!(report.rows.is_empty());
        assert_eq!(report.unknown_group_calls, 1);
        assert_eq!(report.invalid_records, 1);
        assert_eq!(report.missing_days.len(), 1);
        assert_eq!(
            daily.query(day, day, false, None, None).unwrap().rows[0]
                .usage
                .credits,
            4.
        );
        fs::write(daily.raw(day), b" \n").unwrap();
        assert!(daily.archive(day, Some(&recorder)).is_err());
        let empty = daily.query(day, day, false, None, None).unwrap();
        assert_eq!(empty.missing_days, vec![day]);
        assert!(empty.covered_days.is_empty());
        fs::remove_dir_all(root).unwrap();
    }
}
