use super::common::*;
use crate::format::{HEADER_SIZE, TRAILER_SIZE};
use crate::{Error, Info};
use anyhow::Context as _;
use pretty_assertions::assert_eq;
use sha2::{Digest, Sha256};
use std::assert_matches;
use std::io::Cursor;
use std::time::Duration;

#[test]
fn info_describes_the_demo() -> anyhow::Result<()> {
    let small = synthetic(&[(0, "{\"x\":1}")], false);
    for demo in [small.clone(), several_segments(&small)] {
        let file = crate::encode(&demo, 1)?;
        let info = Info::read(Cursor::new(&file))?;
        assert_eq!(&file[..4], b"MVDZ");
        assert_eq!(info.size(), demo.len() as u64);
        let duration = Duration::from_millis(
            (0..50).map(|frame| 13 + frame % 3).sum::<u64>() * (demo.len() / small.len()) as u64
                + 5 * (demo.len() / small.len()) as u64,
        );
        assert_eq!(info.duration(), duration);
        assert_eq!(info.crc32(), crc32fast::hash(&demo));
        assert_eq!(*info.sha256(), <[u8; 32]>::from(Sha256::digest(&demo)));
        let file_parts = parts(&file)?;
        assert_eq!(
            file_parts.trailer.bytes(),
            file[file.len() - TRAILER_SIZE..]
        );
        assert_eq!(
            file_parts.segments.len() > 1,
            demo.len() > crate::format::MAX_RAW_LEN as usize
        );
        assert_eq!(
            readers_agree(&file, "info").context("every reader refuses")?,
            demo
        );
        let mut trailing = file;
        trailing.push(0);
        assert_eq!(
            Info::read(Cursor::new(&trailing)),
            Err(Error::Corrupt("trailing bytes"))
        );
    }
    Ok(())
}

/// FORMAT.md 2: `1 <= len <= raw_len <= 262144` needs no decoding.
#[test]
fn info_refuses_bad_segment_lengths() -> anyhow::Result<()> {
    let file_parts = parts(&crate::encode(&synthetic(&[], false), 1)?)?;
    let cases = [
        (0, "empty segment"),
        (
            u32::try_from(crate::format::MAX_RAW_LEN)? + 1,
            "segment too large",
        ),
        (1, "coded length"),
    ];
    for (raw_len, message) in cases {
        let mut edited = file_parts.clone();
        edited.segments[0][..4].copy_from_slice(&raw_len.to_le_bytes());
        assert_eq!(
            Info::read(Cursor::new(edited.build())),
            Err(Error::Corrupt(message))
        );
    }
    Ok(())
}

#[test]
fn verify_checks_the_claims() -> anyhow::Result<()> {
    /// Of `duration_ms` in a segment's fields.
    const DURATION_OFFSET: usize = 4;
    let file = crate::encode(&several_segments(&synthetic(&[], false)), 2)?;
    crate::verify(&file[..], 2)?;
    let file_parts = parts(&file)?;
    let mut edited = file_parts.clone();
    edited.trailer.sha256[0] ^= 1;
    assert_eq!(
        crate::verify(&edited.build()[..], 2),
        Err(Error::Corrupt("trailer SHA-256"))
    );
    let mut edited = file_parts.clone();
    edited.trailer.crc32 ^= 1;
    assert_eq!(
        crate::verify(&edited.build()[..], 2),
        Err(Error::Corrupt("demo checksum"))
    );
    let mut edited = file_parts;
    edited.segments[0][DURATION_OFFSET] ^= 1;
    assert_eq!(
        crate::verify(&edited.build()[..], 1),
        Err(Error::Corrupt("duration"))
    );
    Ok(())
}

#[test]
fn wrong_trailer_fields_are_refused() -> anyhow::Result<()> {
    let demo = several_segments(&synthetic(&[], false));
    let file = crate::encode(&demo, 1)?;
    let file_parts = parts(&file)?;
    assert!(file_parts.segments.len() >= 3);
    assert_eq!(file_parts.build(), file);
    let mut edited = file_parts.clone();
    edited.trailer.crc32 ^= 1;
    assert!(readers_agree(&edited.build(), "crc").is_none());
    // the SHA-256 names the demo: decoding does not recompute it
    let mut edited = file_parts.clone();
    edited.trailer.sha256[31] ^= 1;
    assert_eq!(
        readers_agree(&edited.build(), "sha256").context("every reader refuses")?,
        demo
    );
    let mut trailing = file.clone();
    trailing.push(0);
    assert!(readers_agree(&trailing, "trailing byte").is_none());
    let mut edited = file_parts.clone();
    edited.segments.pop();
    assert!(readers_agree(&edited.build(), "dropped segment").is_none());
    let mut edited = file_parts;
    edited.segments.swap(1, 2);
    assert!(readers_agree(&edited.build(), "swapped segments").is_none());
    let mut other_version = file.clone();
    other_version[4] = 2;
    assert_matches!(
        crate::decode(&other_version, 1),
        Err(crate::Error::UnsupportedVersion)
    );
    assert!(readers_agree(&other_version, "version").is_none());
    let mut other_magic = file.clone();
    other_magic[0] = b'N';
    assert_matches!(crate::decode(&other_magic, 1), Err(crate::Error::NotMvdz));
    for cut in [
        0,
        3,
        HEADER_SIZE - 1,
        HEADER_SIZE,
        HEADER_SIZE + 1,
        file.len() / 2,
        file.len() - 1,
    ] {
        assert!(readers_agree(&file[..cut], "cut").is_none(), "cut at {cut}");
    }
    Ok(())
}

#[test]
fn demoinfo_multi_block_round_trip() -> anyhow::Result<()> {
    let parts = [
        (1, "{\"a\":1,"),
        (2, "\"b\":2"),
        (0, "}"),
        (1, "{\"a\":3,"),
        (2, "\"b\":4"),
        (0, "}"),
    ];
    let small = synthetic(&parts, false);
    for demo in [small.clone(), several_segments(&small)] {
        let file = crate::encode(&demo, 1)?;
        assert_eq!(
            readers_agree(&file, "demoinfo").context("every reader refuses")?,
            demo
        );
    }
    Ok(())
}

#[test]
fn truncated_demo_round_trips() -> anyhow::Result<()> {
    let small = synthetic(&[], true);
    let long = [
        several_segments(&synthetic(&[], false)),
        small[small.len() - 4..].to_vec(),
    ]
    .concat();
    for demo in [small, long] {
        let file = crate::encode(&demo, 1)?;
        assert_eq!(
            readers_agree(&file, "truncated").context("every reader refuses")?,
            demo
        );
    }
    if let Some(duel) = duel() {
        assert_eq!(
            crate::decode(&crate::encode(&duel[..1], 1)?, 1)?,
            &duel[..1]
        );
        for cut in [1000, 123_457, duel.len() / 2 + 3, duel.len() - 1] {
            let file = crate::encode(&duel[..cut], 1)?;
            assert_eq!(crate::decode(&file, 2)?, &duel[..cut], "cut {cut}");
        }
    }
    Ok(())
}

#[test]
fn sha256_is_not_checked_on_decode() -> anyhow::Result<()> {
    let demo = synthetic(&[(1, "{\"a\":"), (0, "1}")], false);
    let file = crate::encode(&demo, 1)?;
    let mut file_parts = parts(&file)?;
    file_parts.trailer.sha256 = [0xff; 32];
    let other = file_parts.build();
    let decoded = crate::decode(&other, 1)?;
    assert_eq!(decoded, demo);
    let mut read = Vec::new();
    std::io::Read::read_to_end(&mut crate::Decoder::new(Cursor::new(&other))?, &mut read)?;
    assert_eq!(read, decoded);
    let demo = synthetic(&[], false);
    let file = crate::encode(&[demo, vec![0; 5000]].concat(), 1)?;
    let intact = crate::decode(&file, 1)?;
    let mut bad = file;
    let at = (0..bad.len())
        .rev()
        .find(|&at| bad[at] != 0 && at > 200)
        .context("a non-zero byte")?;
    bad[at - 100] ^= 0x40;
    assert!(crate::decode(&bad, 1).is_err());
    assert!(!intact.is_empty());
    Ok(())
}

/// Short files: the same error kind as the decoder.
#[test]
fn short_files_are_refused_as_by_the_decoder() -> anyhow::Result<()> {
    let file = crate::encode(&[], 1)?;
    assert_eq!(file.len(), HEADER_SIZE + TRAILER_SIZE);
    for len in [0, 3, 4, 8, 30, HEADER_SIZE + TRAILER_SIZE - 1] {
        let short = &file[..len];
        let info_error = Info::read(Cursor::new(short)).err();
        let decoder_error = crate::decode(short, 1).err();
        let is_same_kind = match (info_error, decoder_error) {
            (Some(Error::Corrupt(_)), Some(Error::Corrupt(_))) => true,
            (info_error, decoder_error) => info_error.is_some() && info_error == decoder_error,
        };
        assert!(
            is_same_kind,
            "{len} bytes: {info_error:?}, {decoder_error:?}"
        );
    }
    Ok(())
}
