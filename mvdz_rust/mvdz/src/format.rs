//! The container (`FORMAT.md` 2).

use crate::error::{Error, Result, corrupt};
use crate::fields::{read_array, read_u32, write_u32, write_usize};
use std::io::{self, Read, Seek, SeekFrom};
use std::time::Duration;

pub(crate) const HEADER: &[u8; 8] = b"MVDZ\x01\0\0\0";
pub(crate) const HEADER_SIZE: usize = HEADER.len();
pub(crate) const LEN_FIELD_SIZE: usize = 4;
pub(crate) const SEGMENT_FIELDS_SIZE: usize = 12;
pub(crate) const MAX_RAW_LEN: u64 = 1 << 18;
pub(crate) const TRAILER_SIZE: usize = 40;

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

/// The demo as the file describes it, read without decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Info {
    size: u64,
    duration_ms: u64,
    trailer: Trailer,
}

impl Info {
    /// Reads the segment headers and the trailer. Nothing is checked against the demo.
    ///
    /// # Errors
    /// Returns an error on a bad header, segment header or trailer or an I/O failure.
    pub fn read(mut input: impl Read + Seek) -> Result<Self> {
        let mut header = Vec::new();
        (&mut input)
            .take(HEADER_SIZE as u64)
            .read_to_end(&mut header)?;
        check_header(&header)?;
        let (mut size, mut duration_ms) = (0u64, 0u64);
        loop {
            let mut len_field = [0; LEN_FIELD_SIZE];
            read_exact(&mut input, &mut len_field)?;
            let coded_len = u32::from_le_bytes(len_field);
            if coded_len == 0 {
                break;
            }
            let mut fields = [0; SEGMENT_FIELDS_SIZE];
            read_exact(&mut input, &mut fields)?;
            let segment = parse_segment_header(coded_len as usize, &fields)?;
            size += u64::from(segment.raw_len());
            duration_ms = duration_ms.wrapping_add(u64::from(segment.duration_ms()));
            input.seek(SeekFrom::Current(i64::from(coded_len)))?;
        }
        // its zero length field is read
        let mut trailer = [0; TRAILER_SIZE];
        read_exact(&mut input, &mut trailer[LEN_FIELD_SIZE..])?;
        check_end(&mut input)?;
        Ok(Self {
            size,
            duration_ms,
            trailer: parse_trailer(&trailer)?,
        })
    }

    /// The sum of the segments' raw lengths.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// The sum of the segments' durations, claims of the encoder, in whole milliseconds.
    pub fn duration(&self) -> Duration {
        Duration::from_millis(self.duration_ms)
    }

    pub fn crc32(&self) -> u32 {
        self.trailer.crc32
    }

    pub fn sha256(&self) -> &[u8; 32] {
        &self.trailer.sha256
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Trailer {
    pub(crate) crc32: u32,
    pub(crate) sha256: [u8; 32],
}

impl Trailer {
    pub(crate) fn bytes(&self) -> [u8; TRAILER_SIZE] {
        let mut bytes = [0; TRAILER_SIZE];
        bytes[4..8].copy_from_slice(&self.crc32.to_le_bytes());
        bytes[8..].copy_from_slice(&self.sha256);
        bytes
    }
}

pub(crate) fn parse_trailer(mut bytes: &[u8]) -> Result<Trailer> {
    let error = Error::Corrupt("trailer");
    if read_u32(&mut bytes) != Some(0) {
        return Err(error);
    }
    Ok(Trailer {
        crc32: read_u32(&mut bytes).ok_or(error)?,
        sha256: *read_array(&mut bytes).ok_or(error)?,
    })
}

pub(crate) fn write_segment(out: &mut Vec<u8>, body: &[u8]) {
    write_usize(out, body.len() - SEGMENT_FIELDS_SIZE);
    out.extend_from_slice(body);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct SegmentHeader {
    raw_len: u32,
    duration_ms: u32,
    crc32: u32,
}

impl SegmentHeader {
    pub(crate) fn raw_len(self) -> u32 {
        self.raw_len
    }

    /// A claim of the encoder: not checked.
    pub(crate) fn duration_ms(self) -> u32 {
        self.duration_ms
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

/// FORMAT.md 2: `1 <= len <= raw_len <= 262144`, for a `coded_len` that is not zero.
pub(crate) fn parse_segment_header(coded_len: usize, mut fields: &[u8]) -> Result<SegmentHeader> {
    let error = Error::Corrupt("segment header");
    let raw_len = read_u32(&mut fields).ok_or(error)?;
    let duration_ms = read_u32(&mut fields).ok_or(error)?;
    let crc32 = read_u32(&mut fields).ok_or(error)?;
    if raw_len == 0 {
        return corrupt("empty segment");
    }
    if u64::from(raw_len) > MAX_RAW_LEN {
        return corrupt("segment too large");
    }
    if coded_len > raw_len as usize {
        return corrupt("coded length");
    }
    Ok(SegmentHeader {
        raw_len,
        duration_ms,
        crc32,
    })
}

/// FORMAT.md 2: EOF follows the trailer immediately.
pub(crate) fn check_end(input: &mut impl Read) -> Result<()> {
    if read_up_to(input, &mut [0])? != 0 {
        return corrupt("trailing bytes");
    }
    Ok(())
}

/// Fills `buffer` until it is full or the input ends; returns the count.
pub(crate) fn read_up_to(input: &mut impl Read, buffer: &mut [u8]) -> io::Result<usize> {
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

fn read_exact(input: &mut impl Read, block: &mut [u8]) -> Result<()> {
    if read_up_to(input, block)? < block.len() {
        return corrupt("incomplete file");
    }
    Ok(())
}
