//! Decoding: the container reader, segment by segment, and the checks over the demo.

use crate::error::{Error, Result, corrupt};
use crate::format::{
    HEADER_SIZE, LEN_FIELD_SIZE, MAX_RAW_LEN, SEGMENT_FIELDS_SIZE, TRAILER_SIZE, check_end,
    check_header, parse_segment_header, parse_trailer, read_up_to,
};
use crate::parallel::{parallel_map, thread_count};
use crate::segment;
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::io::{self, Read};

/// Decodes without output and checks the claims against the demo too: the trailer's
/// SHA-256 and the duration (FORMAT.md 2). `max_threads` 0 is all logical cores.
///
/// # Errors
///
/// As [`Decoder`], and [`Error::Corrupt`] when the SHA-256 or the duration is wrong.
pub fn verify(input: impl Read, max_threads: u8) -> Result<()> {
    Decoder::new(input)?.max_threads(max_threads).verify()
}

/// A file in memory to a demo in memory, of at most 64 MiB. `max_threads` 0 is all
/// logical cores.
#[cfg(any(test, feature = "fuzz"))]
pub(crate) fn decode(file: &[u8], max_threads: u8) -> Result<Vec<u8>> {
    const MAX_DEMO_SIZE: usize = 64 << 20;
    let mut decoder = Decoder::new(file)?.max_threads(max_threads);
    let mut demo = Vec::new();
    while let Some(segment) = decoder.next_segment()? {
        if demo.len() + segment.len() > MAX_DEMO_SIZE {
            return Err(Error::MemoryLimit("demo size"));
        }
        demo.extend_from_slice(&segment);
    }
    Ok(demo)
}

/// Each segment's CRC-32 is checked before its bytes are read. The first error is sticky,
/// except the input's [`io::ErrorKind::WouldBlock`].
#[derive(Debug)]
pub struct Decoder<R: Read> {
    input: R,
    partial_block: Vec<u8>,
    current: Vec<u8>,
    /// Into `current`.
    position: usize,
    ready: VecDeque<Vec<u8>>,
    is_done: bool,
    failure: Option<Error>,
    threads: usize,
    demo_crc32: crc32fast::Hasher,
    /// Only to verify.
    demo_sha256: Option<Sha256>,
    /// The sum of the segments' claims.
    duration_ms: u64,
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
            partial_block: Vec::new(),
            current: Vec::new(),
            position: 0,
            ready: VecDeque::new(),
            is_done: false,
            failure: None,
            threads: thread_count(0),
            demo_crc32: crc32fast::Hasher::new(),
            demo_sha256: None,
            duration_ms: 0,
        })
    }

    /// Threads that decode segments, a segment each; capped at the logical cores, 0, the
    /// default, is all of them.
    #[must_use]
    pub fn max_threads(mut self, max_threads: u8) -> Self {
        self.threads = thread_count(max_threads);
        self
    }

    fn verify(mut self) -> Result<()> {
        self.demo_sha256 = Some(Sha256::new());
        let duration_ms = segment::duration_ms(&mut self)?;

        if duration_ms != self.duration_ms {
            return corrupt("duration");
        }
        Ok(())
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
        let mut batch = Vec::new();
        while batch.len() < self.threads {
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
                    self.demo_crc32.update(&raw);
                    if let Some(sha256) = &mut self.demo_sha256 {
                        sha256.update(&raw);
                    }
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
                if self.demo_crc32.clone().finalize() != trailer.crc32 {
                    return corrupt("demo checksum");
                }
                check_end(&mut self.input)?;
                if let Some(sha256) = self.demo_sha256.take()
                    && sha256.finalize()[..] != trailer.sha256[..]
                {
                    return corrupt("trailer SHA-256");
                }
                self.is_done = true;
            }
            return Ok(None);
        }
        if u64::from(len) > MAX_RAW_LEN {
            return corrupt("segment size");
        }
        self.fill(LEN_FIELD_SIZE + SEGMENT_FIELDS_SIZE + len as usize)?;
        self.partial_block.drain(..LEN_FIELD_SIZE);

        let fields = &self.partial_block[..SEGMENT_FIELDS_SIZE];
        let duration_ms = parse_segment_header(len as usize, fields)?.duration_ms();
        self.duration_ms += u64::from(duration_ms);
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
