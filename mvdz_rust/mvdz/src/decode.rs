//! Decoding: the container reader, segment by segment, and the checks over the demo.

use crate::error::{Error, Result, corrupt};
use crate::format::{
    HEADER_SIZE, LEN_FIELD_SIZE, SEGMENT_FIELDS_SIZE, TRAILER_SIZE, check_coded_len, check_header,
    parse_trailer,
};
use crate::memory::{DEFAULT_MAX_MEMORY, segments_in_flight};
use crate::parallel::{parallel_map, thread_count};
use crate::segment;
use std::collections::VecDeque;
use std::io::{self, Read};

/// A file in memory to a demo in memory, of at most 64 MiB. `max_threads` 0 is all
/// logical cores.
#[cfg(any(test, feature = "fuzz"))]
pub(crate) fn decode(file: &[u8], max_threads: u8) -> Result<Vec<u8>> {
    decode_with_max_memory(file, max_threads, DEFAULT_MAX_MEMORY)
}

/// Each segment's CRC-32 is checked before its bytes are read. The first error is sticky,
/// except the input's [`io::ErrorKind::WouldBlock`].
#[derive(Debug)]
pub struct Decoder<R: Read> {
    input: R,
    raw_total: u64,
    partial_block: Vec<u8>,
    current: Vec<u8>,
    /// Into `current`.
    position: usize,
    ready: VecDeque<Vec<u8>>,
    is_done: bool,
    failure: Option<Error>,
    threads: usize,
    max_memory: u64,
    demo_crc32: crc32fast::Hasher,
}

impl<R: Read> Decoder<R> {
    /// Reads the header only; the segments are read by [`Read::read`].
    ///
    /// # Errors
    ///
    /// [`Error::Io`] when reading fails, [`Error::NotMvdz`] or [`Error::UnsupportedVersion`] for
    /// another file type or version, [`Error::Corrupt`] for a truncated header.
    pub fn new(mut input: R) -> Result<Self> {
        let mut header = [0u8; HEADER_SIZE];
        let filled = read_up_to(&mut input, &mut header)?;
        check_header(&header[..filled])?;
        Ok(Self {
            input,
            raw_total: 0,
            partial_block: Vec::new(),
            current: Vec::new(),
            position: 0,
            ready: VecDeque::new(),
            is_done: false,
            failure: None,
            threads: thread_count(0),
            max_memory: DEFAULT_MAX_MEMORY,
            demo_crc32: crc32fast::Hasher::new(),
        })
    }

    /// Threads that decode segments; capped at the logical cores, 0, the default, is all of them.
    #[must_use]
    pub fn max_threads(mut self, max_threads: u8) -> Self {
        self.threads = thread_count(max_threads);
        self
    }

    /// Approximate memory in bytes. Default 64 MiB, at least one active segment.
    #[must_use]
    pub fn max_memory(mut self, max_memory: u64) -> Self {
        self.max_memory = max_memory;
        self
    }

    pub(crate) fn read_demo(&mut self, buffer: &mut [u8]) -> Result<usize> {
        if self.position == self.current.len() {
            self.current = self.next_segment()?.unwrap_or_default();
            self.position = 0;
        }
        let unread = &self.current[self.position..];
        let len = buffer.len().min(unread.len());
        buffer[..len].copy_from_slice(&unread[..len]);
        self.position += len;
        Ok(len)
    }

    /// `None` at the end of the demo. The first error is sticky.
    pub(crate) fn next_segment(&mut self) -> Result<Option<Vec<u8>>> {
        while self.ready.is_empty() {
            if let Some(error) = self.failure {
                return Err(error);
            }
            if self.is_done {
                return Ok(None);
            }
            self.decode_batch()?;
        }
        Ok(self.ready.pop_front())
    }

    fn decode_batch(&mut self) -> Result<()> {
        let count = segments_in_flight(Some(self.max_memory), self.threads);
        let mut batch = Vec::new();
        while batch.len() < count {
            match self.read_block(batch.is_empty()) {
                Ok(Some(body)) => batch.push(body),
                Err(WOULD_BLOCK) if batch.is_empty() => return Err(WOULD_BLOCK),
                Ok(None) | Err(WOULD_BLOCK) => break,
                Err(error) => {
                    self.failure = Some(error);
                    break;
                }
            }
        }
        for result in parallel_map(batch, |body| segment::decode(&body)) {
            match result {
                Ok(raw) => {
                    let Some(total) = self.raw_total.checked_add(raw.len() as u64) else {
                        self.failure = Some(Error::Corrupt("demo size"));
                        break;
                    };
                    self.raw_total = total;
                    self.demo_crc32.update(&raw);
                    self.ready.push_back(raw);
                }
                Err(error) => {
                    self.failure = Some(error);
                    break;
                }
            }
        }
        Ok(())
    }

    fn read_block(&mut self, can_finish: bool) -> Result<Option<Vec<u8>>> {
        self.fill(LEN_FIELD_SIZE)?;
        let len = crate::fields::read_u32(&mut self.partial_block.as_slice())
            .ok_or(Error::Corrupt("segment length"))?;
        if len == 0 {
            if can_finish {
                self.fill(TRAILER_SIZE)?;
                let trailer = parse_trailer(&self.partial_block)?;
                if trailer.size() != self.raw_total
                    || self.demo_crc32.clone().finalize() != trailer.crc32()
                {
                    return corrupt("demo size or checksum");
                }
                if read_up_to(&mut self.input, &mut [0])? != 0 {
                    return corrupt("trailing bytes");
                }
                self.is_done = true;
            }
            return Ok(None);
        }
        check_coded_len(u64::from(len))?;
        self.fill(LEN_FIELD_SIZE + SEGMENT_FIELDS_SIZE + len as usize)?;
        self.partial_block.drain(..LEN_FIELD_SIZE);
        Ok(Some(std::mem::take(&mut self.partial_block)))
    }

    fn fill(&mut self, len: usize) -> Result<()> {
        let missing = len.saturating_sub(self.partial_block.len());
        (&mut self.input)
            .take(missing as u64)
            .read_to_end(&mut self.partial_block)?;
        if self.partial_block.len() < len {
            return corrupt("incomplete file");
        }
        Ok(())
    }
}

impl<R: Read> Read for Decoder<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        Ok(self.read_demo(buf)?)
    }
}

const WOULD_BLOCK: Error = Error::Io(io::ErrorKind::WouldBlock);

/// Fills `buffer` until it is full or the input ends; returns the count.
fn read_up_to(input: &mut impl Read, buffer: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match input.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read.min(buffer.len() - filled),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(filled)
}

#[cfg(any(test, feature = "fuzz"))]
pub(crate) fn decode_with_max_memory(
    file: &[u8],
    max_threads: u8,
    max_memory: u64,
) -> Result<Vec<u8>> {
    let mut decoder = Decoder::new(file)?
        .max_threads(max_threads)
        .max_memory(max_memory);
    let mut demo = Vec::new();
    while let Some(segment) = decoder.next_segment()? {
        // the bytes decoded, not the trailer's size: a lying trailer allocates nothing
        if (demo.len() + segment.len()) as u64 > max_memory {
            return Err(Error::MemoryLimit("demo size"));
        }
        demo.try_reserve(segment.len())
            .map_err(|_| Error::MemoryLimit("out of memory"))?;
        demo.extend_from_slice(&segment);
    }
    Ok(demo)
}
