//! CPU worker sizing and backpressure, independent of Bevy for cheap unit tests.
//! Worker count is not a target utilization: idle workers sleep, leaving CPU
//! time for ECS/rendering. Never create nested pools for individual chunks.

pub const MAX_WORKERS: usize = 32;

pub fn worker_count(requested: u8, available: usize) -> usize {
    let available = available.max(1);
    if requested != 0 {
        usize::from(requested).min(available).clamp(1, MAX_WORKERS)
    } else {
        // Reserve headroom for the game and render threads, including on SMT
        // machines (available_parallelism reports logical CPUs, not cores).
        available.saturating_sub(2).clamp(1, MAX_WORKERS)
    }
}

pub fn pending_limit(workers: usize, configured: usize) -> usize {
    // One running and one queued job per worker hides variation in chunk cost.
    configured.max(workers.saturating_mul(2))
}

pub fn dispatch_batch(workers: usize, free_slots: usize) -> usize {
    workers.clamp(1, MAX_WORKERS).min(free_slots)
}

/// A fixed upper bound prevents a completion burst from monopolizing Update.
/// Draining twice the worker count keeps up with ordinary job completions.
pub fn result_batch(workers: usize) -> usize {
    workers.clamp(1, MAX_WORKERS) * 2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_reserves_headroom_without_oversubscribing_small_cpus() {
        for (available, expected) in [(0, 1), (1, 1), (2, 1), (4, 2), (8, 6), (16, 14), (64, 32)] {
            assert_eq!(worker_count(0, available), expected);
        }
    }

    #[test]
    fn manual_choice_is_bounded_by_cpu_and_safety_limit() {
        assert_eq!(worker_count(8, 4), 4);
        assert_eq!(worker_count(4, 16), 4);
        assert_eq!(worker_count(255, 256), MAX_WORKERS);
    }

    #[test]
    fn completion_bursts_are_bounded() {
        assert_eq!(result_batch(0), 2);
        assert_eq!(result_batch(6), 12);
        assert_eq!(result_batch(usize::MAX), MAX_WORKERS * 2);
    }

    #[test]
    fn queue_feeds_workers_but_batches_respect_capacity() {
        assert_eq!(pending_limit(14, 6), 28);
        assert_eq!(pending_limit(2, 10), 10);
        assert_eq!(dispatch_batch(14, 28), 14);
        assert_eq!(dispatch_batch(14, 3), 3);
        assert_eq!(dispatch_batch(14, 0), 0);
        assert_eq!(dispatch_batch(256, 256), MAX_WORKERS);
    }
}
