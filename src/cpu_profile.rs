//! Opt-in wall-clock probes. No ECS resource access or shared sampling lock.
//! Enable with PBC_CPU_PROFILE=1; each thread reports batches of 300 calls.
use std::{cell::RefCell, collections::HashMap, sync::OnceLock, time::Instant};

const BATCH: usize = 300;
thread_local! {
    static SAMPLES: RefCell<HashMap<&'static str, Vec<f64>>> = RefCell::new(HashMap::new());
}

pub fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var("PBC_CPU_PROFILE").is_ok_and(|v| v == "1"))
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
        eprintln!("[cpu-profile] thread={:?} scope={} calls={} avg={:.3} p95={:.3} p99={:.3} max={:.3} ms",
            std::thread::current().id(), name, BATCH, avg, p95, p99, max);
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
