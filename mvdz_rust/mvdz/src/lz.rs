//! The blob bytes of a segment as LZ77 tokens (FORMAT.md 6.6): a literal byte, or a
//! match that copies bytes already produced. Three streams code them, with the models every
//! other stream uses.

use crate::error::{Error, Result};
use crate::math::bucket;
use crate::memory::try_with_capacity;
use crate::rans::{StreamDecoder, StreamSymbols, StreamWriter};
use crate::streams::{FIRST_BLOB_STREAM, LZ_DISTANCE, LZ_LENGTH, LZ_LITERAL};

/// The blob bytes of one segment as the encoder codes them.
#[derive(Debug)]
pub(crate) struct Tokens {
    /// Each under the byte before it, 0 before the first byte, and its blob class.
    pub(crate) literals: StreamSymbols,
    /// One per token, 0 for a literal.
    pub(crate) lengths: StreamSymbols,
    /// One per match.
    pub(crate) distances: StreamSymbols,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Token {
    Literal(u8),
    Match { len: usize, distance: usize },
}

/// `blobs`: the id and length of each blob stream that makes up `bytes`, in order.
pub(crate) fn tokens(bytes: &[u8], blobs: impl Iterator<Item = (usize, usize)>) -> Tokens {
    code(bytes, &parse(bytes), blobs)
}

/// `tokens` as their streams code them; `bytes` is what they expand to.
pub(crate) fn code(
    bytes: &[u8],
    tokens: &[Token],
    blobs: impl Iterator<Item = (usize, usize)>,
) -> Tokens {
    let mut classes = BlobClasses::new(blobs);
    let mut literals = StreamWriter::default();
    let mut lengths = StreamWriter::default();
    let mut distances = StreamWriter::default();
    let mut position = 0usize;
    let mut previous_len = 0;
    for &token in tokens {
        let class = classes.at(position);
        let len = match token {
            Token::Literal(byte) => {
                let before = position.checked_sub(1).and_then(|before| bytes.get(before));
                let previous_byte = before.copied().unwrap_or(0);
                literals.push_symbol(u32::from(previous_byte) | class << 8, byte);
                position += 1;
                0
            }
            Token::Match { len, distance } => {
                distances.push_value(bucket_context(len) | class << 6, coded_value(distance));
                position += len;
                len
            }
        };
        lengths.push_value(bucket_context(previous_len) | class << 6, coded_value(len));
        previous_len = len;
    }
    Tokens {
        literals: literals.finish(),
        lengths: lengths.finish(),
        distances: distances.finish(),
    }
}

/// The canonical parse (FORMAT.md 8): the longest of at most `MAX_CHAIN` earlier
/// positions with the same hash, the nearest of equally long ones; a literal instead
/// where the next position has a longer match.
pub(crate) fn parse(bytes: &[u8]) -> Vec<Token> {
    const MIN_MATCH: usize = 4;
    let mut chains = Chains::new(bytes);
    let mut tokens = Vec::new();
    let mut position = 0;
    while position < bytes.len() {
        let (len, start) = chains.longest_match(position);
        chains.insert(position);
        let is_match = len >= MIN_MATCH && chains.longest_match(position + 1).0 <= len;
        if !is_match {
            tokens.push(Token::Literal(bytes[position]));
            position += 1;
            continue;
        }
        tokens.push(Token::Match {
            len,
            distance: position - start,
        });
        for covered_position in position + 1..position + len {
            chains.insert(covered_position);
        }
        position += len;
    }
    tokens
}

/// The `len` blob bytes of a segment from its tokens; `decoders` by stream id.
pub(crate) fn expand(
    decoders: &mut [StreamDecoder],
    len: usize,
    blobs: impl Iterator<Item = (usize, usize)>,
) -> Result<Vec<u8>> {
    let corrupt = Error::Corrupt("blob tokens");
    let mut classes = BlobClasses::new(blobs);
    let mut bytes: Vec<u8> = try_with_capacity(len)?;
    let mut previous_len = 0;
    while bytes.len() < len {
        let class = classes.at(bytes.len());
        let token_len = decoders[LZ_LENGTH]
            .value(bucket_context(previous_len) | class << 6)
            .ok_or(corrupt)?;
        let token_len = usize::try_from(token_len).map_err(|_| corrupt)?;
        if token_len == 0 {
            let previous_byte = bytes.last().copied().unwrap_or(0);
            let literal = decoders[LZ_LITERAL].symbol(u32::from(previous_byte) | class << 8);
            bytes.push(literal.ok_or(corrupt)?);
        } else {
            let distance = decoders[LZ_DISTANCE]
                .value(bucket_context(token_len) | class << 6)
                .ok_or(corrupt)?;
            let distance = usize::try_from(distance).map_err(|_| corrupt)?;
            let is_inside =
                distance >= 1 && distance <= bytes.len() && token_len <= len - bytes.len();
            if !is_inside {
                return Err(corrupt);
            }
            // byte by byte: a match may run into the bytes it produces
            for _ in 0..token_len {
                bytes.push(bytes[bytes.len() - distance]);
            }
        }
        previous_len = token_len;
    }
    Ok(bytes)
}

/// Which blob stream a blob byte belongs to, part of the context of its token.
struct BlobClasses<I> {
    blobs: I,
    end: usize,
    class: u32,
}

impl<I: Iterator<Item = (usize, usize)>> BlobClasses<I> {
    fn new(blobs: I) -> Self {
        Self {
            blobs,
            end: 0,
            class: 0,
        }
    }

    /// The class of the blob byte at `position`, which never goes back.
    fn at(&mut self, position: usize) -> u32 {
        const MAX_CLASS: usize = 255;
        while position >= self.end {
            let Some((stream, len)) = self.blobs.next() else {
                break;
            };
            self.end += len;
            self.class = (stream - FIRST_BLOB_STREAM).min(MAX_CLASS) as u32;
        }
        self.class
    }
}

/// The earlier positions of the encoder's parse, by the hash of their four bytes.
struct Chains<'a> {
    bytes: &'a [u8],
    /// The latest position of each hash.
    latest: Vec<u32>,
    /// For each position the one before it with the same hash.
    earlier: Vec<u32>,
}

impl<'a> Chains<'a> {
    const HASH_BITS: u32 = 15;
    const NONE: u32 = u32::MAX;

    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            latest: vec![Self::NONE; 1 << Self::HASH_BITS],
            earlier: vec![Self::NONE; bytes.len()],
        }
    }

    fn hash(&self, position: usize) -> Option<usize> {
        let first_four = self.bytes.get(position..)?.first_chunk::<4>()?;
        let product = u32::from_le_bytes(*first_four).wrapping_mul(0x9E37_79B1);
        Some((product >> (32 - Self::HASH_BITS)) as usize)
    }

    fn insert(&mut self, position: usize) {
        if let Some(slot) = self.hash(position) {
            self.earlier[position] = self.latest[slot];
            self.latest[slot] = position as u32;
        }
    }

    /// The length and start of the longest match of `position`, 0 without one.
    fn longest_match(&self, position: usize) -> (usize, usize) {
        const MAX_CHAIN: usize = 32;
        let (mut best_len, mut best_start) = (0, 0);
        let mut candidate = (self.hash(position)).map_or(Self::NONE, |slot| self.latest[slot]);
        let mut steps = 0;
        while candidate != Self::NONE && steps < MAX_CHAIN {
            let start = candidate as usize;
            let len = common_prefix_len(&self.bytes[start..], &self.bytes[position..]);
            if len > best_len {
                (best_len, best_start) = (len, start);
            }
            candidate = self.earlier[start];
            steps += 1;
        }
        (best_len, best_start)
    }
}

fn bucket_context(value: usize) -> u32 {
    u32::from(bucket(coded_value(value)).0)
}

/// A length or distance as its stream codes it: within the blob bytes of one segment.
fn coded_value(value: usize) -> i32 {
    (value as u32).cast_signed()
}

fn common_prefix_len(earlier: &[u8], later: &[u8]) -> usize {
    earlier
        .iter()
        .zip(later)
        .take_while(|(earlier_byte, later_byte)| earlier_byte == later_byte)
        .count()
}

#[cfg(test)]
mod tests {
    use super::{Token, parse};
    use crate::tests::common::Rng;
    use pretty_assertions::assert_eq;

    fn replay(tokens: &[Token]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for &token in tokens {
            match token {
                Token::Literal(byte) => bytes.push(byte),
                Token::Match { len, distance } => {
                    for _ in 0..len {
                        bytes.push(bytes[bytes.len() - distance]);
                    }
                }
            }
        }
        bytes
    }

    #[test]
    fn parse_takes_the_longest_match_the_nearest_of_equal_ones() {
        let literals =
            |text: &[u8]| -> Vec<Token> { text.iter().map(|&byte| Token::Literal(byte)).collect() };
        // "abcd" occurs twice before the last one: the nearer start wins
        let mut expected = literals(b"abcdX");
        expected.push(Token::Match {
            len: 4,
            distance: 5,
        });
        expected.push(Token::Literal(b'Y'));
        expected.push(Token::Match {
            len: 4,
            distance: 5,
        });
        assert_eq!(parse(b"abcdXabcdYabcd"), expected);
        // a match may overlap the bytes it produces
        let mut expected = literals(b"a");
        expected.push(Token::Match {
            len: 9,
            distance: 1,
        });
        assert_eq!(parse(b"aaaaaaaaaa"), expected);
        // the next position has a longer match: a literal first
        let mut expected = literals(b"abcdXbcdefgYa");
        expected.push(Token::Match {
            len: 6,
            distance: 8,
        });
        assert_eq!(parse(b"abcdXbcdefgYabcdefg"), expected);
        // three equal bytes are under the shortest match
        assert_eq!(parse(b"abcXabc"), literals(b"abcXabc"));
        assert_eq!(parse(b""), Vec::new());
    }

    #[test]
    fn tokens_replay_to_the_input() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let mut noise = || rng.next();
        let text = b"\\name\\player\\team\\red\\skin\\base\n".repeat(40);
        let zeros = vec![0u8; 5000];
        let random: Vec<u8> = (0..5000).map(|_| noise() as u8).collect();
        let mixed: Vec<u8> = (0..20_000)
            .map(|index| {
                if noise() % 7 == 0 {
                    noise() as u8
                } else {
                    text[index % text.len()]
                }
            })
            .collect();
        for input in [text, zeros, random, mixed] {
            assert!(replay(&parse(&input)) == input);
        }
    }
}
