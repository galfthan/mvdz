//! Both directions walk a mutable segment. Encoding proposes symbols from
//! the bytes ahead. Decoding fills those bytes from the same contexts.

use crate::error::{Error, Result, corrupt};
use crate::math::{bucket, grid_from_f32_bits, grid_to_f32_bits};
use crate::protocol::{DEM_MULTIPLE, DEM_SET, SVC_PACKET_ENTITIES, SVC_PLAYER_INFO};
use crate::range::{Coder, Field};

pub(crate) fn walk<const IS_ENCODE: bool>(
    raw: &mut [u8],
    mode: u8,
    coder: &mut Coder<'_, IS_ENCODE>,
) -> Result<()> {
    let mut state = State {
        follower: vec![0; 513],
        bits_history: vec![0; 256],
        players: vec![Player::default(); 256],
        entities: vec![Entity::default(); 512],
        users: vec![User::default(); 256],
        stats: vec![[0; 256]; 32],
        coord_size: if mode == 0 { 2 } else { 4 },
        angle_size: if mode == 2 { 2 } else { 1 },
        ..State::default()
    };
    let mut input = raw;
    let mut last_type = 0;
    let mut last_time = 0;
    while !input.is_empty() {
        let mut frame = Walk { rest: input, coder };
        last_time = frame.byte(
            Field::Time,
            usize::from(last_type) + 256 * usize::from(last_time & 15),
        )?;
        last_type = frame.byte(
            Field::Type,
            usize::from(last_type) + 256 * usize::from(last_time != 0),
        )?;
        state.time += i32::from(last_time);
        let kind = last_type & 7;
        if kind == DEM_SET {
            frame.plain(&mut state, 8)?;
            input = frame.rest;
            continue;
        }
        if !(1..=6).contains(&kind) {
            return corrupt("frame type");
        }
        let is_hidden = kind == DEM_MULTIPLE && frame.word(Field::Mask, 0, 4)? == 0;
        let kind = if is_hidden { 7 } else { usize::from(kind) };
        let length = frame.take(4)?;
        let limit = if IS_ENCODE {
            let len = u32::from_le_bytes([length[0], length[1], length[2], length[3]]);
            frame
                .rest
                .len()
                .checked_sub(len as usize)
                .ok_or(Error::Corrupt("payload length"))?
        } else {
            0
        };
        let before = frame.rest.len();
        frame.payload(&mut state, kind, usize::from(last_type >> 3), limit)?;
        if IS_ENCODE && frame.rest.len() != limit {
            return corrupt("short command");
        }
        let len = before - frame.rest.len();
        length.copy_from_slice(&(len as u32).to_le_bytes());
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
    history: u32,
    point: [u32; 3],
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
                next_command(&self.rest[..len], kind)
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
                23 => self.temp_entity(state)?,
                1 | 27 | 28 | 34 | 35 => {}
                14 | 36 => self.plain(state, 3)?,
                19 => self.plain(state, 2 + 3 * state.coord_size)?,
                24 | 32 | 44 => self.plain(state, 1)?,
                37 | 38 => self.plain(state, 5)?,
                39 | 53 => self.plain(state, 2)?,
                _ => return corrupt("command"),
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
            if size == 2 && player.interval != 0 && player.interval != interval {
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
        let extra = (flags & ((1 << 6) | (1 << 7) | (1 << 10) | (1 << 11))).count_ones();
        self.plain(state, extra as usize)
    }

    fn entities(&mut self, state: &mut State) -> Result<()> {
        let mut previous = 512;
        loop {
            let last = &mut state.follower[previous];
            let low = self.delta(Field::Gap, usize::from(*last), previous as u8)?;
            *last = low.wrapping_sub(previous as u8);
            let high = self.byte(
                Field::Bits,
                usize::from(state.bits_history[usize::from(low)]) + 256 * usize::from(low == 0),
            )?;
            let word = u16::from_le_bytes([low, high]);
            if word == 0 {
                return Ok(());
            }
            let number = usize::from(word & 511);
            previous = number;
            state.bits_history[usize::from(low)] = high;
            let mut bits = word & !511;
            if bits & (1 << 15) != 0 {
                bits |= u16::from(self.byte(Field::More, usize::from(high))?);
            }
            let mut more = 0u16;
            if bits & (1 << 7) != 0 {
                more = u16::from(self.byte(Field::More, 256)?);
                if more & (1 << 7) != 0 {
                    more |= u16::from(self.byte(Field::More, 257)?) << 8;
                }
            }
            if bits & (1 << 2) != 0 {
                self.plain(state, 1)?;
            } else if more & (1 << 3) != 0 {
                self.plain(state, 2)?;
            }
            if bits & (1 << 13) != 0 {
                let frame = &mut state.entities[number].frame;
                *frame = self.delta(Field::EntityFrame, 0, *frame)?;
            }
            self.plain(state, ((bits >> 3) & 7).count_ones() as usize)?;
            let entity = &mut state.entities[number];
            for (axis, angle_bit) in [0, 12, 1].into_iter().enumerate() {
                let origin = &mut entity.tracks[axis];
                self.axis(
                    origin,
                    Field::EntityOrigin,
                    axis,
                    state.coord_size,
                    bits & (1 << (9 + axis)) != 0,
                    origin.velocity,
                )?;
                let angle = &mut entity.tracks[axis + 3];
                self.axis(
                    angle,
                    Field::EntityAngle,
                    axis,
                    state.angle_size,
                    bits & (1 << angle_bit) != 0,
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
            self.value(
                Field::SoundOrigin,
                usize::from(sound),
                state.coord_size,
                track.last,
            )?;
        }
        Ok(())
    }

    fn temp_entity(&mut self, state: &mut State) -> Result<()> {
        let kind = self.byte(Field::Kind, 0)?;
        if kind > 13 {
            return corrupt("unsupported field");
        }
        if matches!(kind, 2 | 12) {
            self.plain(state, 1)?;
        }
        if matches!(kind, 5 | 6 | 9) {
            let number = self.word(Field::Channel, 2, 2)? as usize;
            for (axis, coord) in state.point.iter_mut().enumerate() {
                let prediction = if (1..=32).contains(&number) {
                    state.players[number - 1].tracks[axis].last
                } else {
                    0
                };
                *coord = self
                    .value(Field::TempOrigin, 0, state.coord_size, prediction)?
                    .0;
            }
        }
        for coord in &mut state.point {
            *coord = self
                .value(
                    Field::TempOrigin,
                    usize::from(kind) + 1,
                    state.coord_size,
                    *coord,
                )?
                .0;
        }
        Ok(())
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
        let context =
            (axis * 16 + width(track.velocity)) * 24 + usize::from(bucket(track.residual).min(23));
        let prediction = track.last.wrapping_add_signed(delta);
        let (value, residual) = self.value(field, context, size, prediction)?;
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

    fn value(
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
        for byte in self.take(len)? {
            *byte = self
                .coder
                .symbol(Field::Plain, state.history as usize, *byte)?;
            state.history = state.history << 8 | u32::from(*byte);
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

fn width(value: i32) -> usize {
    value.unsigned_abs().bit_width().min(15) as usize
}

const USERCMD_HEADER: [u8; 6] = [23, 0, 0, 0, 1, 0];

fn next_command(rest: &[u8], kind: usize) -> u8 {
    let Some(&command) = rest.first() else {
        return 0;
    };
    if kind == 7 {
        let is_usercmd = rest.len() >= 29
            && rest.starts_with(&USERCMD_HEADER)
            && rest[9..21]
                .as_chunks::<4>()
                .0
                .iter()
                .all(|bits| grid_from_f32_bits(u32::from_le_bytes(*bits)).is_some());
        return if is_usercmd { 1 } else { 255 };
    }
    match command {
        1 | 3 | 6 | 14 | 19 | 23 | 24 | 27 | 28 | 32 | 34..=39 | 42 | 44 | 47 | 48 | 53 => command,
        _ => 255,
    }
}
