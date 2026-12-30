//! Only the frame envelope and a width hint from a leading server data.

use crate::fields::read_u32;

pub(crate) const DEM_SET: u8 = 2;
pub(crate) const DEM_MULTIPLE: u8 = 3;
pub(crate) const SVC_TEMP_ENTITY: u8 = 23;
pub(crate) const SVC_PLAYER_INFO: u8 = 42;
pub(crate) const SVC_PACKET_ENTITIES: u8 = 47;
pub(crate) const SVC_ENTITY_UPDATES: u8 = 86;

pub(crate) fn frame_len(source: &[u8]) -> Option<usize> {
    let offset = match source.get(1)? & 7 {
        DEM_SET => return (source.len() >= 10).then_some(10),
        DEM_MULTIPLE => 6,
        1 | 4..=6 => 2,
        _ => return None,
    };
    let mut payload = source.get(offset..)?;
    let len = read_u32(&mut payload)? as usize;
    (len <= payload.len()).then(|| offset + 4 + len)
}

/// The mode a frame announces (FORMAT.md 3.1).
pub(crate) fn announced_mode(frame: &[u8]) -> Option<Mode> {
    const SVC_SERVER_DATA: u8 = 11;
    const PROTOCOL_VERSION: u32 = 28;
    const FTE_FLOAT_COORDS: u32 = 1 << 15;
    const FTE2_REPLACEMENT_DELTAS: u32 = 1 << 3;
    const MVD_FLOAT_COORDS: u32 = 1 << 0;
    if frame.get(6) != Some(&SVC_SERVER_DATA) || frame[1] & 7 != 6 && frame[1] & 7 != 1 {
        return None;
    }
    let mut body = &frame[7..];
    let mut mode = Mode::default();
    loop {
        let version = read_u32(&mut body)?;
        if version == PROTOCOL_VERSION {
            return Some(mode);
        }
        let flags = read_u32(&mut body)?;
        if version == u32::from_le_bytes(*b"FTEX") && flags & FTE_FLOAT_COORDS != 0 {
            mode.widths = Widths::LongAngles;
        }
        if version == u32::from_le_bytes(*b"FTE2") && flags & FTE2_REPLACEMENT_DELTAS != 0 {
            mode.has_updates = true;
        }
        if version == u32::from_le_bytes(*b"MVD1") && flags & MVD_FLOAT_COORDS != 0 {
            mode.widths = mode.widths.max(Widths::LongCoords);
        }
    }
}

/// FORMAT.md 2: the mode byte of a coded segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Mode {
    widths: Widths,
    has_updates: bool,
}

impl Mode {
    pub(crate) fn from_byte(byte: u8) -> Option<Self> {
        let widths = match byte % WIDTHS_COUNT {
            0 => Widths::Short,
            1 => Widths::LongCoords,
            _ => Widths::LongAngles,
        };
        let has_updates = match byte / WIDTHS_COUNT {
            0 => false,
            1 => true,
            _ => return None,
        };
        Some(Self {
            widths,
            has_updates,
        })
    }

    pub(crate) fn byte(self) -> u8 {
        self.widths as u8 + WIDTHS_COUNT * u8::from(self.has_updates)
    }

    pub(crate) fn coord_size(self) -> usize {
        match self.widths {
            Widths::Short => 2,
            Widths::LongCoords | Widths::LongAngles => 4,
        }
    }

    /// Of entity angles.
    pub(crate) fn angle_size(self) -> usize {
        match self.widths {
            Widths::Short | Widths::LongCoords => 1,
            Widths::LongAngles => 2,
        }
    }

    /// Whether command 86 exists.
    pub(crate) fn has_updates(self) -> bool {
        self.has_updates
    }
}

/// In the order of the mode byte; long angles come with long coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
enum Widths {
    #[default]
    Short,
    LongCoords,
    LongAngles,
}

const WIDTHS_COUNT: u8 = 3;
