/// FORMAT.md 4.3
pub(crate) fn bucket(value: i32) -> u8 {
    2 * value.unsigned_abs().bit_width() as u8 - u8::from(value > 0)
}

/// The `grid` in -32768..=32767 with `grid_to_f32_bits(grid)` exactly these bits; `None` for -0.0,
/// NaN, +180 and anything else off the grid.
#[inline]
pub(crate) fn grid_from_f32_bits(angle_bits: u32) -> Option<u16> {
    /// The f32 is `significand * 2^(exponent - 150)`: 8192 times it is `significand >> shift`.
    const SHIFT_BIAS: u32 = 150 - 13;
    let exponent = (angle_bits >> 23) & 0xff;
    let significand = (angle_bits & 0x7f_ffff) | 1 << 23;
    let shift = SHIFT_BIAS.checked_sub(exponent)?;
    let magnitude = (significand.checked_shr(shift).unwrap_or(0) / 45) as u16;
    let grid = if angle_bits >> 31 == 0 {
        magnitude
    } else {
        magnitude.wrapping_neg()
    };
    (grid_to_f32_bits(grid) == angle_bits).then_some(grid)
}

/// The f32 bits of `grid * 45/8192`, which is exact: `|grid| * 45` has at most 21 bits.
#[inline]
pub(crate) fn grid_to_f32_bits(grid: u16) -> u32 {
    let grid = grid.cast_signed();
    if grid == 0 {
        return 0;
    }
    let magnitude = u32::from(grid.unsigned_abs()) * 45;
    let width = magnitude.bit_width();
    // `magnitude * 2^-13` with its highest bit as the implicit one: 127 + width - 1 - 13
    let exponent = width + 113;
    let fraction = (magnitude << (24 - width)) & 0x7f_ffff;
    u32::from(grid < 0) << 31 | exponent << 23 | fraction
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    /// The rule of rc formats, zero apart: the same buckets.
    #[test]
    fn bucket_includes_zero() {
        let reference = |value: i32| {
            if value == 0 {
                return 0;
            }
            2 * value.unsigned_abs().bit_width() as u8 - 1 + u8::from(value < 0)
        };
        let mut rng = crate::tests::common::Rng(0x5eed);
        let mut values = vec![0, 1, -1, 2, -2, i32::MAX, i32::MIN, i32::MIN + 1];
        values.extend((0..100_000).map(|_| (rng.next() as u32).cast_signed() >> (rng.below(32))));
        for value in values {
            assert_eq!(bucket(value), reference(value), "bucket({value})");
        }
        assert_eq!(bucket(i32::MIN), 64);
    }

    #[test]
    fn grid_angles_are_exact_f32_bits() {
        // 0.0, 45/8192, 91 * 45/8192, 45.0, 90.0, 32767 * 45/8192, -180.0, -45/8192
        for (grid, bits) in [
            (0u16, 0u32),
            (1, 0x3bb4_0000),
            (91, 0x3eff_f000),
            (8192, 0x4234_0000),
            (16384, 0x42b4_0000),
            (32767, 0x4333_fe98),
            (0x8000, 0xc334_0000),
            (0xffff, 0xbbb4_0000),
        ] {
            assert_eq!(grid_to_f32_bits(grid), bits, "grid_to_f32_bits({grid})");
            assert_eq!(
                grid_from_f32_bits(bits),
                Some(grid),
                "grid_from_f32_bits({bits:#x})"
            );
        }
        assert!(
            (0..=u16::MAX).all(|grid| grid_from_f32_bits(grid_to_f32_bits(grid)) == Some(grid))
        );
        // -0.0, +180.0, 1.2345, one bit off 45/8192, the smallest subnormal, infinity, NaN
        for bits in [
            0x8000_0000u32,
            0x4334_0000,
            0x3f9e_0419,
            0x3bb4_0001,
            1,
            0x7f80_0000,
            0x7fc0_0000,
        ] {
            assert_eq!(
                grid_from_f32_bits(bits),
                None,
                "grid_from_f32_bits({bits:#x})"
            );
        }
    }
}
