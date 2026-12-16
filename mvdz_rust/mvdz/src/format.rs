//! The container (`FORMAT.md` 2).

use crate::error::{Error, Result, corrupt};
use crate::fields::{read_array, read_u32, read_u64, write_u32, write_usize};
use std::io::{Read, Seek, SeekFrom};
use std::time::Duration;

pub(crate) const HEADER: &[u8; 8] = b"MVDZ\x01\0\0\0";
pub(crate) const HEADER_SIZE: usize = HEADER.len();
pub(crate) const LEN_FIELD_SIZE: usize = 4;
pub(crate) const SEGMENT_FIELDS_SIZE: usize = 12;
pub(crate) const MAX_RAW_LEN: u64 = 1 << 18;
pub(crate) const TRAILER_SIZE: usize = 56;

pub(crate) fn check_header(bytes: &[u8]) -> Result<()> {
    if !bytes.starts_with(b"MVDZ") {
        return Err(Error::NotMvdz);
    }
    if bytes.len() != HEADER_SIZE {
        return corrupt("truncated header");
    }
    if bytes != HEADER {
        return Err(Error::UnsupportedVersion);
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Trailer {
    size: u64,
    duration_ms: u64,
    crc32: u32,
    sha256: [u8; 32],
}

impl Trailer {
    pub(crate) fn new(size: u64, duration_ms: u64, crc32: u32, sha256: [u8; 32]) -> Self {
        Self {
            size,
            duration_ms,
            crc32,
            sha256,
        }
    }

    pub fn size(&self) -> u64 {
        self.size
    }

    /// In whole milliseconds.
    pub fn duration(&self) -> Duration {
        Duration::from_millis(self.duration_ms)
    }

    pub fn crc32(&self) -> u32 {
        self.crc32
    }

    pub fn sha256(&self) -> &[u8; 32] {
        &self.sha256
    }

    /// Reads the metadata without checking the segments.
    ///
    /// # Errors
    /// Returns an error on a bad header or trailer or an I/O failure.
    pub fn read(mut input: impl Read + Seek) -> Result<Self> {
        let mut header = Vec::new();
        (&mut input)
            .take(HEADER_SIZE as u64)
            .read_to_end(&mut header)?;
        check_header(&header)?;
        let file_len = input.seek(SeekFrom::End(0))?;
        if file_len < (HEADER_SIZE + TRAILER_SIZE) as u64 {
            return corrupt("truncated trailer");
        }
        input.seek(SeekFrom::Start(file_len - TRAILER_SIZE as u64))?;
        let mut bytes = [0; TRAILER_SIZE];
        input.read_exact(&mut bytes)?;
        parse_trailer(&bytes)
    }

    pub(crate) fn bytes(&self) -> [u8; TRAILER_SIZE] {
        let mut bytes = [0; TRAILER_SIZE];
        bytes[4..12].copy_from_slice(&self.size.to_le_bytes());
        bytes[12..20].copy_from_slice(&self.duration_ms.to_le_bytes());
        bytes[20..24].copy_from_slice(&self.crc32.to_le_bytes());
        bytes[24..].copy_from_slice(&self.sha256);
        bytes
    }
}

pub(crate) fn parse_trailer(mut bytes: &[u8]) -> Result<Trailer> {
    let error = Error::Corrupt("trailer");
    if read_u32(&mut bytes) != Some(0) {
        return Err(error);
    }
    Ok(Trailer::new(
        read_u64(&mut bytes).ok_or(error)?,
        read_u64(&mut bytes).ok_or(error)?,
        read_u32(&mut bytes).ok_or(error)?,
        *read_array(&mut bytes).ok_or(error)?,
    ))
}

pub(crate) fn write_segment(out: &mut Vec<u8>, body: &[u8]) {
    write_usize(out, body.len() - SEGMENT_FIELDS_SIZE);
    out.extend_from_slice(body);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct SegmentHeader {
    raw_len: u32,
    crc32: u32,
}

impl SegmentHeader {
    pub(crate) fn raw_len(self) -> u32 {
        self.raw_len
    }

    pub(crate) fn crc32(self) -> u32 {
        self.crc32
    }
}

pub(crate) fn segment_header_bytes(raw_len: u32, duration_ms: u32, crc32: u32) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(SEGMENT_FIELDS_SIZE);
    write_u32(&mut bytes, raw_len);
    write_u32(&mut bytes, duration_ms);
    write_u32(&mut bytes, crc32);
    bytes
}

pub(crate) fn check_coded_len(coded_len: u64) -> Result<()> {
    if coded_len > MAX_RAW_LEN {
        return corrupt("segment size");
    }
    Ok(())
}

pub(crate) fn parse_segment_header(body: &[u8]) -> Result<SegmentHeader> {
    let error = Error::Corrupt("segment header");
    let mut rest = body;
    let raw_len = read_u32(&mut rest).ok_or(error)?;
    // a claim of the encoder, for readers that seek by time: not checked
    let _duration_ms = read_u32(&mut rest).ok_or(error)?;
    let crc32 = read_u32(&mut rest).ok_or(error)?;
    if raw_len == 0 {
        return corrupt("empty segment");
    }
    if u64::from(raw_len) > MAX_RAW_LEN {
        return corrupt("segment too large");
    }
    Ok(SegmentHeader { raw_len, crc32 })
}
