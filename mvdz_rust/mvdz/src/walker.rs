//! Both directions walk a mutable segment. Encoding proposes symbols from
//! the bytes ahead. Decoding fills those bytes from the same contexts.

use crate::error::{Error, Result, corrupt};
use crate::math::{bucket, grid_from_f32_bits, grid_to_f32_bits};
use crate::protocol::{
    DEM_MULTIPLE, DEM_SET, Mode, SVC_ENTITY_UPDATES, SVC_PACKET_ENTITIES, SVC_PLAYER_INFO,
    SVC_TEMP_ENTITY,
};
use crate::range::{Coder, Field};

pub(crate) fn walk<const IS_ENCODE: bool>(
    raw: &mut [u8],
    mode: Mode,
    coder: &mut Coder<'_, IS_ENCODE>,
) -> Result<()> {
    let mut state = State {
        follower: vec![0; 513],
        bits_history: vec![0; 256],
        players: vec![Player::default(); 256],
        entities: vec![Entity::default(); 512],
        users: vec![User::default(); 256],
        stats: vec![[0; 256]; 32],
        coord_size: mode.coord_size(),
        angle_size: mode.angle_size(),
        updates: mode.has_updates().then(Updates::new),
        ..State::default()
    };
    let mut input = raw;
    let mut last_type = 0;
    let mut last_time = 0;
    while !input.is_empty() {
        let mut frame = Walk { rest: input, coder };
        frame.frame(&mut state, &mut last_type, &mut last_time)?;
        input = frame.rest;
    }
    Ok(())
}

#[derive(Default)]
struct State {
    first: [usize; 8],
    players: Vec<Player>,
    entities: Vec<Entity>,
    users: Vec<User>,
    stats: Vec<[u8; 256]>,
    coord_size: usize,
    angle_size: usize,
    time: i32,
    follower: Vec<u8>,
    bits_history: Vec<u8>,
    last_player: u8,
    last_user: usize,
    last_header: u8,
    history: u16,
    point: [u32; 3],
    updates: Option<Updates>,
}

struct Updates {
    slots: Vec<Update>,
    follower: Vec<u8>,
    time: Track,
}

impl Updates {
    fn new() -> Self {
        Self {
            slots: vec![Update::default(); UPDATE_COUNT],
            follower: vec![0; UPDATE_COUNT + 1],
            time: Track::default(),
        }
    }
}

#[derive(Clone, Default)]
struct Player {
    flags: [u8; 2],
    frame: u8,
    age: usize,
    time: i32,
    interval: i32,
    tracks: [Track; 6],
}

#[derive(Clone, Default)]
struct Entity {
    frame: u8,
    tracks: [Track; 6],
}

#[derive(Clone, Default)]
struct User {
    fields: [u8; 10],
    angles: [Track; 3],
}

#[derive(Clone, Default)]
struct Update {
    fields: [u8; 4],
    frame: u8,
    tracks: [Track; 6],
    speeds: [Track; 3],
    bytes: [u8; UpdateByte::WeaponFrame as usize + 1],
}

/// The index in `Update::bytes` after the two bytes of each of the three moves.
enum UpdateByte {
    Flags = 6,
    MoveType,
    Msec,
    WeaponFrame,
}

#[derive(Clone, Default)]
struct Track {
    last: u32,
    velocity: i32,
    residual: i32,
}

struct Walk<'a, 'b, 'c, const IS_ENCODE: bool> {
    rest: &'a mut [u8],
    coder: &'b mut Coder<'c, IS_ENCODE>,
}

impl<'a, const IS_ENCODE: bool> Walk<'a, '_, '_, IS_ENCODE> {
    /// FORMAT.md 5.2
    fn frame(&mut self, state: &mut State, last_type: &mut u8, last_time: &mut u8) -> Result<()> {
        *last_time = self.byte(
            Field::Time,
            usize::from(*last_type) + 256 * usize::from(*last_time & 15),
        )?;
        *last_type = self.byte(
            Field::Type,
            usize::from(*last_type) + 256 * usize::from(*last_time != 0),
        )?;
        state.time += i32::from(*last_time);
        let kind = *last_type & 7;
        if kind == DEM_SET {
            return self.plain(state, 8);
        }
        if !(1..=6).contains(&kind) {
            return corrupt("frame type");
        }
        let is_hidden = kind == DEM_MULTIPLE && self.word(Field::Mask, 0, 4)? == 0;
        let kind = if is_hidden { 7 } else { usize::from(kind) };
        let length = self.take(4)?;
        let limit = if IS_ENCODE {
            let len = u32::from_le_bytes([length[0], length[1], length[2], length[3]]);
            self.rest
                .len()
                .checked_sub(len as usize)
                .ok_or(Error::Corrupt("payload length"))?
        } else {
            0
        };
        let before = self.rest.len();
        self.payload(state, kind, usize::from(*last_type >> 3), limit)?;
        if IS_ENCODE && self.rest.len() != limit {
            return corrupt("short command");
        }
        let len = before - self.rest.len();
        length.copy_from_slice(&(len as u32).to_le_bytes());
        Ok(())
    }

    fn payload(
        &mut self,
        state: &mut State,
        kind: usize,
        target: usize,
        limit: usize,
    ) -> Result<()> {
        let first = state.first[kind];
        let mut previous = 0;
        loop {
            let source = if IS_ENCODE {
                let len = self
                    .rest
                    .len()
                    .checked_sub(limit)
                    .ok_or(Error::Corrupt("short command"))?;
                next_command(&self.rest[..len], kind, state)
            } else {
                0
            };
            let command =
                self.coder
                    .symbol(Field::Command, (kind * 8 + first) * 64 + previous, source)?;
            if previous == 0 {
                state.first[kind] = usize::from(command & 7);
            }
            if command == 0 {
                return Ok(());
            }
            if command == 255 {
                let len = (self.rest.len() - limit) as u32;
                let mut count = 0;
                for (index, byte) in len.to_le_bytes()[..3].iter().enumerate() {
                    count |=
                        usize::from(self.coder.symbol(Field::Length, index, *byte)?) << (8 * index);
                }
                if count == 0 {
                    return corrupt("empty suffix");
                }
                return self.plain(state, count);
            }
            previous = usize::from(command);
            if kind == 7 {
                if command != 1 {
                    return corrupt("hidden command");
                }
                self.usercmd(state)?;
                continue;
            }
            self.take(1)?[0] = command;
            match command {
                SVC_PLAYER_INFO => self.player(state)?,
                SVC_PACKET_ENTITIES | 48 => {
                    if command == 48 {
                        state.last_header = self.delta(Field::Header, 0, state.last_header)?;
                    }
                    self.entities(state)?;
                }
                3 => {
                    let index = self.byte(Field::StatIndex, 0)?;
                    let value = &mut state.stats[target][usize::from(index)];
                    *value = self.delta(Field::StatValue, usize::from(index), *value)?;
                }
                6 => self.sound(state)?,
                SVC_TEMP_ENTITY => self.temp_entity(state)?,
                SVC_ENTITY_UPDATES => self.updates(state)?,
                _ => {
                    let len = fixed_body_len(command, state.coord_size)
                        .ok_or(Error::Corrupt("command"))?;
                    self.plain(state, len)?;
                }
            }
        }
    }

    fn player(&mut self, state: &mut State) -> Result<()> {
        let number = self.byte(Field::Player, usize::from(state.last_player))?;
        state.last_player = number;
        let player = &mut state.players[usize::from(number)];
        for (index, byte) in player.flags.iter_mut().enumerate() {
            *byte = self.byte(Field::Flags, index * 256 + usize::from(*byte))?;
        }
        let flags = u16::from_le_bytes(player.flags);
        let frame = self.delta(
            Field::Frame,
            usize::from(player.frame) + 256 * player.age,
            player.frame,
        )?;
        player.age = if player.frame == frame {
            (player.age + 1).min(7)
        } else {
            0
        };
        player.frame = frame;
        let interval = state.time - player.time;
        for (axis, track) in player.tracks.iter_mut().enumerate() {
            let (field, size) = if axis < 3 {
                (Field::PlayerOrigin, state.coord_size)
            } else {
                (Field::PlayerAngle, 2)
            };
            let mut prediction = track.velocity;
            if size == 2 && player.interval != 0 {
                prediction = prediction * interval.min(32767) / player.interval;
            }
            self.axis(
                track,
                field,
                axis % 3,
                size,
                flags & (1 << axis) != 0,
                prediction,
            )?;
        }
        player.time = state.time;
        player.interval = interval.min(32767);
        self.plain(state, (flags & PLAYER_EXTRA_FLAGS).count_ones() as usize)
    }

    fn entities(&mut self, state: &mut State) -> Result<()> {
        let mut last_number = 512;
        loop {
            let last = &mut state.follower[last_number];
            let low = self.delta(Field::Gap, usize::from(*last), last_number as u8)?;
            *last = low.wrapping_sub(last_number as u8);
            let high = self.byte(
                Field::Bits,
                usize::from(state.bits_history[usize::from(low)]),
            )?;
            let head = u16::from_le_bytes([low, high]);
            if head == 0 {
                return Ok(());
            }
            let number = usize::from(head & 511);
            last_number = number;
            state.bits_history[usize::from(low)] = high;
            let mut flags = head & !511;
            if flags & (1 << 15) != 0 {
                flags |= u16::from(self.byte(Field::More, usize::from(high))?);
            }
            let mut more = 0u16;
            if flags & (1 << 7) != 0 {
                more = u16::from(self.byte(Field::More, 256)?);
                if more & (1 << 7) != 0 {
                    more |= u16::from(self.byte(Field::More, 257)?) << 8;
                }
            }
            if flags & (1 << 2) != 0 {
                self.plain(state, 1)?;
            } else if more & (1 << 3) != 0 {
                self.plain(state, 2)?;
            }
            if flags & (1 << 13) != 0 {
                let frame = &mut state.entities[number].frame;
                *frame = self.delta(Field::EntityFrame, 0, *frame)?;
            }
            self.plain(state, ((flags >> 3) & 7).count_ones() as usize)?;
            let entity = &mut state.entities[number];
            for (axis, angle_bit) in [0, 12, 1].into_iter().enumerate() {
                let origin = &mut entity.tracks[axis];
                self.axis(
                    origin,
                    Field::EntityOrigin,
                    axis,
                    state.coord_size,
                    flags & (1 << (9 + axis)) != 0,
                    origin.velocity,
                )?;
                let angle = &mut entity.tracks[axis + 3];
                self.axis(
                    angle,
                    Field::EntityAngle,
                    axis,
                    state.angle_size,
                    flags & (1 << angle_bit) != 0,
                    0,
                )?;
            }
            let extra = (more & 7).count_ones() + 3 * u32::from(more & (1 << 10) != 0);
            self.plain(state, extra as usize)?;
        }
    }

    fn sound(&mut self, state: &mut State) -> Result<()> {
        let channel = self.word(Field::Channel, 0, 2)?;
        self.plain(state, (channel >> 14).count_ones() as usize)?;
        let sound = self.byte(Field::Sound, (channel & 7) as usize)?;
        let number = ((channel >> 3) & 1023) as usize;
        let tracks = if (1..=32).contains(&number) {
            &state.players[number - 1].tracks
        } else {
            &state.entities[number & 511].tracks
        };
        for track in &tracks[..3] {
            self.predicted(
                Field::SoundOrigin,
                usize::from(sound),
                state.coord_size,
                track.last,
            )?;
        }
        Ok(())
    }

    fn temp_entity(&mut self, state: &mut State) -> Result<()> {
        let effect = self.byte(Field::Effect, 0)?;
        if effect > MAX_TEMP_ENTITY_EFFECT {
            return corrupt("unsupported field");
        }
        if matches!(effect, 2 | 12) {
            self.plain(state, 1)?;
        }
        if matches!(effect, 5 | 6 | 9) {
            let number = self.word(Field::Channel, 2, 2)? as usize;
            for (axis, coord) in state.point.iter_mut().enumerate() {
                let prediction = if (1..=32).contains(&number) {
                    state.players[number - 1].tracks[axis].last
                } else {
                    0
                };
                *coord = self
                    .predicted(Field::TempOrigin, 0, state.coord_size, prediction)?
                    .0;
            }
        }
        for coord in &mut state.point {
            *coord = self
                .predicted(
                    Field::TempOrigin,
                    usize::from(effect) + 1,
                    state.coord_size,
                    *coord,
                )?
                .0;
        }
        Ok(())
    }

    /// FORMAT.md 7.5
    fn updates(&mut self, state: &mut State) -> Result<()> {
        let State {
            updates: Some(updates),
            history,
            coord_size,
            angle_size,
            ..
        } = state
        else {
            return corrupt("command");
        };
        let change = updates.time.velocity;
        self.axis(&mut updates.time, Field::UpdateTime, 0, 4, true, change)?;
        let mut last_slot = UPDATE_COUNT;
        let mut last_high = 0;
        loop {
            let last = &mut updates.follower[last_slot];
            let low = self.delta(Field::Gap, usize::from(*last), last_slot as u8)?;
            *last = low.wrapping_sub(last_slot as u8);
            let context = usize::from(low < last_slot as u8) + 2 * usize::from(low == 0);
            let high = self.delta(Field::UpdateIndex, context, last_high)?;
            let head = u16::from_le_bytes([low, high]);
            if head == 0 {
                return Ok(());
            }
            last_high = high & !((update_head::IS_REMOVAL | update_head::IS_LONG) >> 8) as u8;
            let mut number = usize::from(head & update_head::NUMBER);
            if head & update_head::IS_LONG != 0 {
                number |= usize::from(self.byte(Field::UpdateExtra, 0)?) << 14;
            }
            last_slot = number % UPDATE_COUNT;
            if head & update_head::IS_REMOVAL != 0 {
                continue;
            }
            let update = &mut updates.slots[last_slot];
            self.update(update, history, number, *coord_size, *angle_size)?;
        }
    }

    fn update(
        &mut self,
        update: &mut Update,
        history: &mut u16,
        number: usize,
        coord_size: usize,
        angle_size: usize,
    ) -> Result<()> {
        let mut fields = 0u32;
        for (index, byte) in update.fields.iter_mut().enumerate() {
            let is_chained = index == 0 || fields & (1 << (8 * index - 1)) != 0;
            if !is_chained {
                break;
            }
            *byte = self.byte(Field::UpdateFields, 256 * index + usize::from(*byte))?;
            fields |= u32::from(*byte) << (8 * index);
        }
        if fields & update_field::UNSIZED != 0 {
            return corrupt("unsupported field");
        }
        let count = |field: u32| usize::from(fields & field != 0);
        let index_size = 1 + count(update_field::WIDE_INDICES);
        if fields & update_field::FRAME != 0 {
            update.frame = self.delta(Field::Frame, usize::from(update.frame), update.frame)?;
            self.plain_bytes(history, index_size - 1)?;
        }
        let (origin, angle) = if (1..=32).contains(&number) {
            (Field::PlayerOrigin, Field::PlayerAngle)
        } else {
            (Field::EntityOrigin, Field::EntityAngle)
        };
        for (axis, track) in update.tracks[..3].iter_mut().enumerate() {
            let is_sent = fields & update_field::ORIGINS[axis] != 0;
            let change = track.velocity;
            self.axis(track, origin, axis, coord_size, is_sent, change)?;
        }
        let has_prediction = fields & update_field::PREDICTION != 0;
        let angle_size = if has_prediction { 2 } else { angle_size };
        for axis in [0, 2, 1] {
            let is_sent = fields & update_field::ANGLES[axis] != 0;
            let track = &mut update.tracks[3 + axis];
            self.axis(track, angle, axis, angle_size, is_sent, 0)?;
        }
        self.plain_bytes(history, effects_size(fields))?;
        if has_prediction {
            self.prediction(update, history)?;
        }
        let fixed_len = (count(update_field::MODEL) + count(update_field::SKIN)) * index_size
            + (fields & update_field::ONE_BYTE).count_ones() as usize
            + 2 * count(update_field::SOLID);
        self.plain_bytes(history, fixed_len)?;
        if fields & update_field::DRAW_FLAGS != 0 {
            let has_light = has_light(self.byte(Field::UpdateExtra, 1)?);
            self.plain_bytes(history, usize::from(has_light))?;
        }
        if fields & update_field::TAG != 0 {
            self.plain_bytes(history, 1)?;
            let is_long = is_long(self.byte(Field::UpdateExtra, 2)?);
            self.plain_bytes(history, 1 + usize::from(is_long))?;
        }
        self.plain_bytes(history, 10 * count(update_field::LIGHT))?;
        if fields & update_field::TRAIL != 0 {
            self.plain_bytes(history, 1)?;
            let has_emitter = is_long(self.byte(Field::UpdateExtra, 3)?);
            self.plain_bytes(history, 2 * usize::from(has_emitter))?;
        }
        self.plain_bytes(history, tail_len(fields, index_size))
    }

    fn prediction(&mut self, update: &mut Update, history: &mut u16) -> Result<()> {
        let flags = self.update_byte(update, UpdateByte::Flags as usize)?;
        for index in 0..UpdateByte::Flags as usize {
            if flags & (1 << (index / 2)) != 0 {
                self.update_byte(update, index)?;
            }
        }
        if flags & prediction_flag::MOVE_TYPE != 0 {
            self.update_byte(update, UpdateByte::MoveType as usize)?;
        }
        for (axis, track) in update.speeds.iter_mut().enumerate() {
            let is_sent = flags & prediction_flag::SPEEDS[axis] != 0;
            let change = track.velocity;
            self.axis(track, Field::Speed, axis, 2, is_sent, change)?;
        }
        if flags & prediction_flag::MSEC != 0 {
            self.update_byte(update, UpdateByte::Msec as usize)?;
        }
        let has_long_frame = flags & prediction_flag::WEAPON_FRAME != 0
            && is_long(self.update_byte(update, UpdateByte::WeaponFrame as usize)?);
        self.plain_bytes(history, usize::from(has_long_frame))
    }

    fn update_byte(&mut self, update: &mut Update, index: usize) -> Result<u8> {
        let byte = &mut update.bytes[index];
        *byte = self.byte(Field::UpdateByte, 256 * index + usize::from(*byte))?;
        Ok(*byte)
    }

    fn usercmd(&mut self, state: &mut State) -> Result<()> {
        self.take(6)?.copy_from_slice(&USERCMD_HEADER);
        let number = self.byte(Field::User, state.last_user)?;
        state.last_user = ((state.last_user << 5) | usize::from(number & 31)) & 1023;
        let user = &mut state.users[usize::from(number)];
        for (index, byte) in user.fields.iter_mut().enumerate() {
            if index == 2 {
                for (axis, track) in user.angles.iter_mut().enumerate() {
                    self.axis(track, Field::UserAngle, axis, 4, true, track.velocity)?;
                }
            }
            *byte = self.byte(Field::UserByte, index * 256 + usize::from(*byte))?;
        }
        Ok(())
    }

    fn axis(
        &mut self,
        track: &mut Track,
        field: Field,
        axis: usize,
        size: usize,
        is_sent: bool,
        delta: i32,
    ) -> Result<()> {
        if !is_sent {
            track.velocity = 0;
            track.residual = 0;
            return Ok(());
        }
        let context = (axis * 16 + velocity_bit_length(track.velocity)) * 24
            + usize::from(bucket(track.residual).min(23));
        let prediction = track.last.wrapping_add_signed(delta);
        let (value, residual) = self.predicted(field, context, size, prediction)?;
        track.velocity = difference(
            value,
            track.last,
            if matches!(field, Field::UserAngle) {
                2
            } else {
                size
            },
        );
        track.last = value;
        track.residual = residual;
        Ok(())
    }

    fn predicted(
        &mut self,
        field: Field,
        context: usize,
        size: usize,
        prediction: u32,
    ) -> Result<(u32, i32)> {
        let bytes = self.take(size)?;
        let mut source = [0; 4];
        source[..size].copy_from_slice(bytes);
        let mut value = u32::from_le_bytes(source);
        let is_grid = matches!(field, Field::UserAngle);
        if IS_ENCODE && is_grid {
            value = u32::from(grid_from_f32_bits(value).ok_or(Error::Corrupt("usercmd grid"))?);
        }
        let width = if is_grid { 2 } else { size };
        let residual = self
            .coder
            .residual(field, context, difference(value, prediction, width))?;
        if residual != difference(residual.cast_unsigned(), 0, width) {
            return corrupt("residual width");
        }
        let value = prediction.wrapping_add_signed(residual) & (u32::MAX >> (32 - width * 8));
        if !IS_ENCODE {
            let bits = if is_grid {
                grid_to_f32_bits(value as u16)
            } else {
                value
            };
            bytes.copy_from_slice(&bits.to_le_bytes()[..size]);
        }
        Ok((value, residual))
    }

    fn plain(&mut self, state: &mut State, len: usize) -> Result<()> {
        self.plain_bytes(&mut state.history, len)
    }

    fn plain_bytes(&mut self, history: &mut u16, len: usize) -> Result<()> {
        for byte in self.take(len)? {
            *byte = self.coder.symbol(Field::Plain, *history as usize, *byte)?;
            *history = *history << 8 | u16::from(*byte);
        }
        Ok(())
    }

    fn word(&mut self, field: Field, context: usize, size: usize) -> Result<u32> {
        let mut value = 0;
        for index in 0..size {
            value |= u32::from(self.byte(field, context + index)?) << (8 * index);
        }
        Ok(value)
    }

    fn byte(&mut self, field: Field, context: usize) -> Result<u8> {
        self.delta(field, context, 0)
    }

    fn delta(&mut self, field: Field, context: usize, previous: u8) -> Result<u8> {
        let byte = self
            .rest
            .split_off_first_mut()
            .ok_or(Error::Corrupt("byte"))?;
        *byte = self
            .coder
            .symbol(field, context, byte.wrapping_sub(previous))?
            .wrapping_add(previous);
        Ok(*byte)
    }

    fn take(&mut self, len: usize) -> Result<&'a mut [u8]> {
        self.rest
            .split_off_mut(..len)
            .ok_or(Error::Corrupt("field length"))
    }
}

fn difference(value: u32, prediction: u32, size: usize) -> i32 {
    let shift = 32 - size * 8;
    (value.wrapping_sub(prediction) << shift).cast_signed() >> shift
}

fn velocity_bit_length(value: i32) -> usize {
    value.unsigned_abs().bit_width().min(15) as usize
}

const USERCMD_HEADER: [u8; 6] = [23, 0, 0, 0, 1, 0];

const MAX_TEMP_ENTITY_EFFECT: u8 = 13;

const USERCMD_SIZE: usize = 29;

const UPDATE_COUNT: usize = 2048;

mod update_head {
    pub(super) const NUMBER: u16 = (1 << 14) - 1;
    pub(super) const IS_LONG: u16 = 1 << 14;
    pub(super) const IS_REMOVAL: u16 = 1 << 15;
}

mod update_field {
    pub(super) const FRAME: u32 = 1 << 0;
    pub(super) const ORIGIN_XY: u32 = 1 << 1;
    pub(super) const ORIGIN_Z: u32 = 1 << 2;
    pub(super) const ANGLES_XZ: u32 = 1 << 3;
    pub(super) const ANGLE_Y: u32 = 1 << 4;
    pub(super) const EFFECTS: u32 = 1 << 5;
    pub(super) const PREDICTION: u32 = 1 << 6;
    pub(super) const WIDE_INDICES: u32 = 1 << 9;
    pub(super) const MODEL: u32 = 1 << 10;
    pub(super) const SKIN: u32 = 1 << 11;
    pub(super) const COLOR_MAP: u32 = 1 << 12;
    pub(super) const SOLID: u32 = 1 << 13;
    pub(super) const FLAGS: u32 = 1 << 14;
    pub(super) const ALPHA: u32 = 1 << 16;
    pub(super) const SCALE: u32 = 1 << 17;
    pub(super) const BONES: u32 = 1 << 18;
    pub(super) const DRAW_FLAGS: u32 = 1 << 19;
    pub(super) const TAG: u32 = 1 << 20;
    pub(super) const LIGHT: u32 = 1 << 21;
    pub(super) const TRAIL: u32 = 1 << 22;
    pub(super) const COLOR_MOD: u32 = 1 << 24;
    pub(super) const GLOW: u32 = 1 << 25;
    pub(super) const FATNESS: u32 = 1 << 26;
    pub(super) const MODEL_2: u32 = 1 << 27;
    pub(super) const GRAVITY: u32 = 1 << 28;
    pub(super) const WIDE_EFFECTS: u32 = 1 << 29;

    /// By axis.
    pub(super) const ORIGINS: [u32; 3] = [ORIGIN_XY, ORIGIN_XY, ORIGIN_Z];
    pub(super) const ANGLES: [u32; 3] = [ANGLES_XZ, ANGLE_Y, ANGLES_XZ];
    pub(super) const ONE_BYTE: u32 = COLOR_MAP | FLAGS | ALPHA | SCALE;
    /// Bone data and two bits without a layout.
    pub(super) const UNSIZED: u32 = BONES | (1 << 30) | (1 << 31);
}

mod prediction_flag {
    pub(super) const MOVES: u8 = (1 << 3) - 1;
    pub(super) const MOVE_TYPE: u8 = 1 << 3;
    pub(super) const SPEED_XY: u8 = 1 << 4;
    pub(super) const SPEED_Z: u8 = 1 << 5;
    pub(super) const MSEC: u8 = 1 << 6;
    /// By axis.
    pub(super) const SPEEDS: [u8; 3] = [SPEED_XY, SPEED_XY, SPEED_Z];
    pub(super) const WEAPON_FRAME: u8 = 1 << 7;
}

/// Model, skin, effects, weapon frame: plain bytes after the axes.
const PLAYER_EXTRA_FLAGS: u16 = (1 << 6) | (1 << 7) | (1 << 10) | (1 << 11);

/// FORMAT.md 5.3: the next command if its whole layout fits in `rest`, the unread
/// bytes of the payload, and passes its tests; else 255.
fn next_command(rest: &[u8], kind: usize, state: &State) -> u8 {
    let Some(&command) = rest.first() else {
        return 0;
    };
    let len = if kind == 7 {
        is_usercmd(rest).then_some(USERCMD_SIZE)
    } else {
        command_len(rest, state)
    };
    match len {
        Some(len) if len <= rest.len() => {
            if kind == 7 {
                1
            } else {
                command
            }
        }
        _ => 255,
    }
}

fn is_usercmd(rest: &[u8]) -> bool {
    rest.len() >= USERCMD_SIZE
        && rest.starts_with(&USERCMD_HEADER)
        && rest[9..21]
            .as_chunks::<4>()
            .0
            .iter()
            .all(|bits| grid_from_f32_bits(u32::from_le_bytes(*bits)).is_some())
}

/// The length of the command at the start of `rest` with its body, as the walk reads it;
/// `None` for an unknown command, a failed test or a packet that runs past `rest`.
fn command_len(rest: &[u8], state: &State) -> Option<usize> {
    let (coord_size, angle_size) = (state.coord_size, state.angle_size);
    let (&command, body) = rest.split_first()?;
    let body_len = match command {
        SVC_PLAYER_INFO => {
            let flags = u16::from_le_bytes([*body.get(1)?, *body.get(2)?]);
            4 + (flags & 7).count_ones() as usize * coord_size
                + (flags & 0o70).count_ones() as usize * 2
                + (flags & PLAYER_EXTRA_FLAGS).count_ones() as usize
        }
        SVC_PACKET_ENTITIES | 48 => {
            entities_len(body, usize::from(command == 48), coord_size, angle_size)?
        }
        6 => 3 + (body.get(1)? >> 6).count_ones() as usize + 3 * coord_size,
        SVC_TEMP_ENTITY => {
            let beam_len = match *body.first()? {
                2 | 12 => 1,
                5 | 6 | 9 => 2 + 3 * coord_size,
                0..=MAX_TEMP_ENTITY_EFFECT => 0,
                _ => return None,
            };
            1 + beam_len + 3 * coord_size
        }
        SVC_ENTITY_UPDATES if state.updates.is_some() => updates_len(body, coord_size, angle_size)?,
        _ => fixed_body_len(command, coord_size)?,
    };
    Some(1 + body_len)
}

/// FORMAT.md 7.2: the bytes of the updates from `position` through the terminator.
fn entities_len(
    body: &[u8],
    mut position: usize,
    coord_size: usize,
    angle_size: usize,
) -> Option<usize> {
    loop {
        let mut flags = u16::from_le_bytes([*body.get(position)?, *body.get(position + 1)?]);
        position += 2;
        if flags == 0 {
            return Some(position);
        }
        flags &= !511;
        if flags & (1 << 15) != 0 {
            flags |= u16::from(*body.get(position)?);
            position += 1;
        }
        let mut more = 0u16;
        if flags & (1 << 7) != 0 {
            more = u16::from(*body.get(position)?);
            position += 1;
            if more & (1 << 7) != 0 {
                more |= u16::from(*body.get(position)?) << 8;
                position += 1;
            }
        }
        let model_len = if flags & (1 << 2) != 0 {
            1
        } else {
            2 * usize::from(more & (1 << 3) != 0)
        };
        position += model_len
            + (flags & ((1 << 13) | (7 << 3))).count_ones() as usize
            + (flags & (7 << 9)).count_ones() as usize * coord_size
            + (flags & ((1 << 12) | 3)).count_ones() as usize * angle_size
            + (more & 7).count_ones() as usize
            + 3 * usize::from(more & (1 << 10) != 0);
    }
}

/// FORMAT.md 7.5: the bytes of the time and the records through the terminator.
fn updates_len(body: &[u8], coord_size: usize, angle_size: usize) -> Option<usize> {
    const TIME_SIZE: usize = 4;
    let mut position = TIME_SIZE;
    loop {
        let head = u16::from_le_bytes([*body.get(position)?, *body.get(position + 1)?]);
        position += 2;
        if head == 0 {
            return Some(position);
        }
        position += usize::from(head & update_head::IS_LONG != 0);
        if head & update_head::IS_REMOVAL == 0 {
            position += update_len(body.get(position..)?, coord_size, angle_size)?;
        }
    }
}

fn update_len(record: &[u8], coord_size: usize, angle_size: usize) -> Option<usize> {
    let mut position = 0;
    let mut fields = 0u32;
    for index in 0..4 {
        let is_chained = index == 0 || fields & (1 << (8 * index - 1)) != 0;
        if !is_chained {
            break;
        }
        fields |= u32::from(*record.get(position)?) << (8 * index);
        position += 1;
    }
    if fields & update_field::UNSIZED != 0 {
        return None;
    }
    let count = |field: u32| usize::from(fields & field != 0);
    let index_size = 1 + count(update_field::WIDE_INDICES);
    let has_prediction = fields & update_field::PREDICTION != 0;
    let angle_size = if has_prediction { 2 } else { angle_size };
    position += count(update_field::FRAME) * index_size
        + (2 * count(update_field::ORIGIN_XY) + count(update_field::ORIGIN_Z)) * coord_size
        + (2 * count(update_field::ANGLES_XZ) + count(update_field::ANGLE_Y)) * angle_size
        + effects_size(fields);
    if has_prediction {
        position += prediction_len(record.get(position..)?)?;
    }
    position += (count(update_field::MODEL) + count(update_field::SKIN)) * index_size
        + (fields & update_field::ONE_BYTE).count_ones() as usize
        + 2 * count(update_field::SOLID);
    if fields & update_field::DRAW_FLAGS != 0 {
        position += 1 + usize::from(has_light(*record.get(position)?));
    }
    if fields & update_field::TAG != 0 {
        position += 3 + usize::from(is_long(*record.get(position + 1)?));
    }
    position += 10 * count(update_field::LIGHT);
    if fields & update_field::TRAIL != 0 {
        position += 2 + 2 * usize::from(is_long(*record.get(position + 1)?));
    }
    Some(position + tail_len(fields, index_size))
}

fn prediction_len(block: &[u8]) -> Option<usize> {
    let flags = *block.first()?;
    let count = |flag: u8| usize::from(flags & flag != 0);
    let len = 1
        + 2 * (flags & prediction_flag::MOVES).count_ones() as usize
        + count(prediction_flag::MOVE_TYPE)
        + 4 * count(prediction_flag::SPEED_XY)
        + 2 * count(prediction_flag::SPEED_Z)
        + count(prediction_flag::MSEC);
    if flags & prediction_flag::WEAPON_FRAME == 0 {
        return Some(len);
    }
    Some(len + 1 + usize::from(is_long(*block.get(len)?)))
}

fn effects_size(fields: u32) -> usize {
    match (
        fields & update_field::EFFECTS != 0,
        fields & update_field::WIDE_EFFECTS != 0,
    ) {
        (false, false) => 0,
        (true, false) => 1,
        (false, true) => 2,
        (true, true) => 4,
    }
}

/// The plain bytes that end a record.
fn tail_len(fields: u32, index_size: usize) -> usize {
    let count = |field: u32| usize::from(fields & field != 0);
    3 * count(update_field::COLOR_MOD)
        + 5 * count(update_field::GLOW)
        + count(update_field::FATNESS)
        + count(update_field::MODEL_2) * index_size
        + 2 * count(update_field::GRAVITY)
}

fn has_light(draw_flags: u8) -> bool {
    draw_flags & 7 >= 6
}

/// The top bit of a byte announces one more byte, or an emitter after a trail.
fn is_long(byte: u8) -> bool {
    byte & (1 << 7) != 0
}

/// FORMAT.md 5.4: the commands with a body of fixed length, all plain bytes but 3.
fn fixed_body_len(command: u8, coord_size: usize) -> Option<usize> {
    match command {
        1 | 27 | 28 | 34 | 35 => Some(0),
        24 | 32 | 44 => Some(1),
        3 | 39 | 53 => Some(2),
        14 | 36 => Some(3),
        37 | 38 => Some(5),
        19 => Some(2 + 3 * coord_size),
        _ => None,
    }
}
