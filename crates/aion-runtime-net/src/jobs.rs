use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aion_ast::{JobNode, NodeKind, Program, PropValue, TaskNode};
use aion_ext::ExtRegistry;

use crate::eval::{eval_block_entry, EvalOutcome, RequestContext};
use crate::{RuntimeConfig, RuntimeNetError};

/// Parses a human-readable duration string (`"500ms"`, `"30s"`, `"15m"`, `"12h"`, `"1d"`).
pub fn parse_duration(raw: &str) -> Result<Duration, RuntimeNetError> {
    let s = raw.trim();
    if let Some(n) = s.strip_suffix("ms") {
        let v: u64 = n
            .parse()
            .map_err(|_| RuntimeNetError::Eval(format!("invalid duration `{raw}`")))?;
        return Ok(Duration::from_millis(v));
    }
    if let Some(n) = s.strip_suffix('s') {
        let v: u64 = n
            .parse()
            .map_err(|_| RuntimeNetError::Eval(format!("invalid duration `{raw}`")))?;
        return Ok(Duration::from_secs(v));
    }
    if let Some(n) = s.strip_suffix('m') {
        let v: u64 = n
            .parse()
            .map_err(|_| RuntimeNetError::Eval(format!("invalid duration `{raw}`")))?;
        return Ok(Duration::from_secs(v.saturating_mul(60)));
    }
    if let Some(n) = s.strip_suffix('h') {
        let v: u64 = n
            .parse()
            .map_err(|_| RuntimeNetError::Eval(format!("invalid duration `{raw}`")))?;
        return Ok(Duration::from_secs(v.saturating_mul(3600)));
    }
    if let Some(n) = s.strip_suffix('d') {
        let v: u64 = n
            .parse()
            .map_err(|_| RuntimeNetError::Eval(format!("invalid duration `{raw}`")))?;
        return Ok(Duration::from_secs(v.saturating_mul(86_400)));
    }
    Err(RuntimeNetError::Eval(format!("invalid duration `{raw}`")))
}

/// Evaluates whether a single 5-field cron expression (`min hour dom month dow`) matches a UTC timestamp.
pub fn cron_matches_utc(expr: &str, minute: u32, hour: u32, dom: u32, month: u32, dow: u32) -> bool {
    let parts: Vec<&str> = expr.split_whitespace().collect();
    let fields = if parts.len() == 6 {
        &parts[1..6]
    } else if parts.len() == 5 {
        &parts[0..5]
    } else {
        return false;
    };

    cron_field_matches(fields[0], minute)
        && cron_field_matches(fields[1], hour)
        && cron_field_matches(fields[2], dom)
        && cron_field_matches(fields[3], month)
        && cron_field_matches(fields[4], dow)
}

fn cron_field_matches(field: &str, value: u32) -> bool {
    for part in field.split(',') {
        let p = part.trim();
        if p == "*" {
            return true;
        }
        if let Some(step_str) = p.strip_prefix("*/") {
            if let Ok(step) = step_str.parse::<u32>() {
                if step > 0 && value % step == 0 {
                    return true;
                }
            }
            continue;
        }
        if let Some((range_part, step_part)) = p.split_once('/') {
            let Ok(step) = step_part.parse::<u32>() else {
                continue;
            };
            if step == 0 {
                continue;
            }
            if let Some((a, b)) = range_part.split_once('-') {
                if let (Ok(start), Ok(end)) = (a.parse::<u32>(), b.parse::<u32>()) {
                    if value >= start && value <= end && (value - start) % step == 0 {
                        return true;
                    }
                }
            }
            continue;
        }
        if let Some((a, b)) = p.split_once('-') {
            if let (Ok(start), Ok(end)) = (a.parse::<u32>(), b.parse::<u32>()) {
                if value >= start && value <= end {
                    return true;
                }
            }
            continue;
        }
        if let Ok(exact) = p.parse::<u32>() {
            if value == exact {
                return true;
            }
        }
    }
    false
}

/// Lists all `#TASK:CLI` flags declared in `program` as `(node_id, flag, desc)`.
pub fn list_cli_tasks(program: &Program) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for node in &program.nodes {
        if let NodeKind::Task(task) = &node.kind {
            if task.kind.eq_ignore_ascii_case("CLI") {
                let flag = task_prop_str(task, "flag").unwrap_or_default();
                let desc = task_prop_str(task, "desc").unwrap_or_default();
                if !flag.is_empty() {
                    out.push((node.id.as_str().to_string(), flag, desc));
                }
            }
        }
    }
    out
}

/// Finds and executes a `#TASK:CLI[flag:"..."]` node matching `flag`.
pub fn run_task_by_flag(
    program: &Program,
    registry: &ExtRegistry,
    config: &RuntimeConfig,
    flag: &str,
    cancel: Arc<AtomicBool>,
) -> Result<EvalOutcome, RuntimeNetError> {
    for node in &program.nodes {
        if let NodeKind::Task(task) = &node.kind {
            if task.kind.eq_ignore_ascii_case("CLI")
                && task_prop_str(task, "flag").as_deref() == Some(flag)
            {
                let mut ctx = RequestContext::default().with_cancel_flag(cancel);
                return eval_block_entry(program, registry, config, &task.body, &mut ctx);
            }
        }
    }
    Err(RuntimeNetError::Eval(format!(
        "no `#TASK:CLI` declared for flag `{flag}`"
    )))
}

/// Executes a specific `#JOB` node once (useful for deterministic headless testing and manual runs).
pub fn run_job_once(
    program: &Program,
    registry: &ExtRegistry,
    config: &RuntimeConfig,
    job_id: &str,
    cancel: Arc<AtomicBool>,
) -> Result<EvalOutcome, RuntimeNetError> {
    for node in &program.nodes {
        if node.id.as_str() == job_id {
            if let NodeKind::Job(job) = &node.kind {
                let mut ctx = RequestContext::default().with_cancel_flag(cancel);
                return eval_block_entry(program, registry, config, &job.body, &mut ctx);
            }
        }
    }
    Err(RuntimeNetError::Eval(format!(
        "no `#JOB` found with id `{job_id}`"
    )))
}

type JobCancelSlot = Arc<Mutex<Option<Arc<AtomicBool>>>>;
type JobCancelMap = Arc<HashMap<String, JobCancelSlot>>;

/// Spawns background tokio tasks for all `#JOB:EVERY` and `#JOB:CRON` nodes in `program`.
/// Stops cooperatively when `shutdown` is set to `true`.
pub fn spawn_job_scheduler(
    program: Arc<Program>,
    registry: Arc<ExtRegistry>,
    config: Arc<RuntimeConfig>,
    shutdown: Arc<AtomicBool>,
) -> Vec<tokio::task::JoinHandle<()>> {
    let mut slots_map: HashMap<String, JobCancelSlot> = HashMap::new();
    for node in &program.nodes {
        if matches!(&node.kind, NodeKind::Job(_)) {
            slots_map.insert(node.id.as_str().to_string(), Arc::new(Mutex::new(None)));
        }
    }
    let cancel_map: JobCancelMap = Arc::new(slots_map);

    let mut handles = Vec::new();
    for node in &program.nodes {
        let NodeKind::Job(job) = &node.kind else {
            continue;
        };
        let job_id = node.id.as_str().to_string();
        let kind = job.kind.to_ascii_uppercase();
        let overlap = job_prop_str(job, "overlap").unwrap_or_else(|| "skip".to_string());
        let schedule = job_prop_str(job, "schedule");
        let interval = job_prop_str(job, "interval");
        let cancel_targets = job_cancel_targets(job);
        let active_cancel = Arc::clone(cancel_map.get(&job_id).expect("job slot registered"));
        let all_cancels = Arc::clone(&cancel_map);

        let prog = Arc::clone(&program);
        let reg = Arc::clone(&registry);
        let cfg = Arc::clone(&config);
        let shut = Arc::clone(&shutdown);

        let handle = tokio::spawn(async move {
            let running = Arc::new(AtomicBool::new(false));

            if kind == "EVERY" {
                let Some(iv_str) = interval else { return };
                let Ok(dur) = parse_duration(&iv_str) else {
                    return;
                };
                let mut ticker = tokio::time::interval(dur);
                ticker.tick().await; // skip immediate tick at t=0
                while !shut.load(Ordering::Relaxed) {
                    ticker.tick().await;
                    if shut.load(Ordering::Relaxed) {
                        break;
                    }
                    trigger_job_run(
                        &job_id,
                        &overlap,
                        &cancel_targets,
                        &all_cancels,
                        &prog,
                        &reg,
                        &cfg,
                        &running,
                        &active_cancel,
                    );
                }
            } else if kind == "CRON" {
                let Some(cron_expr) = schedule else { return };
                let mut last_minute_bucket: Option<u64> = None;
                let mut ticker = tokio::time::interval(Duration::from_secs(15));
                while !shut.load(Ordering::Relaxed) {
                    ticker.tick().await;
                    if shut.load(Ordering::Relaxed) {
                        break;
                    }
                    let secs = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0);
                    let minute_bucket = secs / 60;
                    if last_minute_bucket == Some(minute_bucket) {
                        continue;
                    }
                    let (minute, hour, dom, month, dow) = unix_secs_to_utc_fields(secs);
                    if cron_matches_utc(&cron_expr, minute, hour, dom, month, dow) {
                        last_minute_bucket = Some(minute_bucket);
                        trigger_job_run(
                            &job_id,
                            &overlap,
                            &cancel_targets,
                            &all_cancels,
                            &prog,
                            &reg,
                            &cfg,
                            &running,
                            &active_cancel,
                        );
                    }
                }
            }
        });
        handles.push(handle);
    }
    handles
}

fn cancel_targets_now(cancel_map: &JobCancelMap, targets: &[String]) {
    for target in targets {
        if let Some(slot) = cancel_map.get(target) {
            if let Some(flag) = slot.lock().unwrap().as_ref() {
                flag.store(true, Ordering::SeqCst);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn trigger_job_run(
    job_id: &str,
    overlap: &str,
    cancel_targets: &[String],
    cancel_map: &JobCancelMap,
    program: &Arc<Program>,
    registry: &Arc<ExtRegistry>,
    config: &Arc<RuntimeConfig>,
    running: &Arc<AtomicBool>,
    active_cancel: &JobCancelSlot,
) {
    if running.load(Ordering::SeqCst) {
        match overlap {
            "skip" => return,
            "cancel_prev" => {
                if let Some(prev) = active_cancel.lock().unwrap().as_ref() {
                    prev.store(true, Ordering::SeqCst);
                }
            }
            _ => {}
        }
    }
    // Cooperatively cancel any other `#JOB`s listed in `cancels:...`
    cancel_targets_now(cancel_map, cancel_targets);

    let cancel = Arc::new(AtomicBool::new(false));
    *active_cancel.lock().unwrap() = Some(Arc::clone(&cancel));
    running.store(true, Ordering::SeqCst);

    let prog = Arc::clone(program);
    let reg = Arc::clone(registry);
    let cfg = Arc::clone(config);
    let run_flag = Arc::clone(running);
    let id = job_id.to_string();

    tokio::task::spawn_blocking(move || {
        let _ = run_job_once(&prog, &reg, &cfg, &id, cancel);
        run_flag.store(false, Ordering::SeqCst);
    });
}

pub fn job_cancel_targets(job: &JobNode) -> Vec<String> {
    job_prop_str(job, "cancels")
        .map(|raw| {
            raw.split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn job_prop_str(job: &JobNode, key: &str) -> Option<String> {
    job.props.iter().find(|p| p.key == key).and_then(|p| match &p.value {
        PropValue::Str(s) | PropValue::Ident(s) => Some(s.clone()),
        _ => None,
    })
}

fn task_prop_str(task: &TaskNode, key: &str) -> Option<String> {
    task.props.iter().find(|p| p.key == key).and_then(|p| match &p.value {
        PropValue::Str(s) | PropValue::Ident(s) => Some(s.clone()),
        _ => None,
    })
}

/// Converts UNIX epoch seconds to UTC `(minute, hour, day_of_month, month, day_of_week 0=Sun..6=Sat)`.
fn unix_secs_to_utc_fields(secs: u64) -> (u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = (rem / 3600) as u32;
    let minute = ((rem % 3600) / 60) as u32;
    // 1970-01-01 was Thursday (4)
    let dow = ((days + 4).rem_euclid(7)) as u32;
    // Howard Hinnant's civil_from_days algorithm
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let dom = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (minute, hour, dom, month, dow)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_durations_and_matches_cron_expressions() {
        assert_eq!(parse_duration("500ms").unwrap(), Duration::from_millis(500));
        assert_eq!(parse_duration("12h").unwrap(), Duration::from_secs(43_200));
        assert_eq!(parse_duration("1d").unwrap(), Duration::from_secs(86_400));
        assert!(parse_duration("invalid").is_err());

        // "30 12 */2 * *" -> minute 30, hour 12, even day of month
        assert!(cron_matches_utc("30 12 */2 * *", 30, 12, 14, 5, 2));
        assert!(!cron_matches_utc("30 12 */2 * *", 31, 12, 14, 5, 2));
        assert!(!cron_matches_utc("30 12 */2 * *", 30, 12, 15, 5, 3));
    }

    #[test]
    fn cancels_other_jobs_cooperatively() {
        let flag_inv = Arc::new(AtomicBool::new(false));
        let flag_other = Arc::new(AtomicBool::new(false));
        let mut map = HashMap::new();
        map.insert("#JOB_inv".to_string(), Arc::new(Mutex::new(Some(Arc::clone(&flag_inv)))));
        map.insert("#JOB_other".to_string(), Arc::new(Mutex::new(Some(Arc::clone(&flag_other)))));
        let cancel_map: JobCancelMap = Arc::new(map);

        cancel_targets_now(&cancel_map, &["#JOB_inv".to_string()]);
        assert!(flag_inv.load(Ordering::SeqCst));
        assert!(!flag_other.load(Ordering::SeqCst));
    }
}
