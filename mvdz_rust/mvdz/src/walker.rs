//! The walker, one routine both ways: every field of a segment in demo order, the numeric
//! ones as residuals against the predictions of `numeric.rs`. Decode writes the segment from
//! the streams. Encode reads the segment: every symbol is proposed from the bytes ahead of
//! the cursor, and a payload the walk does not end where its length says fails.

use crate::math::{byte_residual_bucket, clamped_bucket, grid_from_f32_bits, grid_to_f32_bits};
use crate::numeric::{AxisTrack, time_deltas};
use crate::protocol::{
    DEM_ALL, DEM_MULTIPLE, DEM_READ, DEM_SET, DEM_SINGLE, DEM_STATS, DF_ANGLES, DF_EFFECTS,
    DF_MODEL, DF_ORIGIN, DF_SKIN_NUM, DF_WEAPON_FRAME, ENTITY_ANGLE_BITS, ENTITY_ORIGIN_BITS,
    FTE_PEXT_COLOR_MOD, FTE_PEXT_TRANS, ProtocolState, SND_ATTENUATION, SND_VOLUME,
    SVC_DELTA_PACKET_ENTITIES, SVC_FTE_SPAWN_BASELINE_2, SVC_FTE_SPAWN_STATIC_2,
    SVC_PACKET_ENTITIES, SVC_PLAYER_INFO, SVC_SERVER_DATA, SVC_SOUND, SVC_TEMP_ENTITY,
    SVC_UPDATE_STAT, TE_BLOOD, TE_GUNSHOT, TE_LIGHTNING_1, TE_LIGHTNING_2, TE_LIGHTNING_3,
    U_COLOR_MAP, U_EFFECTS, U_FRAME, U_FTE_COLOR_MOD, U_FTE_ENTITY_DBL, U_FTE_ENTITY_DBL_2,
    U_FTE_EVEN_MORE, U_FTE_FATNESS, U_FTE_MODEL_DBL, U_FTE_SCALE, U_FTE_TRANS, U_FTE_YET_MORE,
    U_MODEL, U_MORE_BITS, U_SKIN,
};
use crate::segment::Streams;
use crate::streams::{
    COMMAND, ENTITY_ANGLE, ENTITY_BITS, ENTITY_FLOAT_ORIGIN, ENTITY_FRAME, ENTITY_GAP,
    ENTITY_HEADER, ENTITY_MISC, ENTITY_MODEL, ENTITY_MORE, ENTITY_ORIGIN, GENERIC, HIDDEN_MISC,
    MASK, PLAYER_ANGLE, PLAYER_FLAGS, PLAYER_FLOAT_ORIGIN, PLAYER_FRAME, PLAYER_MISC,
    PLAYER_NUMBER, PLAYER_ORIGIN, PLAYER_WEAPON_FRAME, RAW, SET, SOUND_CHANNEL, SOUND_FLOAT,
    SOUND_MISC, SOUND_NUMBER, SOUND_ORIGIN, STAT_INDEX, STAT_VALUE, TAIL, TEMP_ENTITY_FLOAT,
    TEMP_ENTITY_MISC, TEMP_ENTITY_ORIGIN, TEMP_ENTITY_TYPE, TIME, TYPE, USERCMD, USERCMD_ANGLE,
};

const MVD_HIDDEN_USERCMD: u16 = 1;
const HIDDEN_USERCMD_SIZE: u32 = 23;
const HIDDEN_USERCMD_COMMAND: u8 = 2;

#[derive(Debug)]
pub(crate) struct SegmentWalker<'a, const IS_ENCODE: bool> {
    io: SegmentIo<'a, IS_ENCODE>,
    protocol: ProtocolState,
    players: Box<[PlayerState; 256]>,
    entities: Box<[EntityState; 2048]>,
    stats: Box<[[u8; 256]; 32]>,
    temp_entity_last: [u16; 3],
    time: u32,
    target: u8,
    last_type: u8,
    previous_command: u8,
    last_time_byte: u8,
    first_command_by_type: [u8; 8],
    stat_previous_index: u8,
    last_header: u8,
    previous_temp_entity: u8,
    usercmd_previous_players: [u8; 2],
    usercmds: Box<[UsercmdState; 256]>,
}

impl<'a, const IS_ENCODE: bool> SegmentWalker<'a, IS_ENCODE> {
    #[expect(
        clippy::large_stack_arrays,
        reason = "fixed-size tables keep byte-indexed lookups free of bounds checks"
    )]
    pub(crate) fn new(io: SegmentIo<'a, IS_ENCODE>, protocol: ProtocolState) -> Self {
        SegmentWalker {
            io,
            protocol,
            players: Box::new([PlayerState::default(); 256]),
            entities: Box::new([EntityState::default(); 2048]),
            stats: Box::new([[0u8; 256]; 32]),
            temp_entity_last: [0; 3],
            time: 0,
            target: 0,
            last_type: 0,
            previous_command: 0,
            last_time_byte: 0,
            first_command_by_type: [0; 8],
            stat_previous_index: 255,
            last_header: 0,
            previous_temp_entity: 0,
            usercmd_previous_players: [0; 2],
            usercmds: Box::new([UsercmdState::default(); 256]),
        }
    }

    /// `tail`: the bytes after the last whole frame, all of the `TAIL` blob stream.
    pub(crate) fn run(&mut self, tail: usize) -> usize {
        let Some(stop) = self.io.segment().len().checked_sub(tail) else {
            self.io.has_error = true;
            return 0;
        };
        while !self.io.has_error && self.io.position < stop {
            let start = self.io.position;
            self.frame();
            if self.io.has_error {
                return start;
            }
        }
        if self.io.position != stop {
            self.io.has_error = true;
        }
        self.io.copy_blob(TAIL, tail);
        stop
    }

    /// The streams and the protocol at the end of the segment; `None` after an error.
    pub(crate) fn finish(self) -> Option<(Streams<'a, IS_ENCODE>, ProtocolState)> {
        if self.io.has_error {
            return None;
        }
        Some((self.io.streams, self.protocol))
    }

    fn frame(&mut self) {
        let last_type = u32::from(self.last_type);
        let time_byte = self
            .io
            .code_symbol(TIME, last_type | u32::from(self.last_time_byte) << 8);
        self.last_time_byte = time_byte;
        self.time = self.time.wrapping_add(u32::from(time_byte));
        let frame_type = self
            .io
            .code_symbol(TYPE, last_type | u32::from(time_byte) << 8);
        self.last_type = frame_type;
        self.target = frame_type >> 3;
        match frame_type & 7 {
            DEM_SET => self.io.copy_blob(SET, 8),
            DEM_MULTIPLE => {
                let mask = self.io.code_blob_bytes(MASK, 4);
                self.length_prefixed(frame_type, mask == 0);
            }
            DEM_READ | DEM_SINGLE | DEM_STATS | DEM_ALL => self.length_prefixed(frame_type, false),
            _ => self.io.has_error = true,
        }
    }

    fn length_prefixed(&mut self, frame_type: u8, is_hidden: bool) {
        let Some(offset) = self.io.start_payload() else {
            return;
        };
        self.payload(frame_type, is_hidden);
        self.io.end_payload(offset);
    }

    /// A hidden payload has blocks for commands, under the frame type 7 no frame has.
    fn payload(&mut self, frame_type: u8, is_hidden: bool) {
        const HIDDEN_TYPE_INDEX: usize = 7;
        self.previous_command = 0;
        self.stat_previous_index = 255;
        let type_index = if is_hidden {
            HIDDEN_TYPE_INDEX
        } else {
            (frame_type & 7) as usize
        };
        let first = u32::from(self.first_command_by_type[type_index]);
        self.first_command_by_type[type_index] = 255;
        let mut command_index = 0u32;
        while !self.io.has_error {
            if command_index == 1 {
                self.first_command_by_type[type_index] = self.previous_command;
            }
            let context = u32::from(self.previous_command & 31)
                | command_index.min(15) << 5
                | (first & 15) << 9
                | (type_index as u32) << 13;
            let source_command = if is_hidden {
                self.io.source_hidden_command()
            } else {
                self.io.source_command(&self.protocol)
            };
            let command = self.io.symbol(COMMAND, context, source_command);
            match command {
                255 => return,
                0 => self.copy_command_body(RAW, 0),
                _ if is_hidden => self.hidden_block(command),
                _ => {
                    self.io.write(command);
                    self.command(command);
                }
            }
            self.previous_command = command;
            command_index += 1;
        }
    }

    /// A command without a layout of its own: the length of its body in three bytes, then
    /// the body. Only the encoder sizes it.
    fn copy_command_body(&mut self, stream: usize, command: u8) {
        let source_len = if command == 0 {
            self.io.payload_rest().len() as u32
        } else {
            self.io.source_command_body_len(&self.protocol, command)
        };
        let mut len = 0u32;
        for (index, source_byte) in source_len.to_le_bytes().into_iter().take(3).enumerate() {
            let context = (index as u32) << 8 | u32::from(command);
            len |= u32::from(self.io.symbol(COMMAND, context, source_byte)) << (8 * index);
        }
        self.io.copy_blob(stream, len as usize);
    }

    fn command(&mut self, command: u8) {
        match command {
            SVC_PLAYER_INFO => self.player_info(),
            SVC_FTE_SPAWN_STATIC_2 | SVC_FTE_SPAWN_BASELINE_2 => {
                let word = self.io.code_blob_bytes(GENERIC + command as usize, 2);
                self.entity_delta(word);
            }
            SVC_PACKET_ENTITIES | SVC_DELTA_PACKET_ENTITIES => {
                self.packet_entities(command == SVC_DELTA_PACKET_ENTITIES);
            }
            SVC_UPDATE_STAT => {
                let player = (self.target & 31) as usize;
                let stat = self
                    .io
                    .code_symbol(STAT_INDEX, u32::from(self.stat_previous_index));
                self.stat_previous_index = stat;
                let value = &mut self.stats[player][stat as usize];
                *value = self
                    .io
                    .code_symbol_residual(STAT_VALUE, u32::from(stat), *value);
            }
            SVC_SOUND => self.sound(),
            SVC_TEMP_ENTITY => self.temp_entity(),
            SVC_SERVER_DATA => {
                let start = self.io.position;
                self.copy_command_body(GENERIC + usize::from(SVC_SERVER_DATA), SVC_SERVER_DATA);
                if !self.io.has_error {
                    self.protocol
                        .observe_server_data(self.io.walked_since(start));
                }
            }
            _ => self.copy_command_body(GENERIC + command as usize, command),
        }
    }

    fn player_info(&mut self) {
        const DF_DEAD: u16 = 1 << 8;
        const DF_GIB: u16 = 1 << 9;
        const MAX_FRAME_AGE: u8 = 15;
        let number = self.io.code_blob_byte(PLAYER_NUMBER);
        let player = &mut self.players[number as usize];
        let flags = self.io.player_info_flags(player.flags);
        let frame = self.io.code_symbol_residual(
            PLAYER_FRAME,
            u32::from(player.frame)
                | u32::from(flags & (DF_DEAD | DF_GIB))
                | u32::from(player.frame_age) << 10,
            player.frame,
        );
        player.frame_age = if frame == player.frame {
            (player.frame_age + 1).min(MAX_FRAME_AGE)
        } else {
            0
        };
        let has_float_coords = self.protocol.has_float_coords();
        self.io
            .player_origins_and_angles(player, flags, self.time, has_float_coords);
        if flags & DF_MODEL != 0 {
            self.io.code_blob_byte(PLAYER_MISC);
        }
        if flags & DF_SKIN_NUM != 0 {
            self.io.code_blob_byte(PLAYER_MISC);
        }
        if flags & DF_EFFECTS != 0 {
            self.io.code_blob_byte(PLAYER_MISC);
        }
        if flags & DF_WEAPON_FRAME != 0 {
            player.weapon_frame = self.io.code_symbol_residual(
                PLAYER_WEAPON_FRAME,
                u32::from(player.weapon_frame),
                player.weapon_frame,
            );
        }
        player.flags = flags;
        player.frame = frame;
    }

    fn packet_entities(&mut self, is_delta: bool) {
        if is_delta {
            let header = self.io.code_blob_residual(ENTITY_HEADER, self.last_header);
            self.last_header = header;
        }
        let mut previous_number: i32 = -1;
        while !self.io.has_error {
            let source_word = self.io.peek_u16();
            // a word of 0 ends the packet
            let source_gap = if source_word == 0 {
                0
            } else {
                ((i32::from(source_word & 511) - previous_number - 1) & 511) + 1
            };
            let gap = i32::from(self.entity_gap(source_gap.cast_unsigned() as u16));
            if gap == 0 {
                self.io.write_u16(0);
                break;
            }
            let number = ((previous_number + gap) & 511).cast_unsigned() as usize;
            let entity = &self.entities[number];
            let bits = self.io.symbol(
                ENTITY_BITS,
                u32::from(entity.bits) | u32::from(entity.model) << 7,
                (source_word >> 9) as u8 ^ entity.bits,
            ) ^ entity.bits;
            let word = u16::from(bits) << 9 | number as u16;
            if word == 0 {
                // a word of zero would end the packet; the encoder never emits it
                self.io.has_error = true;
                break;
            }
            self.io.write_u16(word);
            previous_number = i32::from(word & 511);
            self.entities[number].bits = (word >> 9) as u8;
            self.entity_delta(u32::from(word));
        }
    }

    fn entity_gap(&mut self, gap: u16) -> u16 {
        let is_escaped = gap >= 255;
        let first = self
            .io
            .blob_byte(ENTITY_GAP, if is_escaped { 255 } else { gap as u8 });
        if first != 255 {
            return u16::from(first);
        }
        let [low, high] = gap.to_le_bytes();
        u16::from_le_bytes([
            self.io.blob_byte(ENTITY_GAP, low),
            self.io.blob_byte(ENTITY_GAP, high),
        ])
    }

    fn entity_delta(&mut self, word: u32) {
        let mut bits = word & !511;
        let mut more = 0u32;
        let mut number = (word & 511) as usize;
        let previous_model = u32::from(self.entities[number].model);
        if bits & U_MORE_BITS != 0 {
            bits |= u32::from(
                self.io
                    .code_symbol(ENTITY_MORE, (bits >> 9) | previous_model << 8),
            );
        }
        if bits & U_FTE_EVEN_MORE != 0 && self.protocol.fte() != 0 {
            more = u32::from(self.io.code_symbol(ENTITY_MORE, 0x8000));
            if more & U_FTE_YET_MORE != 0 {
                more |= u32::from(self.io.code_symbol(ENTITY_MORE, 0x8001)) << 8;
            }
        }
        if more & U_FTE_ENTITY_DBL != 0 {
            number += 512;
        }
        if more & U_FTE_ENTITY_DBL_2 != 0 {
            number += 1024;
        }
        let entity = &mut self.entities[number];
        if bits & U_MODEL != 0 {
            entity.model = self.io.code_blob_byte(ENTITY_MODEL);
        } else if more & U_FTE_MODEL_DBL != 0 {
            self.io.code_blob_bytes(ENTITY_MODEL, 2);
        }
        let model = u32::from(entity.model);
        if bits & U_FRAME != 0 {
            entity.frame = self.io.code_blob_residual(ENTITY_FRAME, entity.frame);
        }
        if bits & U_COLOR_MAP != 0 {
            self.io.code_blob_byte(ENTITY_MISC);
        }
        if bits & U_SKIN != 0 {
            self.io.code_blob_byte(ENTITY_MISC);
        }
        if bits & U_EFFECTS != 0 {
            self.io.code_blob_byte(ENTITY_MISC);
        }
        let has_float_coords = self.protocol.has_float_coords();
        let entity_bits = ENTITY_ORIGIN_BITS.into_iter().zip(ENTITY_ANGLE_BITS);
        for (axis, (origin_bit, angle_bit)) in entity_bits.enumerate() {
            let is_origin_sent = bits & origin_bit != 0;
            self.io
                .entity_origin(entity, axis, is_origin_sent, has_float_coords);
            if bits & angle_bit != 0 {
                if self.protocol.has_fte_float_coords() {
                    self.io.code_symbol(ENTITY_ANGLE, 3 | model << 7);
                    self.io.code_symbol(ENTITY_ANGLE, 3 | model << 7 | 1 << 15);
                } else {
                    let residual_bucket =
                        u32::from(byte_residual_bucket(entity.angle_residuals[axis]));
                    let angle = self.io.code_symbol_residual(
                        ENTITY_ANGLE,
                        axis as u32 | residual_bucket << 2 | model << 7,
                        entity.angles[axis],
                    );
                    entity.angle_residuals[axis] = angle.wrapping_sub(entity.angles[axis]);
                    entity.angles[axis] = angle;
                }
            }
        }
        if more & U_FTE_TRANS != 0 && self.protocol.fte() & FTE_PEXT_TRANS != 0 {
            self.io.code_blob_byte(ENTITY_MISC);
        }
        if more & U_FTE_SCALE != 0 {
            self.io.code_blob_byte(ENTITY_MISC);
        }
        if more & U_FTE_FATNESS != 0 {
            self.io.code_blob_byte(ENTITY_MISC);
        }
        if more & U_FTE_COLOR_MOD != 0 && self.protocol.fte() & FTE_PEXT_COLOR_MOD != 0 {
            self.io.code_blob_bytes(ENTITY_MISC, 3);
        }
    }

    fn sound(&mut self) {
        let low = u32::from(
            self.io
                .code_symbol(SOUND_CHANNEL, u32::from(self.previous_command)),
        );
        let channel = low | u32::from(self.io.code_symbol(SOUND_CHANNEL, 1 << 8 | low)) << 8;
        if channel & u32::from(SND_VOLUME) != 0 {
            self.io.code_blob_byte(SOUND_MISC);
        }
        if channel & u32::from(SND_ATTENUATION) != 0 {
            self.io.code_blob_byte(SOUND_MISC);
        }
        let entity = ((channel >> 3) & 1023) as usize;
        let sound_number = self
            .io
            .code_symbol(SOUND_NUMBER, (channel & 7) | (entity.min(33) as u32) << 3);
        if self.protocol.coord_size() != 2 {
            self.io.copy_blob(SOUND_FLOAT, 12);
            return;
        }
        let (origin, kind) = if let Some(origin) = self.player_origin(entity) {
            (origin, 1)
        } else {
            (self.entities[entity].origins.map(AxisTrack::last), 2)
        };
        for (axis, prediction) in origin.into_iter().enumerate() {
            let context = axis as u32 | kind << 2 | u32::from(sound_number) << 4;
            self.io.code_u16(SOUND_ORIGIN, context, prediction);
        }
    }

    /// The last 16-bit origin of player `entity` (1-based), if it is one.
    fn player_origin(&self, entity: usize) -> Option<[u16; 3]> {
        (1..=32)
            .contains(&entity)
            .then(|| self.players[entity - 1].origins.map(AxisTrack::last))
    }

    fn temp_entity(&mut self) {
        let kind = self.io.code_symbol(
            TEMP_ENTITY_TYPE,
            u32::from(self.previous_temp_entity)
                | u32::from(self.previous_command == SVC_TEMP_ENTITY) << 8,
        );
        self.previous_temp_entity = kind;
        let coord_size = self.protocol.coord_size();
        if coord_size != 2 {
            match kind {
                TE_LIGHTNING_1 | TE_LIGHTNING_2 | TE_LIGHTNING_3 => {
                    self.io.code_blob_bytes(TEMP_ENTITY_MISC, 2);
                    self.io.copy_blob(TEMP_ENTITY_FLOAT, 6 * coord_size);
                }
                TE_GUNSHOT | TE_BLOOD => {
                    self.io.code_blob_byte(TEMP_ENTITY_MISC);
                    self.io.copy_blob(TEMP_ENTITY_FLOAT, 3 * coord_size);
                }
                _ => self.io.copy_blob(TEMP_ENTITY_FLOAT, 3 * coord_size),
            }
            return;
        }
        let kind_context = u32::from(kind) << 4;
        if matches!(kind, TE_LIGHTNING_1 | TE_LIGHTNING_2 | TE_LIGHTNING_3) {
            const BEAM_START: u32 = 1;
            const BEAM_END: u32 = 2;
            let entity = self.io.code_blob_bytes(TEMP_ENTITY_MISC, 2) as usize;
            let origin = self.player_origin(entity).unwrap_or_default();
            let mut start = [0u16; 3];
            for (axis, prediction) in origin.into_iter().enumerate() {
                let context = axis as u32 | BEAM_START << 2 | kind_context;
                start[axis] = self.io.code_u16(TEMP_ENTITY_ORIGIN, context, prediction).0;
            }
            for (axis, axis_start) in start.into_iter().enumerate() {
                let context = axis as u32 | BEAM_END << 2 | kind_context;
                self.temp_entity_last[axis] =
                    self.io.code_u16(TEMP_ENTITY_ORIGIN, context, axis_start).0;
            }
            return;
        }
        if matches!(kind, TE_GUNSHOT | TE_BLOOD) {
            self.io.code_blob_byte(TEMP_ENTITY_MISC);
        }
        for axis in 0..3 {
            let context = axis as u32 | kind_context;
            self.temp_entity_last[axis] = self
                .io
                .code_u16(TEMP_ENTITY_ORIGIN, context, self.temp_entity_last[axis])
                .0;
        }
    }

    /// A block of a `dem_multiple` with mask 0: [u32 len][u16 type][len bytes]. `command`
    /// 2 is a usercmd block with its angles on the grid, any other a block as it is.
    fn hidden_block(&mut self, command: u8) {
        if command == HIDDEN_USERCMD_COMMAND {
            self.io.write_u32(HIDDEN_USERCMD_SIZE);
            self.io.write_u16(MVD_HIDDEN_USERCMD);
            self.usercmd();
            return;
        }
        let block_len = self.io.code_blob_bytes(HIDDEN_MISC, 4);
        self.io.copy_blob(HIDDEN_MISC, 2);
        self.io.copy_blob(HIDDEN_MISC, block_len as usize);
    }

    /// mvdsv `SV_DebugClientCommand`: player, drop, msec, 3 x f32 angles, 3 x i16 moves,
    /// buttons, impulse. Context kind in bits 12-15.
    fn usercmd(&mut self) {
        let [last_player, second_last_player] = self.usercmd_previous_players;
        let player = self.io.code_symbol(
            USERCMD,
            u32::from(last_player.min(31)) | u32::from(second_last_player.min(31)) << 5,
        );
        self.usercmd_previous_players = [player, last_player];
        let state = &mut self.usercmds[player as usize];
        state.drop = self
            .io
            .code_symbol(USERCMD, 1 << 12 | u32::from(state.drop));
        state.msec = self
            .io
            .code_symbol(USERCMD, 2 << 12 | u32::from(state.msec));
        for (axis, track) in state.angles.iter_mut().enumerate() {
            self.io.usercmd_grid_angle(axis, track);
        }
        for (axis, axis_move) in state.moves.iter_mut().enumerate() {
            let low = self.io.code_symbol(
                USERCMD,
                5 << 12 | (axis as u32) << 8 | u32::from(*axis_move & 0xff),
            );
            let high = self
                .io
                .code_symbol(USERCMD, 6 << 12 | (axis as u32) << 8 | u32::from(low));
            *axis_move = u16::from_le_bytes([low, high]);
        }
        state.buttons = self
            .io
            .code_symbol(USERCMD, 7 << 12 | u32::from(state.buttons));
        state.impulse = self
            .io
            .code_symbol(USERCMD, 8 << 12 | u32::from(state.impulse));
    }
}

/// What the walker's primitives touch apart from its state, so a player or an entity can be
/// coded in place. Every `context` fits in 16 bits, the rANS table key (FORMAT.md 6.2).
#[derive(Debug)]
pub(crate) struct SegmentIo<'a, const IS_ENCODE: bool> {
    /// Encode: the segment.
    source: &'a [u8],
    /// Decode: the segment as it is written.
    output: &'a mut [u8],
    position: usize,
    /// Encode: where the payload being walked ends.
    payload_end: usize,
    has_error: bool,
    streams: Streams<'a, IS_ENCODE>,
}

impl<'a> SegmentIo<'a, true> {
    pub(crate) fn encoder(source: &'a [u8], streams: Streams<'a, true>) -> Self {
        SegmentIo {
            source,
            output: &mut [],
            position: 0,
            payload_end: 0,
            has_error: false,
            streams,
        }
    }
}

impl<'a> SegmentIo<'a, false> {
    pub(crate) fn decoder(output: &'a mut [u8], streams: Streams<'a, false>) -> Self {
        SegmentIo {
            source: &[],
            output,
            position: 0,
            payload_end: 0,
            has_error: false,
            streams,
        }
    }
}

impl<const IS_ENCODE: bool> SegmentIo<'_, IS_ENCODE> {
    /// The source for encode, the output for decode.
    fn segment(&self) -> &[u8] {
        if IS_ENCODE { self.source } else { self.output }
    }

    /// The source byte `ahead` of the cursor: 0 past the end, so always 0 for decode.
    #[inline(always)]
    fn peek(&self, ahead: usize) -> u8 {
        self.source.get(self.position + ahead).copied().unwrap_or(0)
    }

    #[inline(always)]
    fn peek_u16(&self) -> u16 {
        u16::from_le_bytes([self.peek(0), self.peek(1)])
    }

    #[inline(always)]
    fn peek_u32(&self, ahead: usize) -> u32 {
        u32::from_le_bytes(std::array::from_fn(|index| self.peek(ahead + index)))
    }

    /// The source from the cursor to the end of the payload; empty for decode.
    fn payload_rest(&self) -> &[u8] {
        self.source
            .get(self.position..self.payload_end)
            .unwrap_or_default()
    }

    fn walked_since(&self, start: usize) -> &[u8] {
        self.segment().get(start..self.position).unwrap_or_default()
    }

    /// Encode steps over the source byte, which is `byte`.
    #[inline(always)]
    fn write(&mut self, byte: u8) {
        if IS_ENCODE {
            self.has_error |= self.position >= self.source.len();
            self.position += 1;
            return;
        }
        if let Some(out) = self.output.get_mut(self.position) {
            *out = byte;
        } else {
            self.has_error = true;
        }
        self.position += 1;
    }

    #[inline(always)]
    fn write_u16(&mut self, value: u16) {
        for byte in value.to_le_bytes() {
            self.write(byte);
        }
    }

    #[inline(always)]
    fn write_u32(&mut self, value: u32) {
        for byte in value.to_le_bytes() {
            self.write(byte);
        }
    }

    /// The symbol under `context`; `source_symbol` is the one encode proposes.
    #[inline(always)]
    fn symbol(&mut self, stream: usize, context: u32, source_symbol: u8) -> u8 {
        if let Some(symbol) = self.streams.symbol(stream, context, source_symbol) {
            symbol
        } else {
            self.has_error = true;
            // ends every loop of the walk
            255
        }
    }

    #[inline(always)]
    fn residual(&mut self, stream: usize, context: u32, source_residual: i32) -> i32 {
        if let Some(residual) = self.streams.residual(stream, context, source_residual) {
            residual
        } else {
            self.has_error = true;
            0
        }
    }

    /// A byte not in the demo (a tag, a length byte): `source_byte` is the one encode stores.
    #[inline(always)]
    fn blob_byte(&mut self, stream: usize, source_byte: u8) -> u8 {
        if IS_ENCODE {
            self.streams.collect_blob(stream, &[source_byte]);
            return source_byte;
        }
        let mut byte = [0];
        if !self.streams.take_blob(stream, &mut byte) {
            self.has_error = true;
        }
        byte[0]
    }

    #[inline(always)]
    fn code_symbol(&mut self, stream: usize, context: u32) -> u8 {
        let value = self.symbol(stream, context, self.peek(0));
        self.write(value);
        value
    }

    #[inline(always)]
    fn code_symbol_residual(&mut self, stream: usize, context: u32, prediction: u8) -> u8 {
        let source_residual = self.peek(0).wrapping_sub(prediction);
        let value = self
            .symbol(stream, context, source_residual)
            .wrapping_add(prediction);
        self.write(value);
        value
    }

    #[inline(always)]
    fn code_blob_byte(&mut self, stream: usize) -> u8 {
        let value = self.blob_byte(stream, self.peek(0));
        self.write(value);
        value
    }

    #[inline(always)]
    fn code_blob_residual(&mut self, stream: usize, prediction: u8) -> u8 {
        let source_residual = self.peek(0).wrapping_sub(prediction);
        let value = self
            .blob_byte(stream, source_residual)
            .wrapping_add(prediction);
        self.write(value);
        value
    }

    /// The little-endian value of the bytes.
    #[inline]
    fn code_blob_bytes(&mut self, stream: usize, count: usize) -> u32 {
        let mut value = 0u32;
        for index in 0..count {
            value |= u32::from(self.code_blob_byte(stream)) << (8 * index);
        }
        value
    }

    fn copy_blob(&mut self, stream: usize, len: usize) {
        let Some(end) = self.position.checked_add(len) else {
            self.has_error = true;
            return;
        };
        let is_copied = if IS_ENCODE {
            match self.source.get(self.position..end) {
                Some(bytes) => {
                    self.streams.collect_blob(stream, bytes);
                    true
                }
                None => false,
            }
        } else {
            match self.output.get_mut(self.position..end) {
                Some(out) => self.streams.take_blob(stream, out),
                None => false,
            }
        };
        if is_copied {
            self.position = end;
        } else {
            self.has_error = true;
        }
    }

    /// A 16-bit numeric field and its residual (FORMAT.md 5.1).
    #[inline(always)]
    fn code_u16(&mut self, stream: usize, context: u32, prediction: u16) -> (u16, i32) {
        let source_residual = self.peek_u16().wrapping_sub(prediction).cast_signed();
        let residual = self.residual(stream, context, i32::from(source_residual)) as i16;
        let value = prediction.wrapping_add(residual.cast_unsigned());
        self.write_u16(value);
        (value, i32::from(residual))
    }

    #[inline(always)]
    fn code_u32(&mut self, stream: usize, context: u32, prediction: u32) -> (u32, i32) {
        let source_residual = self.peek_u32(0).wrapping_sub(prediction).cast_signed();
        let residual = self.residual(stream, context, source_residual);
        let value = prediction.wrapping_add(residual.cast_unsigned());
        self.write_u32(value);
        (value, residual)
    }

    /// FORMAT.md 5.2.
    #[inline(always)]
    fn float_origin(&mut self, stream: usize, axis: usize, is_sent: bool, track: &mut AxisTrack) {
        if !is_sent {
            track.hold();
            return;
        }
        let context = clamped_bucket(track.residual(), 63) | (axis as u32) << 6;
        let (bits, residual) = self.code_u32(stream, context, track.predict_linear());
        track.push(bits, residual);
    }

    /// Steps over a payload's length field, the end of the payload known from the source:
    /// the offset of the field, `None` when it does not fit.
    fn start_payload(&mut self) -> Option<usize> {
        let source_len = self.peek_u32(0) as usize;
        let offset = self.position;
        if self.segment().len().saturating_sub(offset) < 4 {
            self.has_error = true;
            return None;
        }
        self.position += 4;
        self.payload_end = self.position.saturating_add(source_len);
        Some(offset)
    }

    /// Encode: the walk must end where the source payload does. Decode: writes the length of
    /// the payload walked since `start_payload`.
    fn end_payload(&mut self, offset: usize) {
        if IS_ENCODE {
            if self.position != self.payload_end {
                self.has_error = true;
            }
            return;
        }
        let len = (self.position - offset - 4) as u32;
        if let Some(out) = self.output.get_mut(offset..offset + 4) {
            out.copy_from_slice(&len.to_le_bytes());
        }
    }

    /// The command symbol of the source (FORMAT.md 4.5): 255 at the payload end, 0 (an
    /// escape) before a command that cannot be walked.
    fn source_command(&self, protocol: &ProtocolState) -> u8 {
        let Some((&command, body)) = self.payload_rest().split_first() else {
            return 255;
        };
        if matches!(
            command,
            SVC_SOUND
                | SVC_FTE_SPAWN_STATIC_2
                | SVC_FTE_SPAWN_BASELINE_2
                | SVC_PLAYER_INFO
                | SVC_PACKET_ENTITIES
                | SVC_DELTA_PACKET_ENTITIES
                | SVC_UPDATE_STAT
        ) {
            return command;
        }
        if command == SVC_TEMP_ENTITY {
            return if body.first().is_some_and(|&kind| kind <= 13) {
                command
            } else {
                0
            };
        }
        if command == 0 || protocol.command_body_size(command, body).is_none() {
            return 0;
        }
        command
    }

    /// The command symbol of a hidden payload of the source (FORMAT.md 4.11): 255 at the
    /// payload end, 0 (an escape) before a block that cannot be walked, 2 before a usercmd
    /// block with every angle on the grid, else 1.
    fn source_hidden_command(&self) -> u8 {
        let rest = self.payload_rest();
        if rest.is_empty() {
            return 255;
        }
        let Some((header, body)) = rest.split_first_chunk::<6>() else {
            return 0;
        };
        let block_len = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
        let block_type = u16::from_le_bytes([header[4], header[5]]);
        if block_len == 0 || block_len as usize > body.len() {
            return 0;
        }
        let is_on_grid =
            || (0..3).all(|axis| grid_from_f32_bits(self.peek_u32(6 + 3 + 4 * axis)).is_some());
        let is_usercmd = block_len == HIDDEN_USERCMD_SIZE && block_type == MVD_HIDDEN_USERCMD;
        if is_usercmd && is_on_grid() {
            HIDDEN_USERCMD_COMMAND
        } else {
            1
        }
    }

    /// Of the source command whose body is at the cursor; 0 for decode.
    fn source_command_body_len(&self, protocol: &ProtocolState, command: u8) -> u32 {
        let len = protocol.command_body_size(command, self.payload_rest());
        len.unwrap_or(0) as u32
    }

    /// `flags ^ previous`, a byte at a time, each under that byte of `previous`.
    fn player_info_flags(&mut self, previous: u16) -> u16 {
        let [previous_low, previous_high] = previous.to_le_bytes();
        let [source_low, source_high] = (self.peek_u16() ^ previous).to_le_bytes();
        let low = self.symbol(PLAYER_FLAGS, u32::from(previous_low), source_low);
        let high = self.symbol(PLAYER_FLAGS, 1 << 8 | u32::from(previous_high), source_high);
        let flags = u16::from_le_bytes([low, high]) ^ previous;
        self.write_u16(flags);
        flags
    }

    /// FORMAT.md 5.3 and 5.4.
    fn player_origins_and_angles(
        &mut self,
        player: &mut PlayerState,
        flags: u16,
        time: u32,
        has_float_coords: bool,
    ) {
        let time_deltas = time_deltas(&mut player.frame_times, time);
        if has_float_coords {
            for (axis, track) in player.origins.iter_mut().enumerate() {
                let is_sent = flags & DF_ORIGIN << axis != 0;
                self.float_origin(PLAYER_FLOAT_ORIGIN, axis, is_sent, track);
            }
        } else {
            for (axis, track) in player.origins.iter_mut().enumerate() {
                if flags & DF_ORIGIN << axis == 0 {
                    track.hold();
                    continue;
                }
                let context = track.context(axis);
                let prediction = track.predict_time_scaled(time_deltas);
                let (value, residual) = self.code_u16(PLAYER_ORIGIN, context, prediction);
                track.push(u32::from(value), residual);
            }
        }
        for (axis, track) in player.angles.iter_mut().enumerate() {
            if flags & DF_ANGLES << axis == 0 {
                track.hold();
                continue;
            }
            let context = track.context(axis);
            let prediction = track.predict_time_scaled(time_deltas);
            let (value, residual) = self.code_u16(PLAYER_ANGLE, context, prediction);
            track.push(u32::from(value), residual);
        }
    }

    /// FORMAT.md 5.5.
    #[inline(always)]
    fn entity_origin(
        &mut self,
        entity: &mut EntityState,
        axis: usize,
        is_sent: bool,
        has_float_coords: bool,
    ) {
        if has_float_coords {
            self.float_origin(
                ENTITY_FLOAT_ORIGIN,
                axis,
                is_sent,
                &mut entity.origins[axis],
            );
            return;
        }
        let track = &mut entity.origins[axis];
        if !is_sent {
            track.hold();
            return;
        }
        let context = track.context(axis);
        let (value, residual) =
            self.code_u16(ENTITY_ORIGIN, context, track.predict_linear() as u16);
        track.push(u32::from(value), residual);
    }

    /// FORMAT.md 5.6.
    fn usercmd_grid_angle(&mut self, axis: usize, track: &mut AxisTrack) {
        let context = track.context(axis);
        let prediction = track.predict_linear() as u16;
        // `usercmd` saw the source on the grid
        let source_value = grid_from_f32_bits(self.peek_u32(0)).unwrap_or_default();
        let source_residual = source_value.wrapping_sub(prediction).cast_signed();
        let residual = self.residual(USERCMD_ANGLE, context, i32::from(source_residual)) as i16;
        let grid_value = prediction.wrapping_add(residual.cast_unsigned());
        self.write_u32(grid_to_f32_bits(grid_value));
        track.push(u32::from(grid_value), i32::from(residual));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct PlayerState {
    flags: u16,
    frame: u8,
    /// The player infos since `frame` last changed (FORMAT.md 4.7).
    frame_age: u8,
    weapon_frame: u8,
    origins: [AxisTrack; 3], // FORMAT.md 5.3
    angles: [AxisTrack; 3],  // FORMAT.md 5.4
    frame_times: (u32, u32),
}

/// The previous usercmd fields of one player (FORMAT.md 4.11).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct UsercmdState {
    drop: u8,
    msec: u8,
    buttons: u8,
    impulse: u8,
    moves: [u16; 3],
    angles: [AxisTrack; 3], // FORMAT.md 5.6
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct EntityState {
    angles: [u8; 3],
    angle_residuals: [u8; 3],
    frame: u8,
    model: u8,
    bits: u8,
    origins: [AxisTrack; 3], // FORMAT.md 5.5
}
