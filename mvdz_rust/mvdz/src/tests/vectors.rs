//! Cross-implementation golden vectors (`vectors/` at the repo root, `MANIFEST.tsv`).
//! `MVDZ_WRITE_VECTORS=1` rewrites them instead of checking them.

use super::common::*;
use crate::format::*;
use crate::protocol::DEM_SET;
use anyhow::Context as _;
use pretty_assertions::assert_eq;
use sha2::{Digest, Sha256};
use std::fmt::Write as _;

fn dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vectors")
}

fn manifest() -> anyhow::Result<Vec<Vec<String>>> {
    Ok(std::fs::read_to_string(dir().join("MANIFEST.tsv"))?
        .lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
        .map(|line| line.split('\t').map(String::from).collect())
        .collect())
}

#[test]
fn vectors_decode() -> anyhow::Result<()> {
    let rows = manifest()?;
    assert!(rows.len() >= 30, "the vector set is committed");
    for row in rows {
        let (file, expected) = (&row[0], &row[1]);
        let bytes = std::fs::read(dir().join(file)).with_context(|| file.clone())?;
        let got = readers_agree(&bytes, file);
        if let Some(expected_error) = expected.strip_prefix("error: ") {
            assert!(got.is_none(), "{file}: accepted");
            let refusal = crate::decode(&bytes, 1)
                .err()
                .map(|error| error.to_string());
            assert_eq!(refusal.as_deref(), Some(expected_error), "{file}: error");
        } else {
            let decoded = got.with_context(|| {
                format!("{file}: refused: {:?}", crate::decode(&bytes, 1).err())
            })?;
            assert_eq!(
                &hex(&Sha256::digest(&decoded)),
                expected,
                "{file}: decoded SHA-256"
            );
            assert_eq!(decoded.len().to_string(), row[2], "{file}: decoded size");
            let has_true_claims = file != "claims.mvdz";
            assert_eq!(
                crate::verify(&bytes[..], 1).is_ok(),
                has_true_claims,
                "{file}: verify"
            );
        }
    }
    Ok(())
}

/// (file, bytes, decoded demo or None for a hostile file, how it was made)
type Vector = (String, Vec<u8>, Option<Vec<u8>>, String);

fn escapes() -> Vec<u8> {
    let mut demo = Demo(synthetic(&[], false));
    for index in 0..30u8 {
        let mut payload = message(8, &[&[2], &c_string("before\n")]);
        payload.extend_from_slice(&[0xEE, index, 1, 2, 3]);
        demo.frame(1, 6, &payload);
        demo.frame(0, 6, &[14, 1, 2]);
        let mut hidden = Vec::new();
        hidden.extend_from_slice(&1000u32.to_le_bytes());
        hidden.extend_from_slice(&7u16.to_le_bytes());
        hidden.extend_from_slice(&[index; 9]);
        demo.0.push(2);
        demo.0.push(3);
        demo.0.extend_from_slice(&0u32.to_le_bytes());
        demo.0
            .extend_from_slice(&(hidden.len() as u32).to_le_bytes());
        demo.0.extend_from_slice(&hidden);
    }
    demo.0
}

fn multi_demoinfo() -> Vec<u8> {
    let parts = [
        (1, "{\"a\":1,"),
        (2, "\"b\":2"),
        (0, "}"),
        (1, "{\"a\":3,"),
        (2, "\"b\":4"),
        (0, "}"),
    ];
    let mut demo = synthetic(&[], false);
    demo.extend(synthetic(&parts[..3], false));
    demo.extend(synthetic(&parts[3..], false));
    demo
}

fn hostile(vectors: &mut Vec<Vector>) -> anyhow::Result<()> {
    let mut add = |name: &str, file: Vec<u8>, how: &str| {
        vectors.push((format!("hostile-{name}.mvdz"), file, None, how.to_string()));
    };
    let demo = synthetic(&[(1, "abc")], false);
    let base = crate::encode(&demo, 1)?;
    let file_parts = parts(&base)?;
    let mut other = file_parts.clone();
    other.trailer.crc32 ^= 1;
    add("crc", other.build(), "one bit of the demo CRC flipped");
    let mut other = file_parts.clone();
    other.segments.extend(file_parts.segments.clone());
    add("repeated", other.build(), "the segment twice");
    let mut other = file_parts.clone();
    other.segments.clear();
    add("missing", other.build(), "the segment dropped");
    let mut other = file_parts.clone();
    other.segments[0].push(0);
    add("range-trailing", other.build(), "an extra range byte");
    let mut other = file_parts.clone();
    other.segments[0].pop();
    add("range-short", other.build(), "the last range byte dropped");
    let mut other = file_parts;
    other.segments[0].truncate(SEGMENT_FIELDS_SIZE + 4);
    add(
        "state",
        other.build(),
        "only three bytes of the initial state",
    );
    for (name, offset) in [
        ("magic", 0),
        ("version", 4),
        ("segment-crc", HEADER_SIZE + 12),
        ("mode", HEADER_SIZE + 16),
        ("initial", HEADER_SIZE + 17),
        ("last", base.len() - TRAILER_SIZE - 1),
        ("stop", base.len() - TRAILER_SIZE),
    ] {
        let mut edited = base.clone();
        edited[offset] ^= 255;
        add(name, edited, &format!("byte {offset} inverted"));
    }
    for (name, offset, value) in [
        ("length", HEADER_SIZE, u32::MAX),
        ("empty", HEADER_SIZE + 4, 0),
        ("raw-length", HEADER_SIZE + 4, MAX_RAW_LEN as u32 + 1),
        ("coded-longer", HEADER_SIZE + 4, 1),
        ("range-max", HEADER_SIZE + 17, u32::MAX),
    ] {
        let mut edited = base.clone();
        edited[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        add(name, edited, &format!("u32 at {offset} set to {value}"));
    }
    for (index, len) in [5, 8, 11, base.len() - 1].into_iter().enumerate() {
        add(
            &format!("cut-{index}"),
            base[..len].to_vec(),
            &format!("first {len} bytes"),
        );
    }
    let mut trailing = base;
    trailing.push(0);
    add("trailing", trailing, "one byte after the trailer");
    let mut swapped = parts(&crate::encode(&width_switch_demo(), 1)?)?;
    swapped.segments.swap(0, 1);
    add(
        "swapped",
        swapped.build(),
        "the width-switch demo with its first two segments exchanged",
    );
    walk_rules(&mut add)
}

/// One vector per walk rule: a byte of the encoded commands demo set, found by trying
/// every value at every offset in order.
fn walk_rules(add: &mut impl FnMut(&str, Vec<u8>, &str)) -> anyhow::Result<()> {
    let base = crate::encode(&commands_demo(), 1)?;
    for (rule, offset, value) in [
        ("byte", 1420, 124),
        ("command", 26, 3),
        ("duplicate symbol", 25, 1),
        ("empty suffix", 41, 17),
        ("field length", 26, 1),
        ("hidden command", 172, 40),
        ("range interval", 124, 237),
        ("residual bucket", 26, 66),
        ("residual magnitude", 147, 179),
        ("residual width", 126, 114),
        ("unsupported field", 27, 0),
    ] {
        let mut edited = base.clone();
        edited[offset] = value;
        assert_eq!(
            crate::decode(&edited, 1).err(),
            Some(crate::Error::Corrupt(rule)),
            "{rule}: search again"
        );
        let how = format!("commands demo, byte {offset} set to {value}");
        add(&rule.replace(' ', "-"), edited, &how);
    }
    Ok(())
}

/// Runs without the demo cache: every hostile vector is built from synthetic demos.
#[test]
fn hostile_vectors_are_refused() -> anyhow::Result<()> {
    let mut vectors = Vec::new();
    hostile(&mut vectors)?;
    assert!(vectors.len() > 20);
    for (name, file, _, _) in &vectors {
        assert!(readers_agree(file, name).is_none(), "{name}: accepted");
    }
    Ok(())
}

/// No real demo among sample8, sample40 and stratified uses MVD1 float coordinates.
fn mvd1_float_demo() -> Vec<u8> {
    const MVD_PEXT_1_FLOAT_COORDS: u32 = 1 << 0;
    const ORIGIN_FLAGS: u16 = 0b111;
    let coords = |x: f32, y: f32, z: f32| [x, y, z].map(f32::to_le_bytes).concat();
    let mut demo = Demo(Vec::new());
    let server_data = message(
        11,
        &[
            b"MVD1",
            &MVD_PEXT_1_FLOAT_COORDS.to_le_bytes(),
            &28u32.to_le_bytes(),
            &1u32.to_le_bytes(),
            &c_string("qw"),
            &0u32.to_le_bytes(),
            &c_string("float test"),
            &[0; 40],
        ],
    );
    let model_list = message(
        45,
        &[
            &[0],
            &c_string("maps/dm4.bsp"),
            &c_string("progs/player.mdl"),
            &[0],
            &[0],
        ],
    );
    demo.frame(0, 6, &[server_data, model_list].concat());
    for frame in 0..200u16 {
        let step = f32::from(frame);
        let mut payload = Vec::new();
        for player in 0..2u8 {
            let lane = f32::from(player) * 256.0;
            payload.extend(message(
                42,
                &[
                    &[player],
                    &ORIGIN_FLAGS.to_le_bytes(),
                    &[0],
                    &coords(
                        1.5f32.mul_add(step, lane),
                        0.75f32.mul_add(step, -64.25),
                        24.125,
                    ),
                ],
            ));
        }
        if frame % 10 == 0 {
            let channel: u16 = 1 << 3 | 1;
            payload.extend(message(
                6,
                &[
                    &channel.to_le_bytes(),
                    &[1],
                    &coords(1.5 * step, -64.25, 24.125),
                ],
            ));
        }
        demo.frame(13, 6, &payload);
    }
    demo.0
}

#[test]
fn mvd1_float_demo_is_walked() -> anyhow::Result<()> {
    let demo = mvd1_float_demo();
    let file = crate::encode(&demo, 1)?;
    assert_eq!(stored_len(&file)?, 0);
    assert_eq!(crate::decode(&file, 1)?, demo);
    Ok(())
}

/// Every frame type, known and opaque commands, then FTE extensions.
fn commands_demo() -> Vec<u8> {
    const FTE_EXTENSIONS: u32 = 1 << 3 | 1 << 19; // FTE_PEXT_TRANS, FTE_PEXT_COLOR_MOD
    let coords = |x: i16, y: i16, z: i16| [x, y, z].map(i16::to_le_bytes).concat();
    let entity_word = |bits: u16, number: u16| (bits | number).to_le_bytes();
    let server_data = |extensions: &[&[u8]]| {
        let mut parts: Vec<&[u8]> = extensions.to_vec();
        let tail = [
            28u32.to_le_bytes().to_vec(),
            1u32.to_le_bytes().to_vec(),
            c_string("qw"),
            0u32.to_le_bytes().to_vec(),
            c_string("commands"),
            vec![0; 40],
        ];
        parts.extend(tail.iter().map(Vec::as_slice));
        message(11, &parts)
    };
    let list = |command: u8, names: &[&str]| {
        let mut parts = vec![vec![0u8]];
        parts.extend(names.iter().map(|name| c_string(name)));
        parts.push(vec![0]);
        parts.push(vec![0]);
        message(
            command,
            &parts.iter().map(Vec::as_slice).collect::<Vec<_>>(),
        )
    };
    let mut demo = Demo(Vec::new());
    demo.frame(
        0,
        6,
        &[
            server_data(&[]),
            list(
                45,
                &["maps/dm4.bsp", "progs/player.mdl", "progs/rocket.mdl"],
            ),
            list(46, &["weapons/r_exp3.wav"]),
            message(22, &[&[2, 0, 2, 0, 0, 0, 0], &[0; 8]]),
            message(20, &[&[2, 0, 0, 0], &[0; 9]]),
            message(29, &[&[0; 6], &[1, 255, 1]]),
            message(12, &[&[0], &c_string("abcdefg")]),
            message(32, &[&[4]]),
            message(40, &[&[0], &7u32.to_le_bytes(), &c_string("\\name\\alice")]),
            message(51, &[&[0], &c_string("team"), &c_string("red")]),
            message(52, &[&c_string("maxfps"), &c_string("77")]),
            message(49, &[&320f32.to_le_bytes()]),
            message(50, &[&1f32.to_le_bytes()]),
        ]
        .concat(),
    );
    // DEM_SET, DEM_MULTIPLE with a player mask, DEM_SINGLE, DEM_STATS, DEM_READ
    demo.0.extend_from_slice(&[0, 2]);
    demo.0.extend_from_slice(&[1, 0, 0, 0, 2, 0, 0, 0]);
    let multiple = message(8, &[&[2], &c_string("to players 0 and 2\n")]);
    demo.0.extend_from_slice(&[0, 3]);
    demo.0.extend_from_slice(&0b101u32.to_le_bytes());
    demo.0
        .extend_from_slice(&(multiple.len() as u32).to_le_bytes());
    demo.0.extend_from_slice(&multiple);
    demo.frame(0, 1 << 3 | 4, &message(26, &[&c_string("single\n")]));
    demo.frame(
        0,
        2 << 3 | 5,
        &[
            message(3, &[&[6, 100]]),
            message(38, &[&[7], &200u32.to_le_bytes()]),
        ]
        .concat(),
    );
    demo.frame(
        0,
        1,
        &[message(1, &[]), message(10, &[&[0, 1, 2, 3]])].concat(),
    );
    for frame in 0..60u8 {
        let step = i16::from(frame);
        let mut payload = Vec::new();
        for player in 0..3u8 {
            let mut flags: u16 = 0b111 | 0b111 << 3; // DF_ORIGIN, DF_ANGLES
            flags |= [1 << 11, 1 << 7, 1 << 6, 1 << 10][usize::from(frame % 4)];
            if frame % 17 == 3 {
                flags |= 1 << 8 | 1 << 9 | 1 << 12 | 1 << 15; // dead, gib, bits 12 and 15
            }
            let mut fields = vec![player];
            fields.extend_from_slice(&flags.to_le_bytes());
            fields.push(frame % 6);
            fields.extend(coords(step * 8 + i16::from(player) * 100, -step * 3, 24));
            for angle in [step * 91, step * 7, 0i16] {
                fields.extend_from_slice(&angle.to_le_bytes());
            }
            fields.push(frame);
            payload.extend(message(42, &[&fields]));
        }
        let command = if frame % 2 == 0 { 47 } else { 48 };
        let mut entities = if command == 48 {
            vec![frame]
        } else {
            Vec::new()
        };
        // entity 1: every field; 2: frame only; 300 (a gap over 255): origins; 511: removed
        let all_bits: u16 = 1 << 15 | 1 << 13 | 1 << 12 | 0b111 << 9;
        entities.extend_from_slice(&entity_word(all_bits, 1));
        entities.push(0b11_1111); // U_ANGLE_1, U_ANGLE_3, U_MODEL, U_COLOR_MAP, U_SKIN, U_EFFECTS
        entities.extend_from_slice(&[2, frame % 8, 1, 2, 3]);
        for axis in 0..3u8 {
            entities.extend_from_slice(&(step * i16::from(axis + 1)).to_le_bytes());
            entities.push(frame.wrapping_mul(axis + 3));
        }
        entities.extend_from_slice(&entity_word(1 << 13, 2));
        entities.push(frame % 3);
        entities.extend_from_slice(&entity_word(0b111 << 9, 300));
        entities.extend(coords(step, step * 2, 16));
        entities.extend_from_slice(&entity_word(1 << 14, 511));
        entities.extend_from_slice(&[0, 0]);
        payload.push(command);
        payload.extend(entities);
        let sound_entity: u16 = [1, 100, 600][usize::from(frame % 3)];
        let channel = sound_entity << 3
            | u16::from(frame % 8)
            | u16::from(frame % 2) << 15
            | u16::from(frame % 3 == 0) << 14;
        let mut sound = channel.to_le_bytes().to_vec();
        if channel & 1 << 15 != 0 {
            sound.push(200);
        }
        if channel & 1 << 14 != 0 {
            sound.push(64);
        }
        sound.push(frame % 4);
        sound.extend(coords(step * 8, 0, 24));
        payload.extend(message(6, &[&sound]));
        let kind = frame % 14;
        let mut temp_entity = vec![kind];
        match kind {
            5 | 6 | 9 => {
                let entity: u16 = if frame % 28 < 14 { 2 } else { 400 };
                temp_entity.extend_from_slice(&entity.to_le_bytes());
                temp_entity.extend(coords(step, 0, 24));
                temp_entity.extend(coords(step + 300, 40, 24));
            }
            2 | 12 => {
                temp_entity.push(frame % 5 + 1);
                temp_entity.extend(coords(step, step, 0));
            }
            _ => temp_entity.extend(coords(step, -step, 8)),
        }
        payload.extend(message(23, &[&temp_entity]));
        payload.extend(message(3, &[&[frame % 4, frame]]));
        demo.frame(13, 6, &payload);
    }
    demo.frame(
        0,
        6,
        &[
            message(14, &[&[0, 5, 0]]),
            message(36, &[&[0, 40, 0]]),
            message(37, &[&[0], &1f32.to_le_bytes()]),
            message(53, &[&[0, 3]]),
            message(39, &[&[1, 0]]),
            message(19, &[&[10, 20], &coords(1, 2, 3)]),
            message(43, &[&[2], &[1; 12]]),
            message(54, &[&[1], &[2; 7]]),
            message(44, &[&[3]]),
            message(41, &[&4i16.to_le_bytes(), &[50], &[9; 4]]),
            message(41, &[&(-1i16).to_le_bytes(), &[0]]),
            message(24, &[&[1]]),
            message(27, &[]),
            message(28, &[]),
            message(34, &[]),
            message(35, &[]),
            message(8, &[&[1], &c_string("print\n")]),
            message(9, &[&c_string("stuff\n")]),
            message(31, &[&c_string("finale")]),
            message(30, &[&coords(1, 2, 3), &[4, 5, 6]]),
        ]
        .concat(),
    );
    let fte = FTE_EXTENSIONS.to_le_bytes();
    demo.frame(0, 6, &server_data(&[b"FTEX", &fte]));
    for frame in 0..20u8 {
        let mut entities = vec![47];
        // U_MORE_BITS, U_ORIGIN_1; more: U_FTE_EVEN_MORE; even more: every FTE field, the
        // entity number + 512 + 1024, and a yet-more byte with U_FTE_COLOR_MOD
        entities.extend_from_slice(&entity_word(1 << 15 | 1 << 9, 7));
        entities.push(1 << 7);
        entities.push(0b1110_1111);
        entities.push(1 << 2);
        entities.extend_from_slice(&[3, 1]);
        entities.extend_from_slice(&i16::from(frame).to_le_bytes());
        entities.extend_from_slice(&[128, 16, 4, 255, 128, 0]);
        entities.extend_from_slice(&[0, 0]);
        let mut fte_static = vec![21];
        fte_static.extend_from_slice(&entity_word(1 << 15 | 1 << 13, 9));
        fte_static.push(1 << 7);
        fte_static.push(0b0000_0110);
        fte_static.extend_from_slice(&[frame, 128, 16]);
        let mut fte_baseline = vec![66];
        fte_baseline.extend_from_slice(&entity_word(1 << 15, 10));
        fte_baseline.push(1 << 7 | 1 << 2);
        fte_baseline.push(1 << 3);
        fte_baseline.push(1);
        demo.frame(13, 6, &[entities, fte_static, fte_baseline].concat());
    }
    demo.frame(5, 6, &message(2, &[&c_string("EndOfDemo")]));
    demo.0
}

fn protocol_change_demo() -> Vec<u8> {
    let small = synthetic(&[(0, "{}")], false);
    let copies = 3 * MAX_RAW_LEN as usize / (2 * small.len());
    let mut demo = Demo(small.repeat(copies));
    let server_data = message(
        11,
        &[
            b"MVD1",
            &(1u32 << 0).to_le_bytes(),
            &28u32.to_le_bytes(),
            &1u32.to_le_bytes(),
            &c_string("qw"),
            &0u32.to_le_bytes(),
            &c_string("changed"),
            &[0; 40],
        ],
    );
    demo.frame(0, 6, &server_data);
    demo.0.extend_from_slice(&small.repeat(2 * copies));
    demo.0
}

fn oversized_frame_demo() -> Vec<u8> {
    let max_segment = MAX_RAW_LEN as usize;
    let mut demo = Demo(synthetic(&[], false));
    demo.frame(0, 1, &vec![1u8; max_segment + max_segment / 2]);
    demo.0.extend_from_slice(&synthetic(&[], false));
    demo.0
}

fn entity_words_demo() -> Vec<u8> {
    let mut demo = Demo(synthetic(&[], false));
    let mut packet = vec![crate::protocol::SVC_PACKET_ENTITIES];
    for index in 0..120_000u32 {
        packet.extend_from_slice(&((511 - index % 511) as u16).to_le_bytes());
    }
    packet.extend_from_slice(&[0, 0]);
    demo.frame(5, 6, &packet);
    demo.0.extend_from_slice(&synthetic(&[], false));
    demo.0
}

/// A player info cut short: its body does not fit the payload.
fn bad_frame() -> Vec<u8> {
    let mut demo = Demo(Vec::new());
    demo.frame(0, 6, &[crate::protocol::SVC_PLAYER_INFO, 0]);
    demo.0
}

/// Good frames, then `bad_count` bad frames, then good frames.
fn bad_frames_demo(has_frames_before: bool, bad_count: usize) -> Vec<u8> {
    let good = synthetic(&[], false);
    let before = if has_frames_before { &good[..] } else { &[] };
    [before, &bad_frame().repeat(bad_count), &good].concat()
}

/// FORMAT.md 5.3: every command whose layout does not fit or fails a test is a suffix.
fn avoided_failures_demo() -> Vec<u8> {
    let mut demo = Demo(synthetic(&[], false));
    demo.frame(13, 6, &message(23, &[&[20], &[1; 12]]));
    demo.frame(13, 6, &message(23, &[]));
    demo.frame(13, 6, &message(37, &[&[1, 2]]));
    demo.frame(13, 6, &message(3, &[&[5]]));
    demo.frame(13, 6, &message(6, &[&[0, 0xc0, 1]]));
    demo.frame(13, 6, &message(42, &[&[1, 7, 0, 0, 1, 2]]));
    demo.frame(13, 6, &message(47, &[&[1, 0x0e]]));
    demo.frame(13, 6, &message(48, &[&[0, 0, 0]]));
    demo.0.extend(synthetic(&[], false));
    demo.0
}

#[test]
fn short_bodies_are_suffixes() -> anyhow::Result<()> {
    let mut demos = vec![avoided_failures_demo()];
    for (has_frames_before, bad_count) in [(true, 1), (false, 1), (true, 3)] {
        demos.push(bad_frames_demo(has_frames_before, bad_count));
    }
    for demo in demos {
        let file = crate::encode(&demo, 1)?;
        assert_eq!(stored_len(&file)?, 0);
        assert_eq!(parts(&file)?.segments.len(), 1);
        assert_eq!(crate::decode(&file, 1)?, demo);
    }
    Ok(())
}

/// Bytes that are not frames are stored up to the next eight frames, also with threads.
#[test]
fn stored_cuts_are_the_same_with_threads() -> anyhow::Result<()> {
    let good = several_segments(&synthetic(&[], false));
    let not_frames = [0u8; 40];
    let demos = [
        truncated_match_demo(),
        [&good[..], &not_frames, &good].concat(),
        [&not_frames[..], &good, &bad_frame(), &not_frames, &good].concat(),
    ];
    for (index, demo) in demos.iter().enumerate() {
        let one_thread = crate::encode(demo, 1)?;
        assert!(index == 0 || stored_len(&one_thread)? >= not_frames.len());
        for max_threads in [2, 3, 4] {
            assert!(
                crate::encode(demo, max_threads)? == one_thread,
                "demo {index}, {max_threads} threads: another file"
            );
        }
        assert!(crate::decode(&one_thread, 4)? == *demo, "demo {index}");
    }
    Ok(())
}

#[test]
fn commands_demo_is_walked() -> anyhow::Result<()> {
    let demo = commands_demo();
    let file = crate::encode(&demo, 1)?;
    assert_eq!(stored_len(&file)?, 0);
    assert_eq!(crate::decode(&file, 1)?, demo);
    Ok(())
}

/// A match with float coordinates, then one whose `svc_serverdata` announces no extension.
fn two_matches_demo() -> Vec<u8> {
    [mvd1_float_demo(), commands_demo()].concat()
}

#[test]
fn second_match_starts_from_its_own_server_data() -> anyhow::Result<()> {
    let demo = two_matches_demo();
    let file = crate::encode(&demo, 1)?;
    assert_eq!(stored_len(&file)?, 0);
    assert_eq!(crate::decode(&file, 1)?, demo);
    Ok(())
}

/// Three matches with mode changes, 16-bit coordinates, float (MVD1), 16-bit again, then a
/// sound before the player's next origin.
fn width_switch_demo() -> Vec<u8> {
    const MVD_PEXT_1_FLOAT_COORDS: u32 = 1 << 0;
    const ALL_ORIGINS: u16 = 0b111;
    const FIRST_ORIGIN: u16 = 0b001;
    const PLAYER_1_VOICE: u16 = 1 << 3 | 1;
    let server_data = |extensions: &[&[u8]]| {
        let mut parts: Vec<&[u8]> = extensions.to_vec();
        let tail = [
            28u32.to_le_bytes().to_vec(),
            1u32.to_le_bytes().to_vec(),
            c_string("qw"),
            0u32.to_le_bytes().to_vec(),
            c_string("width switch"),
            vec![0; 40],
        ];
        parts.extend(tail.iter().map(Vec::as_slice));
        message(11, &parts)
    };
    let position = |player: u8, step: i16| [10 * step + 256 * i16::from(player), 3 * step, 24];
    let coords = |origin: [i16; 3]| origin.map(i16::to_le_bytes).concat();
    let float_coords =
        |origin: [i16; 3]| origin.map(|coord| f32::from(coord).to_le_bytes()).concat();
    let player_info = |player: u8, flags: u16, origin: &[u8]| {
        message(42, &[&[player], &flags.to_le_bytes(), &[0], origin])
    };
    let mut demo = Demo(Vec::new());
    demo.frame(0, 6, &server_data(&[]));
    for step in 0..40 {
        let mut payload = Vec::new();
        for player in 0..2 {
            let origin = coords(position(player, step));
            payload.extend(player_info(player, ALL_ORIGINS, &origin));
        }
        demo.frame(13, 6, &payload);
    }
    let mvd1_float_coords = MVD_PEXT_1_FLOAT_COORDS.to_le_bytes();
    demo.frame(0, 6, &server_data(&[b"MVD1", &mvd1_float_coords]));
    for step in 40..60 {
        let mut payload = Vec::new();
        for player in 0..2 {
            let origin = position(player, step);
            payload.extend(if step % 2 == 0 {
                player_info(player, ALL_ORIGINS, &float_coords(origin))
            } else {
                player_info(player, FIRST_ORIGIN, &f32::from(origin[0]).to_le_bytes())
            });
        }
        demo.frame(13, 6, &payload);
    }
    demo.frame(0, 6, &server_data(&[]));
    let sound = message(
        6,
        &[
            &PLAYER_1_VOICE.to_le_bytes(),
            &[1],
            &coords(position(0, 39)),
        ],
    );
    demo.frame(13, 6, &sound);
    for step in 40..60 {
        let mut payload = Vec::new();
        for player in 0..2 {
            let origin = coords(position(player, step));
            payload.extend(player_info(player, ALL_ORIGINS, &origin));
        }
        demo.frame(13, 6, &payload);
    }
    demo.0
}

#[test]
fn width_switch_demo_is_walked() -> anyhow::Result<()> {
    let demo = width_switch_demo();
    let file = crate::encode(&demo, 1)?;
    assert_eq!(parts(&file)?.segments.len(), 3);
    assert_eq!(crate::decode(&file, 1)?, demo);
    Ok(())
}

fn truncated_match_demo() -> Vec<u8> {
    let small = synthetic(&[(1, "{\"a\":"), (0, "1}")], false);
    let mut demo = small[..small.len() - 3].to_vec();
    demo.extend(several_segments(&small));
    demo
}

#[test]
fn frames_are_walked_again_after_a_truncated_match() -> anyhow::Result<()> {
    let demo = truncated_match_demo();
    let file = crate::encode(&demo, 1)?;
    let unframed_segment_or_two = 2 * MAX_RAW_LEN as usize;
    assert!(stored_len(&file)? < unframed_segment_or_two);
    assert_eq!(crate::decode(&file, 1)?, demo);
    Ok(())
}

/// Bytes that start no frame, then frames: the stored part runs to the first eight whole
/// frames (section 3.2).
fn resync_demos() -> [(&'static str, Vec<u8>, &'static str); 2] {
    let frames = |count: usize| [1, DEM_SET, 0, 0, 0, 0, 0, 0, 0, 0].repeat(count);
    let seven_then_eight = [vec![0; 100], frames(7), vec![0; 100], frames(20)].concat();
    let window_end = [vec![0; MAX_RAW_LEN as usize - 80], frames(28)].concat();
    [
        (
            "resync-seven.normal.mvdz",
            seven_then_eight,
            "zeros, 7 frames, zeros, 20 frames: 7 whole frames do not end the stored part",
        ),
        (
            "resync-window-end.normal.mvdz",
            window_end,
            "zeros, then 8 frames that end at the window end, then 20 more",
        ),
    ]
}

/// One frame of an unknown command: row (0, 0) of Plain gets 256 symbols, then a run of
/// its last one.
fn slow_row_demo() -> Vec<u8> {
    let symbols = std::iter::once(200).chain((1..=255).filter(|&byte| byte != 200));
    let mut payload: Vec<u8> = symbols.flat_map(|byte| [byte, 0, 0]).collect();
    payload.resize(MAX_RAW_LEN as usize - 6, 0);
    let mut demo = Demo(Vec::new());
    demo.frame(0, 1, &payload);
    demo.0
}

/// The demo cut into three parts at frame starts, each coded alone, the second stored.
fn cut_again(demo: &[u8]) -> anyhow::Result<Vec<u8>> {
    let mut starts = vec![0];
    while let Some(len) = crate::protocol::frame_len(&demo[*starts.last().unwrap_or(&0)..]) {
        starts.push(starts.last().unwrap_or(&0) + len);
    }
    let (first, second) = (starts[starts.len() / 3], starts[2 * starts.len() / 3]);
    let mut segments = parts(&crate::encode(&demo[..first], 1)?)?.segments;
    segments.extend(parts(&all_stored(&demo[first..second]))?.segments);
    segments.extend(parts(&crate::encode(&demo[second..], 1)?)?.segments);
    let trailer = Trailer {
        crc32: crc32fast::hash(demo),
        sha256: Sha256::digest(demo).into(),
    };
    Ok(Parts { trailer, segments }.build())
}

/// The format bounds work per segment only: a generous bound catches a quadratic decoder.
#[test]
fn slow_row_decodes_in_time() -> anyhow::Result<()> {
    let file = std::fs::read(dir().join("slow-row.normal.mvdz"))?;
    let start = std::time::Instant::now();
    assert_eq!(crate::decode(&file, 1)?.len(), MAX_RAW_LEN as usize);
    assert!(start.elapsed() < std::time::Duration::from_secs(10));
    Ok(())
}

/// One frame of three no-ops, then of four: 9 bytes that code in 9 (stored) and 10 bytes
/// that code in 9 (coded), section 3.2.
fn size_demos() -> [Vec<u8>; 2] {
    let mut tie = Demo(Vec::new());
    tie.frame(13, 6, &[1, 1, 1]);
    let mut win = Demo(Vec::new());
    win.frame(13, 6, &[1, 1, 1, 1]);
    [tie.0, win.0]
}

/// `svc_serverdata` with these extension tags and flags, then 28 unless `is_ended` is false.
fn server_data(extensions: &[(&[u8; 4], u32)], is_ended: bool) -> Vec<u8> {
    let mut parts = Vec::new();
    for (tag, flags) in extensions {
        parts.push(tag.to_vec());
        parts.push(flags.to_le_bytes().to_vec());
    }
    if is_ended {
        parts.extend([28u32.to_le_bytes().to_vec(), 1u32.to_le_bytes().to_vec()]);
        parts.extend([
            c_string("qw"),
            0u32.to_le_bytes().to_vec(),
            c_string("modes"),
        ]);
    }
    message(11, &parts.iter().map(Vec::as_slice).collect::<Vec<_>>())
}

/// Player and entity updates with coordinates of `coord_size` bytes and entity angles of
/// `angle_size`, then in mode 1 or 2 the residuals `i32::MAX` and `i32::MIN` on player 0.
fn moving_frames(demo: &mut Demo, coord_size: usize, angle_size: usize, count: u8) {
    const ORIGINS: u16 = 0b111;
    let coord = |value: i32| value.to_le_bytes()[..coord_size].to_vec();
    for step in 0..count {
        let position = i32::from(step) * 24;
        let origin = [coord(position), coord(-position), coord(16)].concat();
        let mut payload = message(42, &[&[1], &ORIGINS.to_le_bytes(), &[step % 4], &origin]);
        // entity 9: origins and all three angles
        let head: u16 = 9 | 1 << 9 | 1 << 10 | 1 << 11 | 1 << 12 | 1 << 15;
        let mut entities = vec![47];
        entities.extend_from_slice(&head.to_le_bytes());
        entities.push(1 << 0 | 1 << 1);
        for axis in 0..3 {
            entities.extend(coord(position + axis));
            entities.extend_from_slice(&(i32::from(step) * 300 + axis).to_le_bytes()[..angle_size]);
        }
        entities.extend_from_slice(&[0, 0]);
        payload.extend(entities);
        demo.frame(13, 6, &payload);
    }
    if coord_size == 4 {
        for x in [i32::MAX, i32::MAX - 1] {
            let origin = [x.to_le_bytes(), 0i32.to_le_bytes(), 0i32.to_le_bytes()].concat();
            demo.frame(
                13,
                6,
                &message(42, &[&[0], &ORIGINS.to_le_bytes(), &[0], &origin]),
            );
        }
    }
}

/// Announcements: type 249 with a flags word of 28 before MVD1, stored by its noise; zeros and a
/// skipped FTEX announcement, stored; mode 1 frames; MVD1 then FTEX; FTEX then MVD1; an
/// announcement without its 28; a bare 28 (sections 3.1 and 3.2).
fn modes_demo() -> Vec<u8> {
    const MVD_FLOAT_COORDS: u32 = 1 << 0;
    const FTE_FLOAT_COORDS: u32 = 1 << 15;
    let mut demo = Demo(Vec::new());
    let mut rng = Rng(0x00d1_ce5e);
    let noise: Vec<u8> = (0..1000).map(|_| rng.next() as u8).collect();
    let first = server_data(&[(b"XXXX", 28), (b"MVD1", MVD_FLOAT_COORDS)], true);
    demo.frame(0, 249, &[first, noise].concat());
    demo.0.extend_from_slice(&[0; 40]);
    demo.frame(0, 6, &server_data(&[(b"FTEX", FTE_FLOAT_COORDS)], true));
    demo.0.extend_from_slice(&[0; 40]);
    moving_frames(&mut demo, 4, 1, 30);
    let both = [(b"MVD1", MVD_FLOAT_COORDS), (b"FTEX", FTE_FLOAT_COORDS)];
    demo.frame(0, 6, &server_data(&both, true));
    moving_frames(&mut demo, 4, 2, 10);
    demo.frame(0, 6, &server_data(&[both[1], both[0]], true));
    demo.frame(0, 6, &server_data(&[(b"MVD1", MVD_FLOAT_COORDS)], false));
    moving_frames(&mut demo, 4, 2, 10);
    demo.frame(0, 6, &server_data(&[], true));
    moving_frames(&mut demo, 2, 1, 10);
    demo.0
}

/// One record of section 7.5: the index word, the field bytes with their chain bits, the body.
fn update_record(number: u16, fields: u32, body: &[u8]) -> Vec<u8> {
    let mut fields = fields;
    let mut fields_len = 1;
    for chain_bit in [23u32, 15, 7] {
        if fields >> (chain_bit + 1) != 0 {
            fields |= 1 << chain_bit;
            fields_len = fields_len.max(chain_bit as usize / 8 + 2);
        }
    }
    [
        &number.to_le_bytes()[..],
        &fields.to_le_bytes()[..fields_len],
        body,
    ]
    .concat()
}

fn update_message(time: f32, records: &[Vec<u8>]) -> Vec<u8> {
    message(86, &[&time.to_le_bytes(), &records.concat(), &[0, 0]])
}

/// Entity updates with coordinates of `coord_size` bytes and entity angles of `angle_size`:
/// a clear; a player with a prediction block and an entity moving for 12 messages; every
/// field at its long and at its short size; a removal and index 20000.
fn update_frames(demo: &mut Demo, coord_size: usize, angle_size: usize) {
    const REMOVE: u16 = 1 << 15;
    const MOVING: u32 = 1 << 1 | 1 << 2 | 1 << 3 | 1 << 4;
    let coord = |value: i32| value.to_le_bytes()[..coord_size].to_vec();
    let angle = |value: i32, size: usize| value.to_le_bytes()[..size].to_vec();
    let moving = |step: u8, angle_size: usize| {
        let step = i32::from(step);
        [
            coord(step * 24),
            coord(-step * 24),
            coord(16),
            angle(step * 3, angle_size),
            angle(0, angle_size),
            angle(step * 5, angle_size),
        ]
        .concat()
    };
    demo.frame(
        13,
        6,
        &update_message(1.0, &[REMOVE.to_le_bytes().to_vec()]),
    );
    for step in 0..12u8 {
        let weapon_frame: &[u8] = if step % 2 == 0 {
            &[5]
        } else {
            &[1 << 7 | 5, 1]
        };
        let prediction = [
            &[255][..],
            &[144, 1, 0, 0, 56, 255, 3],
            &(i16::from(step) * 40).to_le_bytes(),
            &(i16::from(step) * -40).to_le_bytes(),
            &[0, 0, 13],
            weapon_frame,
        ]
        .concat();
        let player = [moving(step, 2), prediction].concat();
        let entity = [vec![step], moving(step, angle_size)].concat();
        let records = [
            update_record(3, MOVING | 1 << 6, &player),
            update_record(40, MOVING | 1 << 0, &entity),
        ];
        demo.frame(
            13,
            6,
            &update_message(1.0 + f32::from(step) / 77.0, &records),
        );
    }
    let long_fields = 1 << 0 | 1 << 5 | 0x3f << 9 | 0x1f7b << 16 | 1 << 29;
    let long = [
        &[9, 1][..],
        &[1, 2, 3, 4],
        &[44, 1, 7, 0],
        &[6, 1, 2, 3, 4, 5],
        &[6, 200],
        &[9, 1 << 7 | 1, 2, 3],
        &[1, 0, 2, 0, 3, 0, 4, 0, 5, 6],
        &[7, 1 << 7, 8, 0],
        &[32, 32, 32],
        &[1, 2, 3, 4, 5],
        &[250],
        &[44, 1],
        &[1, 2],
    ]
    .concat();
    let short_fields = 1 << 0 | 1 << 10 | 1 << 11 | 1 << 19 | 1 << 20 | 1 << 22 | 1 << 27 | 1 << 29;
    let short = [
        &[9][..],
        &[1, 2],
        &[44, 7],
        &[1],
        &[9, 0, 3],
        &[7, 0],
        &[44],
    ]
    .concat();
    let far: u16 = 1 << 14 | (20000 - (1 << 14));
    let records = [
        (40 + REMOVE).to_le_bytes().to_vec(),
        update_record(41, long_fields, &long),
        update_record(42, short_fields, &short),
        [&far.to_le_bytes()[..], &[1], &[1 << 0, 9]].concat(),
    ];
    demo.frame(13, 6, &update_message(2.0, &records));
}

/// Section 7.5: command 86 before an announcement and with FTE2 lacking bit 3, a suffix both
/// times; modes 3, 4 and 5; in mode 5 a record with bone data and a record cut short, suffixes.
fn updates_demo() -> Vec<u8> {
    const REPLACEMENT_DELTAS: u32 = 1 << 3;
    const MVD_FLOAT_COORDS: u32 = 1 << 0;
    const FTE_FLOAT_COORDS: u32 = 1 << 15;
    let mut demo = Demo(Vec::new());
    update_frames(&mut demo, 2, 1);
    let updates = (b"FTE2", REPLACEMENT_DELTAS);
    demo.frame(0, 6, &server_data(&[updates], true));
    update_frames(&mut demo, 2, 1);
    let mvd_float = [updates, (b"MVD1", MVD_FLOAT_COORDS)];
    demo.frame(0, 6, &server_data(&mvd_float, true));
    update_frames(&mut demo, 4, 1);
    let fte_float = [(b"FTEX", FTE_FLOAT_COORDS), updates];
    demo.frame(0, 6, &server_data(&fte_float, true));
    update_frames(&mut demo, 4, 2);
    let bones = update_record(7, 1 << 18, &[1, 2, 3]);
    demo.frame(13, 6, &update_message(3.0, &[bones]));
    let cut = update_message(3.0, &[update_record(7, 1 << 1, &[1, 2, 3, 4])]);
    demo.frame(13, 6, &cut[..cut.len() - 3]);
    demo.frame(0, 6, &server_data(&[(b"FTE2", 1 << 1)], true));
    update_frames(&mut demo, 2, 1);
    demo.0
}

/// Payload edge cases of section 5.3: empty payloads, a command byte of 0 or 255, the
/// commands 24, 27 and 28, then bodies cut short after a command that fits.
fn payloads_demo() -> Vec<u8> {
    let mut demo = Demo(Vec::new());
    demo.frame(13, 1, &[]);
    demo.frame(13, 6, &[]);
    demo.hidden(13, &[]);
    demo.frame(13, 6, &[0, 5, 6]);
    demo.frame(13, 6, &[255, 1, 2]);
    let empty: &[&[u8]] = &[];
    let commands = [message(24, &[&[1]]), message(27, empty), message(28, empty)];
    demo.frame(13, 6, &[commands.concat(), message(1, empty)].concat());
    for short in [
        message(37, &[&[1, 2]]),
        message(23, &[&[3], &[1, 2]]),
        message(48, &[&[0, 0]]),
        message(47, &[&(5u16 | 1 << 13).to_le_bytes(), &[7]]),
    ] {
        demo.frame(13, 6, &[message(1, empty), short].concat());
    }
    demo.0
}

/// Section 7: one player updated twice in a frame, then after 33150 ms; a kind 2 frame
/// with time; player 255 and stat 255 of target 31; an entity with the model in both
/// flag bytes and a second extension byte; entity 88 heard as sound source 600; sounds
/// and beams from 32 and 33.
fn layouts_demo() -> Vec<u8> {
    const ORIGINS: u16 = 0b111;
    let coords = |x: i16, y: i16, z: i16| [x, y, z].map(i16::to_le_bytes).concat();
    let player = |number: u8, x: i16| {
        message(
            42,
            &[
                &[number],
                &ORIGINS.to_le_bytes(),
                &[0],
                &coords(x, 2 * x, 24),
            ],
        )
    };
    let empty: &[&[u8]] = &[];
    let mut demo = Demo(Vec::new());
    for step in 0..6 {
        demo.frame(13, 6, &[player(3, 40 * step), player(31, step)].concat());
    }
    demo.frame(13, 6, &[player(3, 260), player(3, 270)].concat());
    demo.frame(13, 6, &player(3, 300));
    for _ in 0..130 {
        demo.frame(255, 1, &[]);
    }
    demo.frame(13, 6, &player(3, 330));
    demo.0
        .extend_from_slice(&[50, DEM_SET, 1, 0, 0, 0, 2, 0, 0, 0]);
    demo.frame(13, 6, &player(3, 360));
    demo.frame(
        13,
        31 << 3 | 5,
        &[player(255, -5), message(3, &[&[255, 9]])].concat(),
    );
    let head_88: u16 = 88 + (1 << 9 | 1 << 10 | 1 << 11);
    let mut entities = vec![47];
    entities.extend_from_slice(&head_88.to_le_bytes());
    entities.extend(coords(-700, 300, 64));
    let head_model: u16 = 20 + (1 << 15);
    entities.extend_from_slice(&head_model.to_le_bytes());
    entities.extend_from_slice(&[1 << 2 | 1 << 7, 1 << 3 | 1 << 7, 1 << 1, 42]);
    entities.extend_from_slice(&[0, 0]);
    demo.frame(13, 6, &entities);
    let sound = |number: u16| {
        message(
            6,
            &[
                &(number << 3 | 1).to_le_bytes(),
                &[2],
                &coords(-700, 300, 64),
            ],
        )
    };
    let beam = |number: u16| {
        message(
            23,
            &[
                &[5],
                &number.to_le_bytes(),
                &coords(1, 2, 3),
                &coords(9, 8, 7),
            ],
        )
    };
    demo.frame(
        13,
        6,
        &[
            sound(600),
            sound(32),
            sound(33),
            beam(32),
            beam(33),
            message(1, empty),
        ]
        .concat(),
    );
    demo.0
}

/// Hidden payloads of section 7.4: a record then a suffix; the first 28 bytes of a record
/// at the payload end, completed by the next frame's time byte; players 40 and 200; the
/// grid ends 32767 and -32768; the word one above `grid(1)`.
fn hidden_demo() -> Vec<u8> {
    let record = |player: u8, angles: [f32; 3], impulse: u8| {
        let block = usercmd_block(player, 0, 13, angles, [320, 0, 0], [0, impulse]);
        [
            &(block.len() as u32).to_le_bytes()[..],
            &1u16.to_le_bytes(),
            &block,
        ]
        .concat()
    };
    let hidden_payload = |demo: &mut Demo, time: u8, payload: &[u8]| {
        demo.0.extend_from_slice(&[time, 3, 0, 0, 0, 0]);
        demo.0
            .extend_from_slice(&(payload.len() as u32).to_le_bytes());
        demo.0.extend_from_slice(payload);
    };
    let ends = [f32::from_bits(0x4333_fe98), -180.0, 0.0];
    let mut demo = Demo(Vec::new());
    for tick in 0..4 {
        hidden_payload(&mut demo, 13, &record(40 + tick, ends, 0));
        hidden_payload(&mut demo, 0, &record(200, [0.0; 3], tick));
    }
    hidden_payload(
        &mut demo,
        13,
        &[record(40, ends, 0), vec![1, 2, 3]].concat(),
    );
    let off_grid = [f32::from_bits(0x3bb4_0001), 0.0, 0.0];
    hidden_payload(&mut demo, 13, &record(40, off_grid, 0));
    let prefix = record(41, ends, 13);
    hidden_payload(&mut demo, 13, &prefix[..prefix.len() - 1]);
    hidden_payload(&mut demo, 13, &record(41, ends, 0));
    demo.0
}

/// The size tie is stored, the one-byte win coded; the modes demo has these segments.
#[test]
fn section_3_vectors_cut_as_specified() -> anyhow::Result<()> {
    let [tie, win] = size_demos();
    let tie_file = crate::encode(&tie, 1)?;
    assert_eq!((tie.len(), stored_len(&tie_file)?), (9, 9));
    let win_file = crate::encode(&win, 1)?;
    assert_eq!((win.len(), stored_len(&win_file)?), (10, 0));
    assert_eq!(parts(&win_file)?.segments[0].len(), SEGMENT_FIELDS_SIZE + 9);
    let demo = modes_demo();
    let file = crate::encode(&demo, 1)?;
    let modes: Vec<Option<u8>> = parts(&file)?
        .segments
        .iter()
        .map(|segment| {
            let coded_len = segment.len() - SEGMENT_FIELDS_SIZE;
            let raw_len = parse_segment_header(coded_len, segment)?.raw_len() as usize;
            anyhow::Ok((coded_len < raw_len).then(|| segment[SEGMENT_FIELDS_SIZE]))
        })
        .collect::<anyhow::Result<_>>()?;
    assert_eq!(modes, [None, None, Some(1), Some(2), Some(0)]);
    let updates_file = crate::encode(&updates_demo(), 1)?;
    let update_modes: Vec<u8> = parts(&updates_file)?
        .segments
        .iter()
        .map(|segment| segment[SEGMENT_FIELDS_SIZE])
        .collect();
    assert_eq!(update_modes, [0, 3, 4, 5, 0]);
    for demo in [
        demo,
        payloads_demo(),
        layouts_demo(),
        hidden_demo(),
        updates_demo(),
    ] {
        let file = crate::encode(&demo, 1)?;
        assert_eq!(crate::decode(&file, 1)?, demo);
    }
    Ok(())
}

/// None without the sample8 demos.
fn all_vectors() -> anyhow::Result<Option<Vec<Vector>>> {
    let Some(duel) = duel() else {
        return Ok(None);
    };
    // sample8 lacks the stratified demo: its first bytes are then those the committed
    // vector decodes to, which `vectors_decode` checks against the manifest
    let fte = match sample("03fc8ec2603c3862cbc64fd746adf4a662921951fbb189c666f6cc84d85c1673") {
        Some(demo) => demo[..300_000].to_vec(),
        None => crate::decode(&std::fs::read(dir().join("float-fte.normal.mvdz"))?, 1)?,
    };
    let prewar = match test_data("mvd")
        .and_then(|dir| std::fs::read(dir.join("replacement_deltas_prewar[dm3].mvd")).ok())
    {
        Some(demo) => demo,
        None => crate::decode(&std::fs::read(dir().join("updates-prewar.normal.mvdz"))?, 1)?,
    };
    let mvd1 = mvd1_float_demo();
    let mut vectors: Vec<Vector> = Vec::new();
    let mut add = |name: &str, file: Vec<u8>, demo: &[u8], how: &str| {
        vectors.push((name.to_string(), file, Some(demo.to_vec()), how.to_string()));
    };
    let encode_any = |demo: &[u8]| anyhow::Ok(crate::encode(demo, 1)?);
    let duel_source = "duel = sample8 demo 3fe477dc...1416";
    add(
        "duel.normal.mvdz",
        encode_any(&duel)?,
        &duel,
        &format!("{duel_source}; compress"),
    );
    add(
        "duel-truncated.normal.mvdz",
        encode_any(&duel[..150_000])?,
        &duel[..150_000],
        "the first 150000 bytes of duel (ends inside a frame)",
    );
    let mut rng = Rng(0x1234);
    let random: Vec<u8> = Vec::from_fn(3000, |_| rng.next() as u8);
    add(
        "float-mvd1.normal.mvdz",
        encode_any(&mvd1)?,
        &mvd1,
        "synthetic demo with MVD1 float coordinates (two players, sounds)",
    );
    add(
        "float-fte.normal.mvdz",
        encode_any(&fte)?,
        &fte,
        "the first 300000 bytes of stratified demo 03fc8ec2 (FTE float coordinates)",
    );
    add(
        "updates-prewar.normal.mvdz",
        encode_any(&prewar)?,
        &prewar,
        "25 s of prewar on dm3 recorded by mvdsv with replacement deltas (mode 3)",
    );
    let escapes = escapes();
    add(
        "escapes.normal.mvdz",
        encode_any(&escapes)?,
        &escapes,
        "synthetic demo with unknown commands and lying hidden blocks",
    );
    let multi_demoinfo = several_segments(&multi_demoinfo());
    add(
        "demoinfo-multi.normal.mvdz",
        encode_any(&multi_demoinfo)?,
        &multi_demoinfo,
        "synthetic demo carrying a 3-block KTX demoinfo twice, repeated to several segments",
    );
    add(
        "random.normal.mvdz",
        encode_any(&random)?,
        &random,
        "3000 random bytes",
    );
    let framed = synthetic(&[(1, "{\"a\":"), (0, "1}")], false);
    add(
        "framed-as-stored.mvdz",
        all_stored(&framed),
        &framed,
        "synthetic demo forced to a stored segment",
    );
    add("empty.normal.mvdz", encode_any(b"")?, b"", "an empty demo");
    let usercmd = usercmd_demo();
    add(
        "usercmd.normal.mvdz",
        encode_any(&usercmd)?,
        &usercmd,
        "synthetic demo with usercmd hidden blocks (4 players, angles on and off the grid, other type-1 lengths)",
    );
    let usercmd_segments = several_segments(&usercmd);
    add(
        "usercmd.normal.segments.mvdz",
        encode_any(&usercmd_segments)?,
        &usercmd_segments,
        "the same, repeated to several segments",
    );
    let commands = commands_demo();
    add(
        "commands.normal.mvdz",
        encode_any(&commands)?,
        &commands,
        "synthetic demo with every frame type, known and opaque commands, the playerinfo, packet-entity, sound and temp-entity forms, then FTE entity extensions",
    );
    let protocol_change = protocol_change_demo();
    add(
        "protocol-change.normal.mvdz",
        encode_any(&protocol_change)?,
        &protocol_change,
        "synthetic demo whose third segment announces a change to MVD1 float coordinates",
    );
    let two_matches = two_matches_demo();
    add(
        "two-matches.normal.mvdz",
        encode_any(&two_matches)?,
        &two_matches,
        "synthetic demo of two matches: float coordinates (MVD1), then a server data without extensions, which resets the protocol state",
    );
    let width_switch = width_switch_demo();
    add(
        "width-switch.normal.mvdz",
        encode_any(&width_switch)?,
        &width_switch,
        "synthetic demo of three matches with mode changes, 16-bit coordinates, float (MVD1), 16-bit again, then a sound before the player's next origin",
    );
    let truncated_match = truncated_match_demo();
    add(
        "truncated-match.normal.mvdz",
        encode_any(&truncated_match)?,
        &truncated_match,
        "synthetic demo of a match cut off inside its last frame, then whole matches: the frames are walked again after the break (section 3)",
    );
    let oversized = oversized_frame_demo();
    add(
        "oversized-frame.normal.mvdz",
        encode_any(&oversized)?,
        &oversized,
        "synthetic demo with 384 KiB of nops in one frame, cut at 256 KiB, then more frames (section 3)",
    );
    let entity_words = entity_words_demo();
    add(
        "entity-words.normal.mvdz",
        encode_any(&entity_words)?,
        &entity_words,
        "synthetic demo with a packet of 120000 entity words, in descending order",
    );
    for (name, has_frames_before, bad_count, how) in [
        (
            "bad-frame-middle",
            true,
            1,
            "a player info cut short between good frames: a suffix (section 5.3)",
        ),
        (
            "bad-frame-first",
            false,
            1,
            "a player info cut short first, then good frames",
        ),
        (
            "bad-frame-run",
            true,
            3,
            "three frames with a player info cut short between good ones",
        ),
    ] {
        let demo = bad_frames_demo(has_frames_before, bad_count);
        add(
            &format!("{name}.normal.mvdz"),
            encode_any(&demo)?,
            &demo,
            how,
        );
    }
    let avoided = avoided_failures_demo();
    add(
        "avoided-failures.normal.mvdz",
        encode_any(&avoided)?,
        &avoided,
        "commands whose bodies end past their payload or fail a test, among them 23 and 3 at a payload end: suffixes (section 5.3)",
    );
    let mut stored_frame = Demo(Vec::new());
    stored_frame.frame(100, 6, &[2, 1, 2, 3]);
    add(
        "stored-frame.normal.mvdz",
        encode_any(&stored_frame.0)?,
        &stored_frame.0,
        "one frame that codes longer than it is: stored, with its duration (section 3.2)",
    );
    let mut type1 = mvd1;
    type1[1] = 1;
    add(
        "announce-type1.normal.mvdz",
        encode_any(&type1)?,
        &type1,
        "float-mvd1 with its server data in a frame of type 1 (section 3.2)",
    );
    for (name, demo, how) in resync_demos() {
        add(name, encode_any(&demo)?, &demo, how);
    }
    let slow = slow_row_demo();
    add(
        "slow-row.normal.mvdz",
        encode_any(&slow)?,
        &slow,
        "one 256 KiB frame whose plain bytes fill a row of 256 symbols and then hit its last one: slow to decode",
    );
    let [tie, win] = size_demos();
    add(
        "size-tie.normal.mvdz",
        encode_any(&tie)?,
        &tie,
        "a frame of 9 bytes whose mode and range bytes are 9: stored (section 3.2)",
    );
    add(
        "size-win.normal.mvdz",
        encode_any(&win)?,
        &win,
        "a frame of 10 bytes whose mode and range bytes are 9: coded (section 3.2)",
    );
    for (name, demo, how) in [
        (
            "modes.normal.mvdz",
            modes_demo(),
            "announcements: type 249 with flags 28 before MVD1 (stored), zeros with a skipped FTEX one, mode 1 frames with i32 extremes, MVD1 then FTEX, FTEX then MVD1, no 28, bare 28 (sections 3.1, 3.2)",
        ),
        (
            "updates.normal.mvdz",
            updates_demo(),
            "command 86: a suffix before an announcement, modes 3, 4 and 5 with a clear, a moving player and entity, every field long and short, a removal and index 20000, then bone data and a cut record as suffixes, a suffix again after FTE2 without bit 3 (sections 3.1, 7.5)",
        ),
        (
            "payloads.normal.mvdz",
            payloads_demo(),
            "empty ordinary and hidden payloads, command bytes 0 and 255, commands 24, 27, 28, then 37, 23, 48 and 47 cut short after a command that fits (section 5.3)",
        ),
        (
            "layouts.normal.mvdz",
            layouts_demo(),
            "a player twice in a frame, a clamped interval, a timed kind 2 frame, player 255 and stat 255, model bits in both entity flag bytes, sound source 600 for entity 88, sounds and beams from 32 and 33 (section 7)",
        ),
        (
            "hidden.normal.mvdz",
            hidden_demo(),
            "usercmd records: then a suffix, 28 bytes at a payload end, players 40 and 200, grid ends, the word 0x3BB40001 (section 7.4)",
        ),
    ] {
        add(name, encode_any(&demo)?, &demo, how);
    }
    let escapes_cut = cut_again(&escapes)?;
    add(
        "escapes.cut.mvdz",
        escapes_cut,
        &escapes,
        "escapes coded as three parts, the second stored: other cuts than the encoder's",
    );
    let mut claims = parts(&encode_any(&commands)?)?;
    claims.segments[0][4] ^= 1;
    claims.trailer.sha256 = [0; 32];
    add(
        "claims.mvdz",
        claims.build(),
        &commands,
        "commands with a wrong segment duration and SHA-256: decoded, refused by a verifier (section 8)",
    );
    hostile(&mut vectors)?;
    Ok(Some(vectors))
}

#[test]
fn vectors_reproduce() -> anyhow::Result<()> {
    let Some(vectors) = all_vectors()? else {
        eprintln!("vector sources not cached, skipping");
        return Ok(());
    };
    if std::env::var_os("MVDZ_WRITE_VECTORS").is_some() {
        let _ = std::fs::create_dir_all(dir());
        for entry in std::fs::read_dir(dir())? {
            let path = entry?.path();
            if path
                .extension()
                .is_some_and(|extension| extension == "mvdz")
            {
                std::fs::remove_file(path)?;
            }
        }
        let mut manifest_text = String::from(
            "# file\tdecoded_sha256 or \"error: <message>\"\tdecoded_size\thow it was made\n# Valid files must decode to the SHA-256; hostile files must be refused. The message is the reference's: another decoder should report the same category (the Error variants; FORMAT.md), in its own words.\n# Files named *.normal.* are exact encoder output: an encoder must write them byte for byte. The other valid files are made by hand.\n",
        );
        for (name, file, demo, how) in &vectors {
            std::fs::write(dir().join(name), file)?;
            if let Some(demo) = demo {
                writeln!(
                    manifest_text,
                    "{name}\t{}\t{}\t{how}",
                    hex(&Sha256::digest(demo)),
                    demo.len()
                )?;
            } else {
                let refusal = crate::decode(file, 1)
                    .err()
                    .context("a hostile vector decodes")?;
                writeln!(manifest_text, "{name}\terror: {refusal}\t-\t{how}")?;
            }
        }
        std::fs::write(dir().join("MANIFEST.tsv"), manifest_text)?;
        return Ok(());
    }
    let rows = manifest()?;
    assert_eq!(rows.len(), vectors.len(), "the manifest lists every vector");
    for (name, file, _, _) in &vectors {
        let committed = std::fs::read(dir().join(name)).with_context(|| name.clone())?;
        assert!(
            committed == *file,
            "{name}: the encoder no longer reproduces the committed vector"
        );
    }
    Ok(())
}
