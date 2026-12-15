use crate::error::Result;
use std::num::NonZeroUsize;

const HAS_THREADS: bool = !cfg!(target_family = "wasm");

pub(crate) fn thread_count(max_threads: u8) -> usize {
    let available = if HAS_THREADS {
        std::thread::available_parallelism().map_or(1, NonZeroUsize::get)
    } else {
        1
    };
    match max_threads {
        0 => available,
        max_threads => usize::from(max_threads).min(available),
    }
}

/// Results in item order.
pub(crate) fn parallel_map<I: Send, T: Send>(
    items: Vec<I>,
    job: impl Fn(I) -> Result<T> + Sync,
) -> Vec<Result<T>> {
    if items.len() <= 1 || !HAS_THREADS {
        return items.into_iter().map(job).collect();
    }
    std::thread::scope(|scope| {
        let job = &job;
        let workers: Vec<_> = items
            .into_iter()
            .map(|item| std::thread::Builder::new().spawn_scoped(scope, move || job(item)))
            .collect();
        workers
            .into_iter()
            .map(|worker| {
                worker?
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    })
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;
    #[test]
    fn thread_count_is_capped_at_the_cores() {
        let cores = super::thread_count(0);
        assert!(cores >= 1);
        assert_eq!(super::thread_count(1), 1);
        assert_eq!(super::thread_count(u8::MAX), cores.min(255));
    }

    #[test]
    fn parallel_map_order() {
        let doubled = super::parallel_map(vec![0, 1, 2, 3], |index| Ok(index * 2));
        assert_eq!(
            doubled,
            (0..4).map(|index| Ok(index * 2)).collect::<Vec<_>>()
        );
    }
}
