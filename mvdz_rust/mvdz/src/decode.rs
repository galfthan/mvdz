//! Decoding: the container reader, segment by segment, and the checks over the demo.

use crate::error::{Error, Result, corrupt};
use crate::format::{
    HEADER_SIZE, LEN_FIELD_SIZE, SEGMENT_FIELDS_SIZE, TRAILER_SIZE, check_coded_len, check_header,
    parse_trailer,
};
use crate::parallel::{parallel_map, thread_count};
use crate::segment;
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::io::{self, Read};

/// Decodes without output and checks the trailer's claims too (FORMAT.md 8).
///
/// Beyond what [`Decoder`] checks: the duration against the sum of the segment durations
/// and the SHA-256 against the demo. `max_threads` 0 is all logical cores.
///
/// # Errors
///
/// As [`Decoder`], and [`Error::Corrupt`] when a claim is wrong.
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
        // the bytes decoded, not the trailer's size: a lying trailer allocates nothing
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
    raw_total: u64,
    partial_block: Vec<u8>,
    current: Vec<u8>,
    /// Into `current`.
    position: usize,
    ready: VecDeque<Vec<u8>>,
    is_done: bool,
    failure: Option<Error>,
    threads: usize,
    demo_crc32: crc32fast::Hasher,
    duration_ms_total: u64,
    /// Only to verify.
    demo_sha256: Option<Sha256>,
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
            demo_crc32: crc32fast::Hasher::new(),
            duration_ms_total: 0,
            demo_sha256: None,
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
        while self.next_segment()?.is_some() {}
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
                    // a demo is shorter than 2^61 bytes, FORMAT.md 1
                    self.raw_total += raw.len() as u64;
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
                if trailer.size() != self.raw_total
                    || self.demo_crc32.clone().finalize() != trailer.crc32()
                {
                    return corrupt("demo size or checksum");
                }
                if read_up_to(&mut self.input, &mut [0])? != 0 {
                    return corrupt("trailing bytes");
                }
                if let Some(sha256) = self.demo_sha256.take() {
                    if trailer.duration().as_millis() != u128::from(self.duration_ms_total) {
                        return corrupt("trailer duration");
                    }
                    if sha256.finalize()[..] != trailer.sha256()[..] {
                        return corrupt("trailer SHA-256");
                    }
                }
                self.is_done = true;
            }
            return Ok(None);
        }
        check_coded_len(u64::from(len))?;
        self.fill(LEN_FIELD_SIZE + SEGMENT_FIELDS_SIZE + len as usize)?;
        self.partial_block.drain(..LEN_FIELD_SIZE);
        let duration_ms =
            crate::fields::read_u32(&mut self.partial_block.get(4..).unwrap_or_default())
                .ok_or(Error::Corrupt("segment header"))?;
        self.duration_ms_total = self.duration_ms_total.wrapping_add(u64::from(duration_ms));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format::Trailer;
    use crate::tests::common::{parts, synthetic};
    use pretty_assertions::assert_eq;

    /// FORMAT.md 2: the trailer holds the sum of the segment durations modulo 2^64.
    #[test]
    fn verify_compares_durations_modulo_2_64() -> anyhow::Result<()> {
        let mut file_parts = parts(&crate::encode(&synthetic(&[], false), 1)?)?;
        let trailer = file_parts.trailer;
        let segment_durations = trailer.duration().as_millis() as u64;
        assert!(segment_durations > 10);
        let seed = u64::MAX - 10;
        for (claim, expected) in [
            (segment_durations - 11, Ok(())),
            (u64::MAX, Err(Error::Corrupt("trailer duration"))),
        ] {
            file_parts.trailer =
                Trailer::new(trailer.size(), claim, trailer.crc32(), *trailer.sha256());
            let file = file_parts.build();
            let mut decoder = Decoder::new(&file[..])?;
            decoder.duration_ms_total = seed;
            assert_eq!(decoder.verify(), expected);
        }
        Ok(())
    }
}
