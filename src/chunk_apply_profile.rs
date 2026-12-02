//! Bounded, opt-in aggregation owned by the streaming system (not per thread).
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

#[derive(Default)]
struct Samples {
    count: u64,
    total_ms: f64,
    max_ms: f64,
}
impl Samples {
    fn add(&mut self, ms: f64) {
        self.count += 1;
        self.total_ms += ms;
        self.max_ms = self.max_ms.max(ms);
    }
}

#[derive(Default)]
pub struct ApplyProfile {
    since: Option<Instant>,
    times: BTreeMap<&'static str, Samples>,
    counts: BTreeMap<&'static str, u64>,
}

pub fn start() -> Option<Instant> {
    crate::cpu_profile::enabled().then(Instant::now)
}

impl ApplyProfile {
    pub fn elapsed(&mut self, label: &'static str, start: Option<Instant>) {
        if let Some(start) = start {
            self.times
                .entry(label)
                .or_default()
                .add(start.elapsed().as_secs_f64() * 1000.0);
        }
    }
    pub fn count(&mut self, label: &'static str, amount: usize) {
        if crate::cpu_profile::enabled() {
            *self.counts.entry(label).or_default() += amount as u64;
        }
    }
    pub fn report(
        &mut self,
        generated_ready: usize,
        rebuild_ready: usize,
        limit: usize,
        budget: Duration,
    ) {
        if !crate::cpu_profile::enabled() {
            return;
        }
        let now = Instant::now();
        let since = self.since.get_or_insert(now);
        if now.duration_since(*since) < Duration::from_secs(1) {
            return;
        }
        let seconds = now.duration_since(*since).as_secs_f64();
        *since = now;
        let mut line = format!("[chunk-apply] window_s={seconds:.2} ready_generated={generated_ready} ready_rebuild={rebuild_ready} cap_per_queue={limit} budget_ms={:.2}", budget.as_secs_f64()*1000.0);
        for (name, count) in std::mem::take(&mut self.counts) {
            line.push_str(&format!(" {name}={count}"));
        }
        for (name, sample) in std::mem::take(&mut self.times) {
            line.push_str(&format!(
                " {name}[n={},avg_ms={:.3},max_ms={:.3}]",
                sample.count,
                sample.total_ms / sample.count as f64,
                sample.max_ms
            ));
        }
        crate::cpu_profile::write_line(&line);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn aggregate_tracks_cost_and_spikes_without_retaining_samples() {
        let mut s = Samples::default();
        for ms in [1.0, 2.0, 90.0] {
            s.add(ms);
        }
        assert_eq!(s.count, 3);
        assert_eq!(s.total_ms / s.count as f64, 31.0);
        assert_eq!(s.max_ms, 90.0);
    }
}
