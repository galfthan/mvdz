use crate::error::{Error, Result, corrupt};
use crate::format::{MAX_RAW_LEN, SEGMENT_FIELDS_SIZE, parse_segment_header, segment_header_bytes};
use crate::memory::try_zeroed;
use crate::protocol::{frame_len, mode};
use crate::range::Coder;
use crate::walker::walk;
use std::io::{self, Read};

/// The cuts of FORMAT.md 3.2. The walk of step 2 runs in `Segment::encode`.
pub(crate) struct SegmentReader<R> {
    input: R,
    unread: Vec<u8>,
    mode: u8,
    is_stored_next: bool,
}

impl<R: Read> SegmentReader<R> {
    pub(crate) fn new(input: R) -> Self {
        Self {
            input,
            unread: Vec::new(),
            mode: 0,
            is_stored_next: false,
        }
    }

    pub(crate) fn next_segment(&mut self) -> io::Result<Option<Segment>> {
        let missing = MAX_RAW_LEN.saturating_sub(self.unread.len() as u64);
        (&mut self.input)
            .take(missing)
            .read_to_end(&mut self.unread)?;
        let window = &self.unread[..self.unread.len().min(MAX_RAW_LEN as usize)];
        if window.is_empty() {
            return Ok(None);
        }
        let mut len = 0;
        if !self.is_stored_next {
            while let Some(frame_len) = frame_len(&window[len..]) {
                if let Some(new_mode) = mode(&window[len..len + frame_len]) {
                    if len > 0 && self.mode != new_mode {
                        break;
                    }
                    self.mode = new_mode;
                }
                len += frame_len;
            }
        }
        self.is_stored_next = false;
        let is_framed = len != 0;
        if !is_framed {
            len = (1..window.len())
                .find(|&offset| has_frames(&window[offset..]))
                .unwrap_or(window.len());
        }
        Ok(Some(Segment {
            raw: self.unread.drain(..len).collect(),
            mode: self.mode,
            is_framed,
        }))
    }

    /// Bytes the encoder gives back because a walk failed: they are cut again, from
    /// `mode`, and stored up to the next frames if the first frame failed.
    pub(crate) fn unread_front(&mut self, bytes: &[u8], mode: u8, is_stored: bool) {
        self.unread.splice(0..0, bytes.iter().copied());
        self.mode = mode;
        self.is_stored_next = is_stored;
    }
}

pub(crate) struct Segment {
    raw: Vec<u8>,
    mode: u8,
    is_framed: bool,
}

/// A segment as written: the first `raw_len` bytes of its input.
pub(crate) struct Coded {
    /// `None` when the first frame fails the walk: nothing is written.
    pub(crate) body: Option<Vec<u8>>,
    pub(crate) raw_len: usize,
    pub(crate) duration_ms: u32,
}

impl Segment {
    pub(crate) fn raw(&self) -> &[u8] {
        &self.raw
    }

    pub(crate) fn mode(&self) -> u8 {
        self.mode
    }

    /// The segment's own bytes are kept: a cut gives the rest back to the reader.
    pub(crate) fn encode(&self) -> Result<Coded> {
        let mut raw = self.raw.clone();
        let mut range_bytes = None;
        if self.is_framed {
            let mut range = Coder::encoder();
            match walk(&mut raw, self.mode, &mut range) {
                Ok(()) => range_bytes = Some(range.finish()),
                Err((0, Error::Corrupt(_))) => {
                    return Ok(Coded {
                        body: None,
                        raw_len: 0,
                        duration_ms: 0,
                    });
                }
                Err((frame_start, Error::Corrupt(_))) => {
                    raw.truncate(frame_start);
                    let mut range = Coder::encoder();
                    walk(&mut raw, self.mode, &mut range).map_err(|(_, error)| error)?;
                    range_bytes = Some(range.finish());
                }
                Err((_, error)) => return Err(error),
            }
        }
        let duration_ms = if self.is_framed { duration_ms(&raw) } else { 0 };
        let mut body = segment_header_bytes(raw.len() as u32, duration_ms, crc32fast::hash(&raw));
        match range_bytes {
            Some(range_bytes) if range_bytes.len() + 1 < raw.len() => {
                body.push(self.mode);
                body.extend_from_slice(&range_bytes);
            }
            _ => body.extend_from_slice(&raw),
        }
        if !decode(&body).is_ok_and(|decoded| decoded == raw) {
            return Err(Error::Internal("segment self-check"));
        }
        Ok(Coded {
            body: Some(body),
            raw_len: raw.len(),
            duration_ms,
        })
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
        walk(&mut raw, mode, &mut range).map_err(|(_, error)| error)?;
        range.finish()?;
    }
    if crc32fast::hash(&raw) != header.crc32() {
        return corrupt("segment checksum");
    }
    Ok(raw)
}

/// The sum of the time bytes of the whole frames.
fn duration_ms(mut frames: &[u8]) -> u32 {
    let mut duration_ms = 0;
    while let Some(len) = frame_len(frames) {
        duration_ms += u32::from(frames[0]);
        frames = &frames[len..];
    }
    duration_ms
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
