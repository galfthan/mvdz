use crate::error::Result;
use std::num::NonZeroUsize;
use std::sync::{Mutex, PoisonError};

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

    let helper_count = items.len() - 1;
    let queue = Mutex::new(items.into_iter().enumerate());
    let work = || {
        let mut results = Vec::new();
        loop {
            let next = queue.lock().unwrap_or_else(PoisonError::into_inner).next();
            let Some((index, item)) = next else {
                return results;
            };
            results.push((index, job(item)));
        }
    };

    // A helper the system refuses leaves its items to the others.
    let mut results = std::thread::scope(|scope| {
        let helpers: Vec<_> = (0..helper_count)
            .filter_map(|_| std::thread::Builder::new().spawn_scoped(scope, work).ok())
            .collect();
        let mut results = work();
        for helper in helpers {
            results.extend(
                helper
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
            );
        }
        results
    });

    results.sort_unstable_by_key(|(index, _)| *index);
    results.into_iter().map(|(_, result)| result).collect()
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
