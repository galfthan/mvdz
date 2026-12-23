//! Both directions walk a mutable segment. Encoding proposes symbols from
//! the bytes ahead. Decoding fills those bytes from the same contexts.

use crate::error::{Error, Result, corrupt};
use crate::math::{bucket, grid_from_f32_bits, grid_to_f32_bits};
use crate::protocol::{
    DEM_MULTIPLE, DEM_SET, SVC_PACKET_ENTITIES, SVC_PLAYER_INFO, SVC_TEMP_ENTITY,
};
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
                next_command(&self.rest[..len], kind, state.coord_size, state.angle_size)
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
        for byte in self.take(len)? {
            *byte = self
                .coder
                .symbol(Field::Plain, state.history as usize, *byte)?;
            state.history = state.history << 8 | u16::from(*byte);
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

/// Model, skin, effects, weapon frame: plain bytes after the axes.
const PLAYER_EXTRA_FLAGS: u16 = (1 << 6) | (1 << 7) | (1 << 10) | (1 << 11);

/// FORMAT.md 5.3: the next command if its whole layout fits in `rest`, the unread
/// bytes of the payload, and passes its tests; else 255.
fn next_command(rest: &[u8], kind: usize, coord_size: usize, angle_size: usize) -> u8 {
    let Some(&command) = rest.first() else {
        return 0;
    };
    let len = if kind == 7 {
        is_usercmd(rest).then_some(USERCMD_SIZE)
    } else {
        command_len(rest, coord_size, angle_size)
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
fn command_len(rest: &[u8], coord_size: usize, angle_size: usize) -> Option<usize> {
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
