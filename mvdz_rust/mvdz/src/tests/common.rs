#![allow(dead_code)]

use crate::format::*;
use anyhow::Context as _;
use sha2::{Digest, Sha256};
use std::io::{Cursor, ErrorKind, Read};

pub(crate) fn with_size(trailer: &Trailer, size: u64) -> Trailer {
    Trailer::new(
        size,
        duration_ms(trailer),
        trailer.crc32(),
        *trailer.sha256(),
    )
}

pub(crate) fn with_crc32(trailer: &Trailer, crc32: u32) -> Trailer {
    Trailer::new(
        trailer.size(),
        duration_ms(trailer),
        crc32,
        *trailer.sha256(),
    )
}

pub(crate) fn with_sha256(trailer: &Trailer, sha256: [u8; 32]) -> Trailer {
    Trailer::new(
        trailer.size(),
        duration_ms(trailer),
        trailer.crc32(),
        sha256,
    )
}

fn duration_ms(trailer: &Trailer) -> u64 {
    u64::try_from(trailer.duration().as_millis()).unwrap_or(u64::MAX)
}

/// Every segment stored: the encoder's fallback.
pub(crate) fn all_stored(source: &[u8]) -> Vec<u8> {
    let mut segments = Vec::new();
    for raw in source.chunks(MAX_RAW_LEN as usize) {
        let mut segment = segment_header_bytes(raw.len() as u32, 0, crc32fast::hash(raw));
        segment.extend_from_slice(raw);
        segments.push(segment);
    }
    Parts {
        trailer: Trailer::new(
            source.len() as u64,
            0,
            crc32fast::hash(source),
            Sha256::digest(source).into(),
        ),
        segments,
    }
    .build()
}

pub(crate) fn stored_len(file: &[u8]) -> anyhow::Result<usize> {
    let mut total = 0;
    for segment in parts(file)?.segments {
        let len = parse_segment_header(&segment)?.raw_len() as usize;
        if segment.len() == len + SEGMENT_FIELDS_SIZE {
            total += len;
        }
    }
    Ok(total)
}

pub(crate) fn several_segments(demo: &[u8]) -> Vec<u8> {
    demo.repeat(4 * MAX_RAW_LEN as usize / demo.len().max(1) + 1)
}

#[derive(Debug)]
pub(crate) struct Rng(pub u64);
impl Rng {
    pub(crate) fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    pub(crate) fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound.max(1) as u64) as usize
    }
}

#[derive(Debug)]
pub(crate) struct Demo(pub Vec<u8>);

impl Demo {
    pub(crate) fn frame(&mut self, time_delta: u8, command: u8, payload: &[u8]) {
        self.0.push(time_delta);
        self.0.push(command);
        self.0
            .extend_from_slice(&(payload.len() as u32).to_le_bytes());
        self.0.extend_from_slice(payload);
    }
    pub(crate) fn hidden(&mut self, time_delta: u8, blocks: &[(u16, &[u8])]) {
        let mut payload = Vec::new();
        for (block_type, data) in blocks {
            payload.extend_from_slice(&(data.len() as u32).to_le_bytes());
            payload.extend_from_slice(&block_type.to_le_bytes());
            payload.extend_from_slice(data);
        }
        self.0.push(time_delta);
        self.0.push(3);
        self.0.extend_from_slice(&0u32.to_le_bytes());
        self.0
            .extend_from_slice(&(payload.len() as u32).to_le_bytes());
        self.0.extend_from_slice(&payload);
    }
}

pub(crate) fn message(command: u8, parts: &[&[u8]]) -> Vec<u8> {
    let mut message = vec![command];
    for part in parts {
        message.extend_from_slice(part);
    }
    message
}

pub(crate) fn c_string(text: &str) -> Vec<u8> {
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(0);
    bytes
}

pub(crate) fn demoinfo_blocks(parts: &[(u16, &str)]) -> Vec<Vec<u8>> {
    parts
        .iter()
        .map(|(block_number, text)| {
            let mut body = block_number.to_le_bytes().to_vec();
            body.extend_from_slice(text.as_bytes());
            body
        })
        .collect()
}

pub(crate) fn synthetic(demoinfo: &[(u16, &str)], is_truncated: bool) -> Vec<u8> {
    let mut demo = Demo(Vec::new());
    let mut payload = Vec::new();
    payload.extend(message(
        9,
        &[&c_string(
            "fullserverinfo \"\\map\\dm4\\hostname\\test server\\deathmatch\\3\"\n",
        )],
    ));
    payload.extend(message(
        40,
        &[
            &[0],
            &7u32.to_le_bytes(),
            &c_string("\\name\\alice\\team\\red\\*client\\ezQuake 7"),
        ],
    ));
    payload.extend(message(
        40,
        &[
            &[3],
            &9u32.to_le_bytes(),
            &c_string("\\name\\bob\\team\\blue\\*client\\fte"),
        ],
    ));
    payload.extend(message(
        45,
        &[
            &[0],
            &c_string("maps/dm4.bsp"),
            &c_string("progs/player.mdl"),
            &[0],
            &[0],
        ],
    ));
    demo.frame(0, 6, &payload);
    for frame in 0..50u8 {
        let mut payload = Vec::new();
        payload.extend(message(
            8,
            &[&[2], &c_string(&format!("message {frame}\n"))],
        ));
        payload.extend(message(9, &[&c_string("topcolor ")]));
        payload.extend(message(
            9,
            &[&c_string(
                "10\n_cs;wait;_cs\n//ktx took 1 2 3\n//finalscores \"Oct 12\" 3\n",
            )],
        ));
        payload.extend(message(
            52,
            &[&c_string("status"), &c_string(&format!("{frame} min"))],
        ));
        demo.frame(13 + frame % 3, 6, &payload);
    }
    if !demoinfo.is_empty() {
        let bodies = demoinfo_blocks(demoinfo);
        let blocks: Vec<(u16, &[u8])> = bodies.iter().map(|body| (3u16, &body[..])).collect();
        demo.hidden(0, &blocks);
    }
    demo.frame(5, 6, &message(8, &[&[3], &c_string("bye\n")]));
    if is_truncated {
        // a frame cut short: trailer and part of its length
        demo.0.extend_from_slice(&[7, 6, 40, 0]);
    }
    demo.0
}

/// mvdsv `SV_DebugClientCommand`.
pub(crate) fn usercmd_block(
    player: u8,
    dropnum: u8,
    msec: u8,
    angles: [f32; 3],
    moves: [i16; 3],
    buttons_and_impulse: [u8; 2],
) -> Vec<u8> {
    let mut block = vec![player, dropnum, msec];
    for angle in angles {
        block.extend_from_slice(&angle.to_le_bytes());
    }
    for movement in moves {
        block.extend_from_slice(&movement.to_le_bytes());
    }
    block.extend_from_slice(&buttons_and_impulse);
    block
}

pub(crate) fn usercmd_demo() -> Vec<u8> {
    let mut demo = Demo(synthetic(&[], false));
    let mut rng = Rng(0x00c0_ffee);
    let mut grid_angles = [[0i32; 2]; 4];
    let off_grid = [
        -0.0f32,
        f32::NAN,
        180.0,
        1.2345,
        f32::from_bits(0x7fc0_1234),
    ];
    let grid_angle = |step: i32| f32::from(step as i16) * (45.0 / 8192.0);
    for tick in 0..600u32 {
        let player = (tick % 4) as u8;
        let player_angles = &mut grid_angles[player as usize];
        player_angles[0] =
            (player_angles[0] + i32::from(rng.below(9) as u8) - 4).clamp(-2900, 2900);
        player_angles[1] += 8 * (i32::from(rng.below(7) as u8) - 3);
        let mut angles = [
            grid_angle(player_angles[0]),
            grid_angle(player_angles[1]),
            0.0,
        ];
        if tick % 53 == 7 {
            angles[(tick % 3) as usize] = off_grid[(tick / 53) as usize % off_grid.len()];
        }
        let forward = [0i16, 320, 400, -400][(tick / 40 % 4) as usize];
        let side = if tick % 90 < 30 {
            0
        } else {
            508 * (1 - 2 * ((tick / 90) % 2) as i16)
        };
        let buttons_and_impulse = [
            u8::from(tick / 25 % 4 == 0) | (2 * u8::from(tick % 70 < 3)),
            if tick % 111 == 5 { 7 } else { 0 },
        ];
        let msec = if tick % 97 == 0 { 12 } else { 13 };
        let block = usercmd_block(
            player,
            u8::from(tick % 150 == 149),
            msec,
            angles,
            [forward, side, 0],
            buttons_and_impulse,
        );
        if tick % 61 == 30 {
            let second_block = usercmd_block(player ^ 1, 0, 13, angles, [0, 0, 0], [0, 0]);
            demo.hidden(0, &[(1, &block), (1, &second_block)]);
        } else {
            demo.hidden(if player == 0 { 13 } else { 0 }, &[(1, &block)]);
        }
        if tick % 150 == 75 {
            demo.hidden(
                0,
                &[(1, &block[..3]), (1, &[block.clone(), vec![9]].concat())],
            );
        }
    }
    demo.frame(5, 6, &message(8, &[&[3], &c_string("bye\n")]));
    demo.0
}

pub(crate) fn test_data(subdirectory: &str) -> Option<std::path::PathBuf> {
    if let Some(root) = std::env::var_os("MVDZ_TEST_DATA") {
        Some(std::path::PathBuf::from(root).join(subdirectory))
    } else {
        eprintln!("MVDZ_TEST_DATA is not set: skipping the parts that need {subdirectory}/ demos");
        None
    }
}

pub(crate) fn samples(count: usize) -> Vec<Vec<u8>> {
    let Some(dir) = test_data("sample") else {
        return Vec::new();
    };
    let mut paths: Vec<_> = match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .filter_map(std::result::Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.extension().is_some_and(|extension| extension == "mvd"))
            .collect(),
        Err(_) => return Vec::new(),
    };
    paths.sort();
    paths
        .into_iter()
        .take(count)
        .filter_map(|path| std::fs::read(path).ok())
        .collect()
}

pub(crate) fn sample(sha: &str) -> Option<Vec<u8>> {
    std::fs::read(test_data("sample")?.join(format!("{sha}.mvd"))).ok()
}

/// A sample8 demo (1on1, ztndm3); the golden vectors are made from it.
pub(crate) fn duel() -> Option<Vec<u8>> {
    sample("3fe477dc5e4c050fc411d82be87a24c5ec04d6f18b3c6bc0561789a4c4561416")
}

#[derive(Debug)]
pub(crate) struct Dribble<'a>(pub &'a [u8], pub usize);
impl Read for Dribble<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let len = buffer.len().min(7).min(self.0.len() - self.1);
        buffer[..len].copy_from_slice(&self.0[self.1..self.1 + len]);
        self.1 += len;
        Ok(len)
    }
}

#[derive(Debug)]
pub(crate) struct Stalling<'a> {
    pub input: Dribble<'a>,
    pub is_stalled: bool,
}
impl Read for Stalling<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.is_stalled {
            self.is_stalled = false;
            return Err(ErrorKind::WouldBlock.into());
        }
        let len = self.input.read(buffer)?;
        self.is_stalled = self.input.1 >= HEADER_SIZE;
        Ok(len)
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut hex, byte| {
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

pub(crate) fn all_readers(file: &[u8]) -> Vec<(&'static str, Result<Vec<u8>, String>)> {
    let message = |error: crate::Error| error.to_string();
    let mut results = Vec::new();
    results.push(("whole 1t", crate::decode(file, 1).map_err(message)));
    results.push(("whole 3t", crate::decode(file, 3).map_err(message)));
    let read_all = |reader: &mut dyn Read, max_threads| -> Result<Vec<u8>, String> {
        let mut decoder = crate::Decoder::new(reader)
            .map_err(message)?
            .max_threads(max_threads);
        let mut out = Vec::new();
        while let Err(error) = decoder.read_to_end(&mut out) {
            if error.kind() != ErrorKind::WouldBlock {
                return Err(error.to_string());
            }
        }
        Ok(out)
    };
    results.push(("sequential", read_all(&mut Cursor::new(file), 1)));
    results.push(("sequential dribble", read_all(&mut Dribble(file, 0), 2)));
    let mut stalling = Stalling {
        input: Dribble(file, 0),
        is_stalled: false,
    };
    results.push(("stalling", read_all(&mut stalling, 3)));
    results
}

pub(crate) fn readers_agree(file: &[u8], what: &str) -> Option<Vec<u8>> {
    let results = all_readers(file);
    let first = &results[0].1;
    for (name, result) in &results {
        match (first, result) {
            (Ok(first_bytes), Ok(bytes)) => {
                assert!(
                    first_bytes == bytes,
                    "{what}: {name} decodes different bytes"
                );
            }
            (Err(_), Err(_)) => {}
            _ => panic!(
                "{what}: readers disagree: {} {:?} vs {name} {:?}",
                results[0].0,
                first.as_ref().map(std::vec::Vec::len),
                result.as_ref().map(std::vec::Vec::len)
            ),
        }
    }
    first.as_ref().ok().cloned()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Parts {
    pub trailer: Trailer,
    pub segments: Vec<Vec<u8>>,
}

pub(crate) fn parts(file: &[u8]) -> anyhow::Result<Parts> {
    check_header(&file[..HEADER_SIZE])?;
    let mut rest = &file[HEADER_SIZE..];
    let mut segments = Vec::new();
    while rest.len() > TRAILER_SIZE {
        let len = crate::fields::read_u32(&mut rest).context("segment length")? as usize;
        let (body, next) = rest
            .split_at_checked(len + SEGMENT_FIELDS_SIZE)
            .context("segment")?;
        segments.push(body.to_vec());
        rest = next;
    }
    Ok(Parts {
        trailer: parse_trailer(rest)?,
        segments,
    })
}

impl Parts {
    pub(crate) fn build(&self) -> Vec<u8> {
        let mut out = HEADER.to_vec();
        for segment in &self.segments {
            write_segment(&mut out, segment);
        }
        out.extend_from_slice(&self.trailer.bytes());
        out
    }
}
