use crate::error::{Error, Result};

/// What a [`crate::Decoder`] stays within when no limit is set.
pub(crate) const DEFAULT_MAX_MEMORY: u64 = 64 << 20;

/// Segments each of several threads takes from a batch: starting the threads costs about
/// as much as a segment, and a batch waits for its slowest thread.
const BATCH_PER_THREAD: usize = 4;

/// The segments of a batch: as many as `max_memory` holds beside `base_memory`, at least
/// one, at most `BATCH_PER_THREAD` for each of several threads. One thread takes one.
pub(crate) fn segments_in_flight(
    max_memory: Option<u64>,
    threads: usize,
    base_memory: u64,
    segment_memory: u64,
) -> usize {
    let max_segments = if threads > 1 {
        threads * BATCH_PER_THREAD
    } else {
        1
    };
    let Some(max_memory) = max_memory else {
        return max_segments;
    };
    let affordable = max_memory.saturating_sub(base_memory) / segment_memory;
    usize::try_from(affordable)
        .unwrap_or(usize::MAX)
        .clamp(1, max_segments)
}

pub(crate) fn try_zeroed(len: usize) -> Result<Vec<u8>> {
    let mut buffer = try_with_capacity(len)?;
    buffer.resize(len, 0);
    Ok(buffer)
}

pub(crate) fn try_with_capacity<T>(capacity: usize) -> Result<Vec<T>> {
    let mut buffer = Vec::new();
    buffer
        .try_reserve_exact(capacity)
        .map_err(|_| Error::MemoryLimit("out of memory"))?;
    Ok(buffer)
}

#[cfg(test)]
mod tests {
    use super::{BATCH_PER_THREAD, segments_in_flight};
    use pretty_assertions::assert_eq;

    #[test]
    fn segments_in_flight_follow_the_memory() {
        let (base_memory, segment_memory) = (8, 4);
        let in_flight =
            |max_memory: u64| segments_in_flight(Some(max_memory), 4, base_memory, segment_memory);
        let max_segments = 4 * BATCH_PER_THREAD;
        assert_eq!(
            segments_in_flight(None, 4, base_memory, segment_memory),
            max_segments
        );
        assert_eq!(in_flight(0), 1);
        assert_eq!(in_flight(base_memory + segment_memory), 1);
        assert_eq!(in_flight(base_memory + 3 * segment_memory), 3);
        assert_eq!(in_flight(u64::MAX), max_segments);
        assert_eq!(segments_in_flight(None, 1, base_memory, segment_memory), 1);
    }
}
