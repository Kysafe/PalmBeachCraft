//! Opt-in wall-clock probes. No ECS resource access or shared sampling lock.
//! Enable with PBC_CPU_PROFILE=1; each thread reports batches of 300 calls.
use std::{cell::RefCell, collections::HashMap, sync::OnceLock, time::Instant};

const BATCH: usize = 300;
thread_local! {
    static SAMPLES: RefCell<HashMap<&'static str, Vec<f64>>> = RefCell::new(HashMap::new());
}

pub fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var("PBC_CPU_PROFILE").is_ok_and(|v| v == "1")
            || std::env::args().any(|arg| arg == "--profile-cpu")
    })
}

pub struct Span {
    name: &'static str,
    start: Option<Instant>,
}

pub fn span(name: &'static str) -> Span {
    Span {
        name,
        start: enabled().then(Instant::now),
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        if let Some(start) = self.start {
            record(self.name, start.elapsed().as_secs_f64() * 1000.0);
        }
    }
}

pub fn record(name: &'static str, ms: f64) {
    if !enabled() {
        return;
    }
    let batch = SAMPLES.with(|samples| {
        let mut samples = samples.borrow_mut();
        let values = samples
            .entry(name)
            .or_insert_with(|| Vec::with_capacity(BATCH));
        values.push(ms);
        if values.len() < BATCH {
            return None;
        }
        Some(std::mem::replace(values, Vec::with_capacity(BATCH)))
    });
    if let Some(mut values) = batch {
        let (avg, p95, p99, max) = summarize(&mut values);
        write_line(&format!("[cpu-profile] thread={:?} scope={} calls={} avg={:.3} p95={:.3} p99={:.3} max={:.3} ms",
            std::thread::current().id(), name, BATCH, avg, p95, p99, max));
    }
}

/// Automatically persist diagnostic batches; no shell redirection required.
/// This is not a capture of all Bevy/application stderr output.
pub fn write_line(line: &str) {
    use std::io::Write;
    use std::sync::Mutex;
    static LOG: OnceLock<Option<Mutex<std::fs::File>>> = OnceLock::new();
    if !enabled() {
        return;
    }
    let file = LOG.get_or_init(|| {
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let name = format!("chunk-apply-{timestamp}-{}.log", std::process::id());
        let primary = std::env::current_dir()
            .unwrap_or_default()
            .join("debug_reports");
        for directory in [primary, std::env::temp_dir().join("PalmBeachCraft-debug")] {
            let path = directory.join(&name);
            let result = std::fs::create_dir_all(&directory).and_then(|()| {
                std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&path)
            });
            match result {
                Ok(file) => {
                    eprintln!("Diagnostic log: {}", path.display());
                    return Some(Mutex::new(file));
                }
                Err(error) => eprintln!("Cannot create diagnostic log {}: {error}", path.display()),
            }
        }
        None
    });
    eprintln!("{line}");
    if let Some(file) = file {
        if let Ok(mut file) = file.lock() {
            if let Err(error) = writeln!(file, "{line}") {
                eprintln!("Diagnostic log write failed: {error}");
            }
        }
    }
}

fn summarize(values: &mut [f64]) -> (f64, f64, f64, f64) {
    if values.is_empty() {
        return (0.0, 0.0, 0.0, 0.0);
    }
    values.sort_by(f64::total_cmp);
    let percentile = |p: f64| values[((values.len() - 1) as f64 * p).ceil() as usize];
    (
        values.iter().sum::<f64>() / values.len() as f64,
        percentile(0.95),
        percentile(0.99),
        values[values.len() - 1],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn summaries_cover_empty_single_and_outlier_batches() {
        assert_eq!(summarize(&mut []), (0.0, 0.0, 0.0, 0.0));
        assert_eq!(summarize(&mut [2.0]), (2.0, 2.0, 2.0, 2.0));
        let mut values = vec![1.0; 300];
        values[0] = 301.0;
        assert_eq!(summarize(&mut values), (2.0, 1.0, 1.0, 301.0));
    }
}
