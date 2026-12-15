//! A single pass, with a decode check before writing each segment.

use crate::error::{Error, Result};
use crate::format::{HEADER, Trailer, write_segment};
use crate::memory::segments_in_flight;
use crate::parallel::{parallel_map, thread_count};
use crate::segment::{Segment, SegmentReader};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};

#[derive(Debug, Clone)]
pub struct Encoder {
    threads: usize,
    max_memory: Option<u64>,
}

impl Default for Encoder {
    fn default() -> Self {
        Self {
            threads: thread_count(0),
            max_memory: None,
        }
    }
}

impl Encoder {
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn max_threads(mut self, max_threads: u8) -> Self {
        self.threads = thread_count(max_threads);
        self
    }

    /// Approximate, at least one segment.
    #[must_use]
    pub fn max_memory(mut self, max_memory: u64) -> Self {
        self.max_memory = Some(max_memory);
        self
    }

    /// Encodes any byte string.
    ///
    /// # Errors
    /// Reports I/O failures, size or time overflow and segment self-check failures.
    pub fn encode(&self, input: impl Read, mut output: impl Write) -> Result<()> {
        output.write_all(HEADER)?;
        let mut segments = SegmentReader::new(input);
        let mut size = 0u64;
        let mut duration_ms = 0u64;
        let mut crc32 = crc32fast::Hasher::new();
        let mut sha256 = Sha256::new();
        let count = segments_in_flight(self.max_memory, self.threads);
        loop {
            let mut batch = Vec::new();
            while batch.len() < count
                && let Some(segment) = segments.next_segment()?
            {
                size = size
                    .checked_add(segment.raw().len() as u64)
                    .ok_or(Error::DemoTooLarge)?;
                duration_ms = duration_ms
                    .checked_add(u64::from(segment.duration_ms()))
                    .ok_or(Error::DemoTooLarge)?;
                crc32.update(segment.raw());
                sha256.update(segment.raw());
                batch.push(segment);
            }
            if batch.is_empty() {
                break;
            }
            for result in parallel_map(batch, Segment::encode) {
                let mut bytes = Vec::new();
                write_segment(&mut bytes, &result?);
                output.write_all(&bytes)?;
            }
        }
        let trailer = Trailer::new(
            size,
            duration_ms,
            crc32.finalize(),
            sha256.finalize().into(),
        );
        output.write_all(&trailer.bytes())?;
        Ok(output.flush()?)
    }
}

#[cfg(any(test, feature = "fuzz"))]
pub(crate) fn encode(demo: &[u8], max_threads: u8) -> Result<Vec<u8>> {
    let mut file = Vec::new();
    Encoder::new()
        .max_threads(max_threads)
        .encode(demo, &mut file)?;
    Ok(file)
}
