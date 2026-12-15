//! Only the frame envelope and a width hint from a leading server data.

use crate::fields::read_u32;

pub(crate) const DEM_SET: u8 = 2;
pub(crate) const DEM_MULTIPLE: u8 = 3;
pub(crate) const SVC_TEMP_ENTITY: u8 = 23;
pub(crate) const SVC_PLAYER_INFO: u8 = 42;
pub(crate) const SVC_PACKET_ENTITIES: u8 = 47;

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

pub(crate) fn mode(frame: &[u8]) -> Option<u8> {
    const SVC_SERVER_DATA: u8 = 11;
    const PROTOCOL_VERSION: u32 = 28;
    const FTE_FLOAT_COORDS: u32 = 1 << 15;
    const MVD_FLOAT_COORDS: u32 = 1 << 0;
    if frame.get(6) != Some(&SVC_SERVER_DATA) || frame[1] & 7 != 6 && frame[1] & 7 != 1 {
        return None;
    }
    let mut body = &frame[7..];
    let mut mode = 0;
    loop {
        let version = read_u32(&mut body)?;
        if version == PROTOCOL_VERSION {
            return Some(mode);
        }
        let flags = read_u32(&mut body)?;
        if version == u32::from_le_bytes(*b"FTEX") && flags & FTE_FLOAT_COORDS != 0 {
            mode = 2;
        }
        if version == u32::from_le_bytes(*b"MVD1") && flags & MVD_FLOAT_COORDS != 0 {
            mode = mode.max(1);
        }
    }
}
