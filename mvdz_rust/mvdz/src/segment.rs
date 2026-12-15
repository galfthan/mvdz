use crate::error::{Error, Result, corrupt};
use crate::format::{MAX_RAW_LEN, SEGMENT_FIELDS_SIZE, parse_segment_header, segment_header_bytes};
use crate::memory::try_zeroed;
use crate::protocol::{frame_len, mode};
use crate::range::Coder;
use crate::walker::walk;
use std::io::{self, Read};

pub(crate) struct SegmentReader<R> {
    input: R,
    unread: Vec<u8>,
    mode: u8,
}

impl<R: Read> SegmentReader<R> {
    pub(crate) fn new(input: R) -> Self {
        Self {
            input,
            unread: Vec::new(),
            mode: 0,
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
            if let Some(new_mode) = mode(frame) {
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
    mode: u8,
    duration_ms: u32,
    is_framed: bool,
}

impl Segment {
    pub(crate) fn raw(&self) -> &[u8] {
        &self.raw
    }

    pub(crate) fn duration_ms(&self) -> u32 {
        self.duration_ms
    }

    pub(crate) fn encode(mut self) -> Result<Vec<u8>> {
        let mut body = segment_header_bytes(
            self.raw.len() as u32,
            self.duration_ms,
            crc32fast::hash(&self.raw),
        );
        if self.is_framed {
            let mut range = Coder::encoder();
            match walk(&mut self.raw, self.mode, &mut range) {
                Ok(()) => {
                    let coded = range.finish();
                    if coded.len() + 1 < self.raw.len() {
                        body.push(self.mode);
                        body.extend_from_slice(&coded);
                    }
                }
                Err(Error::Corrupt(_)) => {}
                Err(error) => return Err(error),
            }
        }
        if body.len() == SEGMENT_FIELDS_SIZE {
            body.extend_from_slice(&self.raw);
        }
        if !decode(&body).is_ok_and(|decoded| decoded == self.raw) {
            return Err(Error::Internal("segment self-check"));
        }
        Ok(body)
    }
}

pub(crate) fn decode(body: &[u8]) -> Result<Vec<u8>> {
    let header = parse_segment_header(body)?;
    let coded = &body[SEGMENT_FIELDS_SIZE..];
    let len = header.raw_len() as usize;
    let mut raw = try_zeroed(len)?;
    if coded.len() == len {
        raw.copy_from_slice(coded);
    } else {
        let (&mode, bytes) = coded.split_first().ok_or(Error::Corrupt("mode"))?;
        if mode > 2 || coded.len() > len {
            return corrupt("segment mode");
        }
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
