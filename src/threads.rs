use std::num::NonZeroUsize;

/// Upper bound for the default number of threads used while building a model.
pub const MAX_DEFAULT_THREADS: usize = 8;

/// The default number of threads: 80% of the available threads (rounded
/// down), capped at [`MAX_DEFAULT_THREADS`] and at least one.
pub fn default_thread_count() -> usize {
    let available = std::thread::available_parallelism().map_or(1, NonZeroUsize::get);
    thread_count_for(available)
}

fn thread_count_for(available: usize) -> usize {
    (available.saturating_mul(4) / 5).clamp(1, MAX_DEFAULT_THREADS)
}

#[cfg(test)]
mod tests {
    use super::thread_count_for;

    #[test]
    fn default_is_eighty_percent_capped_at_eight() {
        assert_eq!(thread_count_for(1), 1);
        assert_eq!(thread_count_for(2), 1);
        assert_eq!(thread_count_for(4), 3);
        assert_eq!(thread_count_for(8), 6);
        assert_eq!(thread_count_for(10), 8);
        assert_eq!(thread_count_for(128), 8);
    }
}
