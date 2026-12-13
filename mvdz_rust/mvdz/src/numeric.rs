//! The prediction state of the numeric fields (FORMAT.md 5).

use crate::math::{clamped_bucket, div_round};

/// One player's or entity's last values on one axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct AxisTrack {
    last: u32,
    previous: u32,
    residual: i32,
}

impl AxisTrack {
    pub(crate) fn context(self, axis: usize) -> u32 {
        clamped_bucket(self.residual(), 23)
            | clamped_bucket(self.velocity(), 23) << 5
            | (axis as u32) << 10
    }

    #[inline(always)]
    fn velocity(self) -> i32 {
        i32::from(self.last.wrapping_sub(self.previous) as i16)
    }
    #[inline(always)]
    pub(crate) fn last(self) -> u16 {
        self.last as u16
    }
    #[inline(always)]
    pub(crate) fn residual(self) -> i32 {
        self.residual
    }
    #[inline(always)]
    pub(crate) fn push(&mut self, value: u32, residual: i32) {
        self.previous = self.last;
        self.last = value;
        self.residual = residual;
    }
    /// A value left out of its update did not change.
    #[inline(always)]
    pub(crate) fn hold(&mut self) {
        self.push(self.last, 0);
    }
    #[inline(always)]
    pub(crate) fn predict_linear(self) -> u32 {
        self.last
            .wrapping_add(self.last.wrapping_sub(self.previous))
    }
    /// last + velocity * `now` / `before`, rounded, wrapping at 16 bits.
    #[inline(always)]
    pub(crate) fn predict_time_scaled(self, time_deltas: TimeDeltas) -> u16 {
        /// Frame intervals are clamped so the scaled velocity fits 32 bits.
        const TIME_DELTA_MAX: i32 = 32767;
        let TimeDeltas { now, before } = time_deltas;
        if now == before || before <= 0 || now < 0 {
            return self.predict_linear() as u16;
        }
        let scaled_velocity = div_round(
            self.velocity() * now.min(TIME_DELTA_MAX),
            before.min(TIME_DELTA_MAX),
        );
        self.last()
            .wrapping_add(scaled_velocity.cast_unsigned() as u16)
    }
}

/// Between a player's frames: this one and the one before.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct TimeDeltas {
    now: i32,
    before: i32,
}

#[inline(always)]
pub(crate) fn time_deltas(frame_times: &mut (u32, u32), time: u32) -> TimeDeltas {
    let (last, previous) = *frame_times;
    *frame_times = (time, last);
    TimeDeltas {
        now: time.wrapping_sub(last).cast_signed(),
        before: last.wrapping_sub(previous).cast_signed(),
    }
}
