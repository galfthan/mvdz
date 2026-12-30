//! One forward range coder for the whole segment.

use crate::error::{Error, Result, corrupt};

#[derive(Debug, Clone, Copy)]
pub(crate) enum Field {
    Time,
    Type,
    Length,
    Mask,
    Command,
    Player,
    Flags,
    Frame,
    PlayerOrigin,
    PlayerAngle,
    Header,
    Gap,
    Bits,
    More,
    EntityFrame,
    EntityOrigin,
    EntityAngle,
    StatIndex,
    StatValue,
    Channel,
    Sound,
    SoundOrigin,
    Effect,
    TempOrigin,
    User,
    UserByte,
    UserAngle,
    UpdateTime,
    UpdateIndex,
    UpdateExtra,
    UpdateFields,
    UpdateByte,
    Speed,
    Plain,
}

impl Field {
    /// FORMAT.md 4.2: the contexts the walk forms.
    fn context_count(self) -> usize {
        const AXIS: usize = (2 * 16 + 15) * 24 + 23 + 1;
        match self {
            Self::Header | Self::EntityFrame | Self::StatIndex | Self::Effect => 1,
            Self::Length => 3,
            Self::Mask | Self::Channel | Self::UpdateIndex | Self::UpdateExtra => 4,
            Self::Sound => 8,
            Self::UpdateTime => 16 * 24,
            Self::TempOrigin => 15,
            Self::Player | Self::Gap | Self::Bits | Self::StatValue | Self::SoundOrigin => 256,
            Self::More => 258,
            Self::Type | Self::Flags => 512,
            Self::User | Self::UpdateFields => 1024,
            Self::PlayerOrigin
            | Self::PlayerAngle
            | Self::EntityOrigin
            | Self::EntityAngle
            | Self::UserAngle
            | Self::Speed => AXIS,
            Self::Frame => 2048,
            Self::UserByte | Self::UpdateByte => 2560,
            Self::Time | Self::Command => 4096,
            Self::Plain => 1 << 16,
        }
    }
}

pub(crate) struct Coder<'a, const IS_ENCODE: bool> {
    fallback: [Row; Field::Plain as usize + 1],
    models: [Vec<Row>; Field::Plain as usize + 1],
    entries: Vec<u32>,
    interval: Interval<'a>,
}

impl Coder<'static, true> {
    pub(crate) fn encoder() -> Self {
        Self::new(&[], 0)
    }

    pub(crate) fn finish(self) -> Vec<u8> {
        let mut bytes = self.interval.output;
        bytes.extend_from_slice(&self.interval.value.to_be_bytes());
        bytes
    }
}

impl<'a> Coder<'a, false> {
    pub(crate) fn decoder(body: &'a [u8]) -> Result<Self> {
        let (initial, input) = body
            .split_first_chunk()
            .ok_or(Error::Corrupt("range state"))?;
        Ok(Self::new(input, u32::from_be_bytes(*initial)))
    }

    pub(crate) fn finish(self) -> Result<()> {
        if self.interval.value != 0 || !self.interval.input.is_empty() {
            return corrupt("range end");
        }
        Ok(())
    }
}

impl<'a, const IS_ENCODE: bool> Coder<'a, IS_ENCODE> {
    #[inline(always)]
    pub(crate) fn symbol(&mut self, field: Field, context: usize, source: u8) -> Result<u8> {
        if context >= field.context_count() {
            return corrupt("context");
        }
        let rows = &mut self.models[field as usize];
        if context >= rows.len() {
            rows.try_reserve(context + 1 - rows.len())
                .map_err(|_| Error::MemoryLimit("contexts"))?;
            rows.resize_with(context + 1, Row::default);
        }
        let row = &mut rows[context];
        let entries = &mut self.entries;
        if let Some(symbol) = row.code::<IS_ENCODE>(entries, &mut self.interval, source)? {
            return Ok(symbol);
        }
        let fallback = &mut self.fallback[field as usize];
        let symbol = if let Some(symbol) =
            fallback.code::<IS_ENCODE>(entries, &mut self.interval, source)?
        {
            symbol
        } else {
            let symbol = self.interval.bits::<IS_ENCODE>(8, u32::from(source))? as u8;
            fallback.add::<IS_ENCODE>(entries, symbol)?
        };
        row.add::<IS_ENCODE>(entries, symbol)
    }

    pub(crate) fn residual(&mut self, field: Field, context: usize, source: i32) -> Result<i32> {
        let magnitude = source.unsigned_abs();
        let symbol = self.symbol(field, context, crate::math::bucket(source))?;
        if symbol > 64 {
            return corrupt("residual bucket");
        }
        if symbol == 0 {
            return Ok(0);
        }
        let exponent = u32::from(symbol - 1) / 2;
        let mut value = self
            .interval
            .bits::<IS_ENCODE>(exponent.min(16), magnitude)?;
        if exponent > 16 {
            value |= self
                .interval
                .bits::<IS_ENCODE>(exponent - 16, magnitude >> 16)?
                << 16;
        }
        if exponent == 31 && (symbol != 64 || value != 0) {
            return corrupt("residual magnitude");
        }
        let signed = (value | 1 << exponent).cast_signed();
        Ok(if symbol & 1 == 0 {
            signed.wrapping_neg()
        } else {
            signed
        })
    }

    fn new(input: &'a [u8], value: u32) -> Self {
        Self {
            fallback: std::array::from_fn(|_| Row::default()),
            models: std::array::from_fn(|_| Vec::new()),
            entries: Vec::new(),
            interval: Interval {
                input,
                output: Vec::new(),
                value,
                width: u32::MAX,
            },
        }
    }
}

// The entries of all rows share one vector. An entry is the byte below its frequency.
#[derive(Clone, Copy, Default)]
struct Row {
    total: u32,
    start: u32,
    len: u16,
    capacity: u16,
}

struct Interval<'a> {
    input: &'a [u8],
    output: Vec<u8>,
    // Encoder low word, decoder offset from low.
    value: u32,
    width: u32,
}

impl Interval<'_> {
    #[inline(always)]
    fn bits<const IS_ENCODE: bool>(&mut self, count: u32, source: u32) -> Result<u32> {
        let unit = self.width >> count;
        let value = if IS_ENCODE {
            source & ((1 << count) - 1)
        } else {
            self.value / unit
        };
        if value >= 1 << count {
            return corrupt("range bits");
        }
        self.narrow::<IS_ENCODE>(unit * value, unit)?;
        Ok(value)
    }

    #[inline(always)]
    fn narrow<const IS_ENCODE: bool>(&mut self, offset: u32, width: u32) -> Result<()> {
        if IS_ENCODE {
            let (low, has_carry) = self.value.overflowing_add(offset);
            self.value = low;
            if has_carry {
                for byte in self.output.iter_mut().rev() {
                    *byte = byte.wrapping_add(1);
                    if *byte != 0 {
                        break;
                    }
                }
            }
        } else {
            self.value -= offset;
            if self.value >= width {
                return corrupt("range interval");
            }
        }
        self.width = width;
        // The decoder takes all missing bytes at once: the loop below is mispredicted.
        if !IS_ENCODE && let Some(next) = self.input.first_chunk::<4>() {
            let byte_count = self.width.leading_zeros() / 8;
            let shift = 8 * byte_count;
            let window = u64::from(self.value) << 32 | u64::from(u32::from_be_bytes(*next));
            self.value = (window >> (32 - shift)) as u32;
            self.width <<= shift;
            self.input = &self.input[byte_count as usize..];
            return Ok(());
        }
        while self.width < 1 << 24 {
            if IS_ENCODE {
                self.output.push((self.value >> 24) as u8);
                self.value <<= 8;
            } else {
                let (&byte, rest) = self
                    .input
                    .split_first()
                    .ok_or(Error::Corrupt("range input"))?;
                self.input = rest;
                self.value = self.value << 8 | u32::from(byte);
            }
            self.width <<= 8;
        }
        Ok(())
    }
}

impl Row {
    #[inline(always)]
    fn code<const IS_ENCODE: bool>(
        &mut self,
        entries: &mut [u32],
        interval: &mut Interval<'_>,
        source: u8,
    ) -> Result<Option<u8>> {
        if let Some(unit) = interval.width.checked_div(self.total) {
            let mut start = 0;
            for entry in &mut entries[self.start as usize..][..usize::from(self.len)] {
                let frequency = *entry >> 8;
                let end = start + frequency;
                let is_hit = if IS_ENCODE {
                    *entry as u8 == source
                } else {
                    interval.value < unit * end
                };
                if is_hit {
                    interval.narrow::<IS_ENCODE>(unit * start, unit * frequency)?;
                    *entry += 2 << 8;
                    self.total += 2;
                    return Ok(Some(*entry as u8));
                }
                start = end;
            }
            interval.narrow::<IS_ENCODE>(unit * start, unit * (self.total - start))?;
        }
        Ok(None)
    }

    fn add<const IS_ENCODE: bool>(&mut self, entries: &mut Vec<u32>, symbol: u8) -> Result<u8> {
        let (start, len) = (self.start as usize, usize::from(self.len));
        if !IS_ENCODE
            && entries[start..][..len]
                .iter()
                .any(|entry| *entry as u8 == symbol)
        {
            return corrupt("duplicate symbol");
        }
        if self.len == self.capacity {
            self.capacity = (self.capacity * 2).max(2);
            self.start = entries.len() as u32;
            entries
                .try_reserve(usize::from(self.capacity))
                .map_err(|_| Error::MemoryLimit("symbols"))?;
            entries.extend_from_within(start..start + len);
            entries.resize(self.start as usize + usize::from(self.capacity), 0);
        }
        entries[self.start as usize + len] = u32::from(symbol) | 1 << 8;
        self.len += 1;
        self.total += 2;
        Ok(symbol)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::common::Rng;
    use pretty_assertions::assert_eq;

    #[test]
    fn symbols_and_signed_extremes() -> anyhow::Result<()> {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let mut values = vec![0, 1, -1, 65_536, -131_071, 131_072, i32::MAX, i32::MIN];
        values.extend((0..40_000).map(|_| (rng.next() as u32).cast_signed()));
        let mut encoder = Coder::encoder();
        for (index, &value) in values.iter().enumerate() {
            encoder.symbol(Field::Plain, index, value.cast_unsigned() as u8)?;
            encoder.residual(Field::UserAngle, index % 5, value)?;
        }
        let bytes = encoder.finish();
        let mut decoder = Coder::decoder(&bytes)?;
        for (index, &value) in values.iter().enumerate() {
            assert_eq!(
                decoder.symbol(Field::Plain, index, 0)?,
                value.cast_unsigned() as u8
            );
            assert_eq!(decoder.residual(Field::UserAngle, index % 5, 0)?, value);
        }
        decoder.finish()?;
        Ok(())
    }

    #[test]
    fn range_limits() -> anyhow::Result<()> {
        assert!(Coder::decoder(&[0; 3]).is_err());
        assert!(Coder::decoder(&[0; 5])?.finish().is_err());
        assert!(Coder::decoder(&[0, 0, 0, 1])?.finish().is_err());
        assert!(
            Coder::decoder(&[255; 8])?
                .symbol(Field::Command, 0, 0)
                .is_err()
        );
        let mut row = Row::default();
        let mut entries = Vec::new();
        for symbol in 0..=u8::MAX {
            row.add::<false>(&mut entries, symbol)?;
        }
        assert!(row.add::<false>(&mut entries, 255).is_err());
        let mut encoder = Coder::encoder();
        encoder.symbol(Field::PlayerAngle, 0, 65)?;
        let bytes = encoder.finish();
        assert!(
            Coder::decoder(&bytes)?
                .residual(Field::PlayerAngle, 0, 0)
                .is_err()
        );
        Ok(())
    }
}
