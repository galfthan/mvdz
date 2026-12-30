use crate::error::{Error, Result, corrupt};
use crate::format::{MAX_RAW_LEN, SEGMENT_FIELDS_SIZE, parse_segment_header, segment_header_bytes};
use crate::protocol::{Mode, announced_mode, frame_len};
use crate::range::Coder;
use crate::walker::walk;
use std::io::{self, Read};

/// The cuts of FORMAT.md 3.2.
pub(crate) struct SegmentReader<R> {
    input: R,
    unread: Vec<u8>,
    mode: Mode,
}

impl<R: Read> SegmentReader<R> {
    pub(crate) fn new(input: R) -> Self {
        Self {
            input,
            unread: Vec::new(),
            mode: Mode::default(),
        }
    }

    pub(crate) fn next_segment(&mut self) -> io::Result<Option<Segment>> {
        let missing = MAX_RAW_LEN - self.unread.len() as u64;
        (&mut self.input)
            .take(missing)
            .read_to_end(&mut self.unread)?;
        if self.unread.is_empty() {
            return Ok(None);
        }
        let mut len = 0;
        let mut duration_ms = 0;
        while let Some(frame_len) = frame_len(&self.unread[len..]) {
            let frame = &self.unread[len..len + frame_len];
            if let Some(new_mode) = announced_mode(frame) {
                if len > 0 && self.mode != new_mode {
                    break;
                }
                self.mode = new_mode;
            }
            duration_ms += u32::from(frame[0]);
            len += frame_len;
        }
        let is_framed = len != 0;
        if !is_framed {
            len = (1..self.unread.len())
                .find(|&offset| has_frames(&self.unread[offset..]))
                .unwrap_or(self.unread.len());
        }
        Ok(Some(Segment {
            raw: self.unread.drain(..len).collect(),
            mode: self.mode,
            duration_ms,
            is_framed,
        }))
    }
}

pub(crate) struct Segment {
    raw: Vec<u8>,
    mode: Mode,
    duration_ms: u32,
    is_framed: bool,
}

impl Segment {
    pub(crate) fn raw(&self) -> &[u8] {
        &self.raw
    }

    /// FORMAT.md 3.2: coded, or stored when coding does not shrink it. A walk over whole
    /// frames cannot fail.
    pub(crate) fn encode(&self) -> Result<Vec<u8>> {
        let range_bytes = if self.is_framed {
            let mut walked = self.raw.clone();
            let mut range = Coder::encoder();
            walk(&mut walked, self.mode, &mut range).map_err(|error| match error {
                Error::Corrupt(_) => Error::Internal("segment walk"),
                error => error,
            })?;
            range.finish()
        } else {
            Vec::new()
        };
        let raw = &self.raw;
        let mut body =
            segment_header_bytes(raw.len() as u32, self.duration_ms, crc32fast::hash(raw));
        if self.is_framed && range_bytes.len() + 1 < raw.len() {
            body.push(self.mode.byte());
            body.extend_from_slice(&range_bytes);
        } else {
            body.extend_from_slice(raw);
        }
        if !decode(&body).is_ok_and(|decoded| decoded == *raw) {
            return Err(Error::Internal("segment self-check"));
        }
        Ok(body)
    }
}

/// The sum of the durations an encoder writes for `demo` (FORMAT.md 3.2).
pub(crate) fn duration_ms(demo: impl Read) -> io::Result<u64> {
    let mut segments = SegmentReader::new(demo);
    let mut duration_ms = 0;
    while let Some(segment) = segments.next_segment()? {
        duration_ms += u64::from(segment.duration_ms);
    }
    Ok(duration_ms)
}

pub(crate) fn decode(body: &[u8]) -> Result<Vec<u8>> {
    let (fields, coded) = body
        .split_at_checked(SEGMENT_FIELDS_SIZE)
        .ok_or(Error::Corrupt("segment header"))?;
    let header = parse_segment_header(coded.len(), fields)?;
    let len = header.raw_len() as usize;
    let mut raw = try_zeroed(len)?;
    if coded.len() == len {
        raw.copy_from_slice(coded);
    } else {
        let (&mode, bytes) = coded.split_first().ok_or(Error::Corrupt("mode"))?;
        let mode = Mode::from_byte(mode).ok_or(Error::Corrupt("segment mode"))?;
        let mut range = Coder::decoder(bytes)?;
        walk(&mut raw, mode, &mut range)?;
        range.finish()?;
    }
    if crc32fast::hash(&raw) != header.crc32() {
        return corrupt("segment checksum");
    }
    Ok(raw)
}

fn has_frames(mut source: &[u8]) -> bool {
    for _ in 0..8 {
        let Some(len) = frame_len(source) else {
            return false;
        };
        source = &source[len..];
    }
    true
}

fn try_zeroed(len: usize) -> Result<Vec<u8>> {
    let mut buffer = Vec::new();
    buffer
        .try_reserve_exact(len)
        .map_err(|_| Error::MemoryLimit("out of memory"))?;
    buffer.resize(len, 0);
    Ok(buffer)
}
