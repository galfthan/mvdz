//! Little-endian fields on a `&mut &[u8]` cursor: `None` past the end, nothing consumed.

pub(crate) fn write_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

/// As a u32: callers' values are bounded by the 256 KiB segment limit.
pub(crate) fn write_usize(out: &mut Vec<u8>, value: usize) {
    debug_assert!(
        u32::try_from(value).is_ok(),
        "{value} does not fit in a u32"
    );
    write_u32(out, value as u32);
}

pub(crate) fn read_array<'a, const N: usize>(bytes: &mut &'a [u8]) -> Option<&'a [u8; N]> {
    let (array, rest) = bytes.split_first_chunk::<N>()?;
    *bytes = rest;
    Some(array)
}

pub(crate) fn read_u32(bytes: &mut &[u8]) -> Option<u32> {
    read_array(bytes).map(|le_bytes| u32::from_le_bytes(*le_bytes))
}

pub(crate) fn read_u64(bytes: &mut &[u8]) -> Option<u64> {
    read_array(bytes).map(|le_bytes| u64::from_le_bytes(*le_bytes))
}
