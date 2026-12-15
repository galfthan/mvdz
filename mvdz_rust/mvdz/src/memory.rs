use crate::error::{Error, Result};

pub(crate) const DEFAULT_MAX_MEMORY: u64 = 64 << 20;

/// One segment per worker. The setting is an estimate, the format bounds
/// memory independently of it.
pub(crate) fn segments_in_flight(max_memory: Option<u64>, threads: usize) -> usize {
    const SEGMENT_MEMORY: u64 = 8 << 20;
    let affordable = max_memory.unwrap_or(u64::MAX) / SEGMENT_MEMORY;
    usize::try_from(affordable)
        .unwrap_or(usize::MAX)
        .clamp(1, threads)
}

pub(crate) fn try_zeroed(len: usize) -> Result<Vec<u8>> {
    let mut buffer = Vec::new();
    buffer
        .try_reserve_exact(len)
        .map_err(|_| Error::MemoryLimit("out of memory"))?;
    buffer.resize(len, 0);
    Ok(buffer)
}

#[cfg(test)]
mod tests {
    use super::segments_in_flight;
    use pretty_assertions::assert_eq;

    #[test]
    fn segments_in_flight_follow_the_memory() {
        assert_eq!(segments_in_flight(None, 4), 4);
        assert_eq!(segments_in_flight(Some(0), 4), 1);
        assert_eq!(segments_in_flight(Some(24 << 20), 4), 3);
        assert_eq!(segments_in_flight(Some(u64::MAX), 4), 4);
        assert_eq!(segments_in_flight(None, 1), 1);
    }
}
