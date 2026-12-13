//! Static rANS with per-context tables, integer arithmetic only so both sides agree. After
//! Giesen, "Interleaved entropy coders" (2014); written fresh.

use crate::error::{Error, Result};
use crate::fields::{read_bytes, read_length_prefixed, read_usize, write_usize};
use crate::format::MAX_MODELS_RAW_LEN;
use crate::math::{MAX_QUANTIZED, bucket, log2_fixed, normalize, quantize, quantized_weight};
use crate::memory::try_with_capacity;
use crate::parallel::parallel_map;
use crate::streams::{STREAM_COUNT, is_numeric, is_structural};
use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) const STRUCTURAL_ALPHABET_SIZE: usize = 256;
pub(crate) const NUMERIC_ALPHABET_SIZE: usize = 65;

const SCALE_BITS: u32 = 12;
const FREQUENCY_TOTAL: u32 = 1 << SCALE_BITS;
const LOWER_BOUND: u32 = 1 << 16;

#[derive(Debug)]
struct Table {
    frequencies: Vec<u32>,
    cumulative: Vec<u32>,
}

impl Table {
    fn from_quantized(quantized: &[u8]) -> Self {
        let weights: Vec<u64> = quantized
            .iter()
            .map(|&count| quantized_weight(u32::from(count)))
            .collect();
        let frequencies = normalize(&weights, FREQUENCY_TOTAL);
        let mut cumulative = vec![0u32; frequencies.len() + 1];
        for symbol in 0..frequencies.len() {
            cumulative[symbol + 1] = cumulative[symbol] + frequencies[symbol];
        }
        Self {
            frequencies,
            cumulative,
        }
    }
}

/// In bits with 16 fraction bits, as [`log2_fixed`].
fn entropy_bits(counts: &[u32]) -> u64 {
    let total: u64 = counts.iter().map(|&count| u64::from(count)).sum();
    if total == 0 {
        return 0;
    }
    let log_total = log2_fixed(total);
    counts
        .iter()
        .filter(|&&count| count > 0)
        .map(|&count| u64::from(count) * (log_total - log2_fixed(u64::from(count))))
        .sum()
}

/// The cost of coding `counts` with a table built from `reference`; `None` when the
/// table lacks one of the symbols.
fn cross_bits(counts: &[u32], reference: &[u32]) -> Option<u64> {
    let total: u64 = reference.iter().map(|&count| u64::from(count)).sum();
    let log_total = log2_fixed(total.max(1));
    let mut bits = 0;
    for (symbol, &count) in counts.iter().enumerate() {
        if count > 0 {
            if reference[symbol] == 0 {
                return None;
            }
            bits += u64::from(count) * (log_total - log2_fixed(u64::from(reference[symbol])));
        }
    }
    Some(bits)
}

#[derive(Debug)]
pub(crate) struct Tally {
    alphabet_size: usize,
    row_of: Vec<u32>,
    rows: Vec<u32>,
}

impl Tally {
    pub(crate) fn new(alphabet_size: usize) -> Self {
        Self {
            alphabet_size,
            row_of: Vec::new(),
            rows: Vec::new(),
        }
    }

    pub(crate) fn add(&mut self, symbols: &[u8], contexts: &[u16]) {
        let alphabet_size = self.alphabet_size;
        let max_context = contexts.iter().copied().max().unwrap_or(0) as usize;
        // dense arrays sized by the largest context: contexts are 16-bit by spec
        if self.row_of.len() <= max_context {
            self.row_of.resize(max_context + 1, u32::MAX);
        }
        for (&symbol, &context) in symbols.iter().zip(contexts) {
            let offset = &mut self.row_of[context as usize];
            if *offset == u32::MAX {
                *offset = self.rows.len() as u32;
                self.rows.resize(self.rows.len() + alphabet_size, 0);
            }
            let count = &mut self.rows[*offset as usize + symbol as usize];
            *count = count.saturating_add(1);
        }
    }

    pub(crate) fn file_model(&self) -> FileModel {
        /// The best of a sweep over 387 demos; part of the canonical encoder.
        const STREAM_TABLE_COST: TableCost = TableCost {
            base: 48,
            per_symbol: 6,
        };
        self.model_at(STREAM_TABLE_COST)
    }

    /// The model the models block codes the other models with (FORMAT.md 2.2).
    fn meta_model(&self) -> FileModel {
        /// A table of the meta model is stored as it is, a byte per symbol.
        const META_TABLE_COST: TableCost = TableCost {
            base: 16 + 8 * STRUCTURAL_ALPHABET_SIZE as u64,
            per_symbol: 0,
        };
        self.model_at(META_TABLE_COST)
    }

    fn model_at(&self, table_cost: TableCost) -> FileModel {
        let (own_contexts, fallback) = self.own_contexts(table_cost);
        let mut raw = Vec::new();
        write_usize(&mut raw, own_contexts.len());
        let map_len = own_contexts
            .last()
            .map_or(0, |&context| context as usize + 1);
        let mut map = vec![0; map_len];
        for (index, &context) in own_contexts.iter().enumerate() {
            raw.extend_from_slice(&context.to_le_bytes());
            map[context as usize] = (index + 1) as u32;
        }
        let offset = raw.len();
        let rows = std::iter::once(fallback.as_slice())
            .chain(own_contexts.iter().map(|&context| self.counts(context)));
        for row in rows {
            raw.extend(row.iter().map(|&count| quantize(count) as u8));
        }
        let tables = raw[offset..]
            .chunks_exact(self.alphabet_size)
            .map(Table::from_quantized)
            .collect();
        FileModel { map, tables, raw }
    }

    fn counts(&self, context: u16) -> &[u32] {
        let offset = self.row_of[context as usize] as usize;
        &self.rows[offset..offset + self.alphabet_size]
    }

    /// FORMAT.md 8 rule 4. Each pass sums the rows left for the next fallback.
    fn own_contexts(&self, cost: TableCost) -> (Vec<u16>, Vec<u32>) {
        let contexts: Vec<u16> = self
            .row_of
            .iter()
            .enumerate()
            .filter_map(|(context, &offset)| (offset != u32::MAX).then_some(context as u16))
            .collect();
        let mut fallback = vec![0; self.alphabet_size];
        for row in self.rows.chunks_exact(self.alphabet_size) {
            add_counts(&mut fallback, row);
        }
        let mut own = Vec::new();
        for _ in 0..2 {
            own.clear();
            let mut rest = vec![0; self.alphabet_size];
            for &context in &contexts {
                let counts = self.counts(context);
                let present = counts.iter().filter(|&&count| count > 0).count() as u64;
                let table_bits = (cost.base + cost.per_symbol * present) << 16;
                let own_cost = entropy_bits(counts) + table_bits;
                let is_cheaper_as_own = cross_bits(counts, &fallback)
                    .is_none_or(|fallback_cost| own_cost < fallback_cost);
                if is_cheaper_as_own {
                    own.push(context);
                } else {
                    add_counts(&mut rest, counts);
                }
            }
            fallback = rest;
        }
        (own, fallback)
    }
}

/// What an own table costs in the models block, in bits (FORMAT.md 8).
#[derive(Debug, Clone, Copy)]
struct TableCost {
    base: u64,
    per_symbol: u64,
}

fn add_counts(into: &mut [u32], counts: &[u32]) {
    for (total, &count) in into.iter_mut().zip(counts) {
        *total = total.saturating_add(count);
    }
}

/// `None` for more own contexts than 16 bits can number.
fn raw_model_len(own_count: usize, alphabet_size: usize) -> Option<usize> {
    const MAX_OWN_COUNT: usize = 1 << 16;
    const OWN_COUNT_SIZE: usize = 4;
    (own_count <= MAX_OWN_COUNT)
        .then_some(OWN_COUNT_SIZE + 2 * own_count + (own_count + 1) * alphabet_size)
}

// Context-map entry: the offset of a table in `pool`, or with a flag the only symbol of its
// table, or empty.
const ENTRY_EMPTY: u32 = 1 << 31;
const ENTRY_SINGLE: u32 = 1 << 30;

/// A table has this many ranges of `RANGE_SIZE` slots.
const RANGE_COUNT: usize = 128;
const RANGE_SIZE: u32 = FREQUENCY_TOTAL / RANGE_COUNT as u32;

// Descriptor of a symbol: the symbol, its first slot and its frequency, which is 1 to 4095
// in a table of several symbols.
const FIRST_SLOT_SHIFT: u32 = 8;
const FREQUENCY_SHIFT: u32 = 20;
const FIRST_SLOT_MASK: u32 = FREQUENCY_TOTAL - 1;

/// A table in `pool` is `RANGE_COUNT` range entries, then a descriptor for each present
/// symbol in slot order. The entry of a range that one symbol covers is that symbol's
/// descriptor; of any other range, the index in the table of the first descriptor with
/// slots in the range (below `1 << FREQUENCY_SHIFT`: no frequency).
#[derive(Debug)]
pub(crate) struct DecoderModel {
    map: Vec<u32>,
    fallback: u32,
    pool: Vec<u32>,
}

/// Own contexts, quantized counts of every table (the fallback first).
type ModelHeader = (Vec<u32>, Vec<u8>);

/// FORMAT.md 6.2.
fn read_model_header(raw_model: &[u8], alphabet_size: usize) -> Result<ModelHeader> {
    let corrupt = Error::Corrupt("model");
    let mut rest = raw_model;
    let own_count = read_usize(&mut rest).ok_or(corrupt)?;
    if raw_model_len(own_count, alphabet_size) != Some(raw_model.len()) {
        return Err(corrupt);
    }
    let (contexts, quantized_tables) = rest.split_at(2 * own_count);
    let is_quantized = (quantized_tables.iter()).all(|&count| u32::from(count) <= MAX_QUANTIZED);
    if !is_quantized {
        return Err(corrupt);
    }
    let quantized_tables = quantized_tables.to_vec();
    let keys: Vec<u32> = contexts
        .as_chunks::<2>()
        .0
        .iter()
        .map(|context| u32::from(u16::from_le_bytes(*context)))
        .collect();
    let is_ascending = keys.windows(2).all(|pair| pair[0] < pair[1]);
    if !is_ascending {
        return Err(corrupt);
    }
    Ok((keys, quantized_tables))
}

/// The decoder tables of a file's models, against the reader's memory limit.
#[derive(Debug)]
struct TableMemory {
    used: AtomicU64,
    max: u64,
}

impl TableMemory {
    fn new(max: u64) -> Self {
        Self {
            used: AtomicU64::new(0),
            max,
        }
    }

    fn reserve(&self, len: u64) -> Result<()> {
        let used = self
            .used
            .fetch_add(len, Ordering::Relaxed)
            .saturating_add(len);
        if used > self.max {
            return Err(Error::MemoryLimit("models"));
        }
        Ok(())
    }
}

fn read_model(
    header: &[u8],
    alphabet_size: usize,
    table_memory: &TableMemory,
) -> Result<DecoderModel> {
    let (keys, quantized_tables) = read_model_header(header, alphabet_size)?;
    // present (frequency >= 1) exactly when the quantized count is non-zero (`normalize`):
    // the layout is known before any table is built
    let pool_len: usize = quantized_tables
        .chunks(alphabet_size)
        .map(|quantized| quantized.iter().filter(|&&count| count > 0).count())
        .filter(|&present_count| present_count > 1)
        .map(|present_count| RANGE_COUNT + present_count)
        .sum();
    if pool_len >= ENTRY_SINGLE as usize {
        return Err(Error::Corrupt("model size"));
    }
    let map_len = keys.last().map_or(0, |&context| context as usize + 1);
    table_memory.reserve(((pool_len + map_len) * 4) as u64)?;
    let mut model = DecoderModel {
        map: try_with_capacity(map_len)?,
        fallback: ENTRY_EMPTY,
        pool: try_with_capacity(pool_len)?,
    };
    let mut entries = try_with_capacity(keys.len() + 1)?;
    for quantized in quantized_tables.chunks(alphabet_size) {
        entries.push(model.push_table(quantized));
    }
    model.fallback = entries[0];
    model.map.resize(map_len, model.fallback);
    for (index, &context) in keys.iter().enumerate() {
        model.map[context as usize] = entries[index + 1];
    }
    Ok(model)
}

static EMPTY_MODEL: DecoderModel = DecoderModel {
    map: Vec::new(),
    fallback: ENTRY_EMPTY,
    pool: Vec::new(),
};

impl DecoderModel {
    /// The context-map entry of a table. A table of several symbols goes to `pool`.
    fn push_table(&mut self, quantized: &[u8]) -> u32 {
        // the present symbols alone: the others add nothing to `normalize`
        let present_symbols: Vec<usize> = (0..quantized.len())
            .filter(|&symbol| quantized[symbol] > 0)
            .collect();
        match present_symbols[..] {
            [] => return ENTRY_EMPTY,
            [symbol] => return ENTRY_SINGLE | symbol as u32,
            _ => {}
        }
        let weights: Vec<u64> = (present_symbols.iter())
            .map(|&symbol| quantized_weight(u32::from(quantized[symbol])))
            .collect();
        let frequencies = normalize(&weights, FREQUENCY_TOTAL);
        let offset = self.pool.len();
        self.pool.resize(offset + RANGE_COUNT, 0);
        let mut first_slot = 0;
        for (&symbol, frequency) in present_symbols.iter().zip(frequencies) {
            let end_slot = first_slot + frequency;
            let descriptor =
                symbol as u32 | first_slot << FIRST_SLOT_SHIFT | frequency << FREQUENCY_SHIFT;
            let descriptor_index = (self.pool.len() - offset) as u32;
            self.pool.push(descriptor);
            // every range belongs to the symbol its first slot is in
            for range in first_slot.div_ceil(RANGE_SIZE)..end_slot.div_ceil(RANGE_SIZE) {
                let is_covered = (range + 1) * RANGE_SIZE <= end_slot;
                self.pool[offset + range as usize] = if is_covered {
                    descriptor
                } else {
                    descriptor_index
                };
            }
            first_slot = end_slot;
        }
        offset as u32
    }
    /// The descriptor of the symbol that holds `slot`, in the table at `offset`.
    #[inline(always)]
    fn descriptor(&self, offset: usize, slot: u32) -> Option<u32> {
        let table = &self.pool[offset..];
        let range_entry = table[(slot / RANGE_SIZE) as usize];
        if range_entry >> FREQUENCY_SHIFT != 0 {
            return Some(range_entry);
        }
        // at most `RANGE_SIZE` symbols share a range, and the last symbol ends at the
        // last slot: the search ends within the table
        let descriptors = table[range_entry as usize..].iter().copied();
        descriptors.into_iter().find(|&descriptor| {
            let first_slot = (descriptor >> FIRST_SLOT_SHIFT) & FIRST_SLOT_MASK;
            slot < first_slot + (descriptor >> FREQUENCY_SHIFT)
        })
    }
    #[inline(always)]
    fn entry(&self, context: u32) -> u32 {
        let context = context as usize;
        if context < self.map.len() {
            self.map[context]
        } else {
            self.fallback
        }
    }
    /// `None` for an empty table.
    #[inline(always)]
    fn decode(&self, decoder: &mut RansDecoder, entry: u32) -> Option<u32> {
        if entry == ENTRY_EMPTY {
            return None;
        }
        // FORMAT.md 6.4: the only symbol of a table leaves the state as it is
        if entry & ENTRY_SINGLE != 0 {
            return Some(entry & 0xff);
        }
        let state = decoder.state;
        let slot = state & (FREQUENCY_TOTAL - 1);
        let descriptor = self.descriptor(entry as usize, slot)?;
        let first_slot = (descriptor >> FIRST_SLOT_SHIFT) & FIRST_SLOT_MASK;
        let frequency = descriptor >> FREQUENCY_SHIFT;
        let mut state = frequency * (state >> SCALE_BITS) + (slot - first_slot);
        if state < LOWER_BOUND {
            state = (state << 16) | u32::from(decoder.word());
        }
        decoder.state = state;
        Some(descriptor & 0xff)
    }
}

#[derive(Debug)]
struct RansEncoder {
    state: u32,
    words: Vec<u16>,
}

impl RansEncoder {
    fn new() -> Self {
        Self {
            state: LOWER_BOUND,
            words: Vec::new(),
        }
    }
    #[inline]
    fn push(&mut self, frequency: u32, cumulative: u32) {
        let mut state = self.state;
        let state_max = u64::from(frequency) << (16 + 16 - SCALE_BITS);
        if u64::from(state) >= state_max {
            self.words.push(state as u16);
            state >>= 16;
        }
        self.state = ((state / frequency) << SCALE_BITS) + (state % frequency) + cumulative;
    }
    fn finish(mut self) -> Vec<u8> {
        self.words.push(self.state as u16);
        self.words.push((self.state >> 16) as u16);
        self.words.reverse();
        let mut out = Vec::with_capacity(self.words.len() * 2);
        for word in self.words {
            out.extend_from_slice(&word.to_le_bytes());
        }
        out
    }
}

#[derive(Debug)]
struct RansDecoder<'a> {
    state: u32,
    input: &'a [u8],
    position: usize,
}

impl<'a> RansDecoder<'a> {
    fn new(input: &'a [u8]) -> Self {
        let mut decoder = RansDecoder {
            state: 0,
            input,
            position: 0,
        };
        let high = u32::from(decoder.word());
        let low = u32::from(decoder.word());
        decoder.state = high << 16 | low;
        decoder
    }
    #[inline(always)]
    fn word(&mut self) -> u16 {
        let word = self
            .input
            .get(self.position..)
            .and_then(<[u8]>::first_chunk)
            .map_or(0, |bytes| u16::from_le_bytes(*bytes));
        self.position += 2;
        word
    }
    fn finished_empty() -> RansDecoder<'static> {
        RansDecoder {
            state: LOWER_BOUND,
            input: &[],
            position: 0,
        }
    }
    /// Every word read and the state back at its initial value.
    fn is_done(&self) -> bool {
        self.position == self.input.len() && self.state == LOWER_BOUND
    }
}

/// `None` when the model has no code for one of the symbols under its context.
fn rans_encode(model: &FileModel, symbols: &[u8], contexts: &[u16]) -> Option<Vec<u8>> {
    let mut encoder = RansEncoder::new();
    for (&symbol, &context) in symbols.iter().zip(contexts).rev() {
        let table_index = model.map.get(context as usize).copied().unwrap_or(0) as usize;
        let table = &model.tables[table_index];
        let frequency = table.frequencies[symbol as usize];
        if frequency == 0 {
            return None;
        }
        encoder.push(frequency, table.cumulative[symbol as usize]);
    }
    Some(encoder.finish())
}

fn pack_body(model: &FileModel, symbols: &[u8], contexts: &[u16], extra: &[u8]) -> Option<Vec<u8>> {
    let body = rans_encode(model, symbols, contexts)?;
    let mut out = Vec::with_capacity(body.len() + extra.len() + 4);
    write_usize(&mut out, body.len());
    out.extend_from_slice(&body);
    out.extend_from_slice(extra);
    Some(out)
}

/// A stream body: `rans_len u32 | rans | extra`.
#[derive(Debug)]
struct Unpacked<'a> {
    rans: &'a [u8],
    extra: &'a [u8],
}

fn unpack(body: &[u8]) -> Result<Unpacked<'_>> {
    let mut rest = body;
    let rans = read_length_prefixed(&mut rest).ok_or(Error::Corrupt("rans stream"))?;
    Ok(Unpacked { rans, extra: rest })
}

#[derive(Debug)]
pub(crate) struct FileModel {
    map: Vec<u32>,
    tables: Vec<Table>,
    raw: Vec<u8>,
}

impl FileModel {
    pub(crate) fn raw(&self) -> &[u8] {
        &self.raw
    }
}

/// By stream id.
pub(crate) type Models = Vec<Option<DecoderModel>>;

/// The model of `stream` in the file's models block: the stream's kind decides its coder,
/// no stream carries a model or coder id of its own.
pub(crate) fn file_model(models: Option<&Models>, stream: usize) -> Result<&DecoderModel> {
    models
        .and_then(|models| models.get(stream)?.as_ref())
        .ok_or(Error::Corrupt("stream without a model"))
}

/// The context of byte `index` of a raw model under the meta model (FORMAT.md 2.2): in a
/// table the byte above and the byte before it, else the byte before it. `raw_model`
/// holds at least the bytes before `index`.
fn meta_context(raw_model: &[u8], index: usize, alphabet_size: usize) -> u16 {
    const TABLE_CONTEXTS: u16 = 1 << 10;
    const MAX_NEIGHBOR: u8 = 31;
    let byte_before = |distance: usize| -> u8 {
        let before = index.checked_sub(distance);
        before.map_or(0, |before| raw_model[before])
    };
    let tables_offset = raw_model
        .first_chunk::<4>()
        .map_or(usize::MAX, |own_count| {
            let contexts_len = (u32::from_le_bytes(*own_count) as usize).saturating_mul(2);
            contexts_len.saturating_add(4)
        });
    let Some(table_offset) = index.checked_sub(tables_offset) else {
        return u16::from(byte_before(1));
    };
    let is_first_table = table_offset < alphabet_size;
    let is_first_symbol = table_offset % alphabet_size == 0;
    let above = if is_first_table {
        0
    } else {
        byte_before(alphabet_size)
    };
    let left = if is_first_symbol { 0 } else { byte_before(1) };
    TABLE_CONTEXTS | u16::from(above.min(MAX_NEIGHBOR)) | u16::from(left.min(MAX_NEIGHBOR)) << 5
}

fn meta_contexts(raw_model: &[u8], alphabet_size: usize) -> Vec<u16> {
    (0..raw_model.len())
        .map(|index| meta_context(raw_model, index, alphabet_size))
        .collect()
}

/// `None`: a blob stream, which has no model.
fn alphabet_size(stream: usize) -> Option<usize> {
    if is_structural(stream) {
        Some(STRUCTURAL_ALPHABET_SIZE)
    } else if is_numeric(stream) {
        Some(NUMERIC_ALPHABET_SIZE)
    } else {
        None
    }
}

#[derive(Debug)]
pub(crate) struct ModelsBlock {
    pub(crate) body: Vec<u8>,
    /// Of the meta model and every model before coding: what the format limits.
    pub(crate) raw_len: usize,
}

/// FORMAT.md 2.2: the meta model as it is, then every raw model (by stream id,
/// ascending) coded under it.
pub(crate) fn write_models_block(raw_models: &[(usize, &[u8])]) -> Result<ModelsBlock> {
    let mut tally = Tally::new(STRUCTURAL_ALPHABET_SIZE);
    let no_model = Error::Internal("a model of a blob stream");
    let mut contexts = Vec::new();
    for &(stream, raw_model) in raw_models {
        let alphabet_size = alphabet_size(stream).ok_or(no_model)?;
        contexts.push(meta_contexts(raw_model, alphabet_size));
        tally.add(raw_model, &contexts[contexts.len() - 1]);
    }
    let meta = tally.meta_model();
    let mut body = meta.raw.clone();
    let mut raw_len = meta.raw.len();
    write_usize(&mut body, raw_models.len());
    for (&(stream, raw_model), contexts) in raw_models.iter().zip(&contexts) {
        let coded = pack_body(&meta, raw_model, contexts, &[])
            .ok_or(Error::Internal("the meta model does not code a model"))?;
        write_usize(&mut body, stream);
        write_usize(&mut body, raw_model.len());
        write_usize(&mut body, coded.len());
        body.extend_from_slice(&coded);
        raw_len += raw_model.len();
    }
    Ok(ModelsBlock { body, raw_len })
}

/// `meta | n u32 | n x { id u32 | raw_len u32 | len u32 | stream }`, ids strictly increasing.
/// The models are independent, so they are built in parallel.
///
/// # Errors
///
/// [`Error::MemoryLimit`] when their decoder tables take more than `max_memory` bytes.
pub(crate) fn read_models_block(body: &[u8], threads: usize, max_memory: u64) -> Result<Models> {
    let corrupt = Error::Corrupt("tables");
    let table_memory = TableMemory::new(max_memory);
    let mut rest = body;
    let meta_own_count = read_usize(&mut &*rest).ok_or(corrupt)?;
    let meta_len = raw_model_len(meta_own_count, STRUCTURAL_ALPHABET_SIZE).ok_or(corrupt)?;
    let meta = read_model(
        read_bytes(&mut rest, meta_len).ok_or(corrupt)?,
        STRUCTURAL_ALPHABET_SIZE,
        &table_memory,
    )?;
    let count = read_usize(&mut rest).ok_or(corrupt)?;
    if count == 0 {
        return Err(corrupt);
    }
    // (stream, alphabet size, raw length, coded)
    let mut entries: Vec<(usize, usize, usize, &[u8])> = Vec::new();
    let mut raw_total = meta_len as u64;
    for _ in 0..count {
        let stream = read_usize(&mut rest).ok_or(corrupt)?;
        if entries.last().is_some_and(|previous| stream <= previous.0) {
            return Err(corrupt);
        }
        let alphabet_size = alphabet_size(stream).ok_or(corrupt)?;
        let raw_len = read_usize(&mut rest).ok_or(corrupt)?;
        raw_total += raw_len as u64;
        let coded = read_length_prefixed(&mut rest).ok_or(corrupt)?;
        entries.push((stream, alphabet_size, raw_len, coded));
    }
    if !rest.is_empty() {
        return Err(corrupt);
    }
    // before any model is decoded: no model allocates more than the format allows
    if raw_total > MAX_MODELS_RAW_LEN {
        return Err(Error::Corrupt("models size"));
    }
    let built = parallel_map(threads, &entries, |&(_, alphabet_size, raw_len, coded)| {
        let raw_model = decode_raw_model(coded, raw_len, alphabet_size, &meta)?;
        read_model(&raw_model, alphabet_size, &table_memory)
    });
    let mut models: Models = Vec::from_fn(STREAM_COUNT, |_| None);
    for (entry, model) in entries.iter().zip(built) {
        models[entry.0] = Some(model?);
    }
    Ok(models)
}

fn decode_raw_model(
    coded: &[u8],
    raw_len: usize,
    alphabet_size: usize,
    meta: &DecoderModel,
) -> Result<Vec<u8>> {
    let corrupt = Error::Corrupt("model");
    let mut decoder = StreamDecoder::new(coded, meta)?;
    let mut raw_model = try_with_capacity(raw_len)?;
    for index in 0..raw_len {
        let context = meta_context(&raw_model, index, alphabet_size);
        raw_model.push(decoder.symbol(u32::from(context)).ok_or(corrupt)?);
    }
    if !decoder.is_done() {
        return Err(corrupt);
    }
    Ok(raw_model)
}

#[derive(Debug, Default)]
struct BitWriter {
    accumulator: u64,
    bit_count: u32,
    out: Vec<u8>,
}

impl BitWriter {
    #[inline]
    fn write(&mut self, value: u32, bit_count: u32) {
        self.accumulator |= u64::from(value) << self.bit_count;
        self.bit_count += bit_count;
        while self.bit_count >= 8 {
            self.out.push(self.accumulator as u8);
            self.accumulator >>= 8;
            self.bit_count -= 8;
        }
    }
    fn finish(mut self) -> Vec<u8> {
        if self.bit_count > 0 {
            self.out.push(self.accumulator as u8);
        }
        self.out
    }
}

#[derive(Debug)]
struct BitReader<'a> {
    input: &'a [u8],
    position: usize,
    accumulator: u64,
    bit_count: u32,
    bits_used: u64,
}

impl<'a> BitReader<'a> {
    fn new(input: &'a [u8]) -> Self {
        BitReader {
            input,
            position: 0,
            accumulator: 0,
            bit_count: 0,
            bits_used: 0,
        }
    }
    #[inline(always)]
    fn refill(&mut self) {
        if let Some(word) = (self.input.get(self.position..)).and_then(<[u8]>::first_chunk) {
            let bits = u64::from_le_bytes(*word);
            self.accumulator |= bits << self.bit_count;
            let take = (63 - self.bit_count) / 8;
            self.position += take as usize;
            self.bit_count += take * 8;
        } else {
            while self.bit_count <= 56 {
                let byte = u64::from(self.input.get(self.position).copied().unwrap_or(0));
                self.accumulator |= byte << self.bit_count;
                self.position += 1;
                self.bit_count += 8;
            }
        }
    }
    /// At most 31 bits, least significant first; zeros past the end.
    #[inline(always)]
    fn read(&mut self, bit_count: u32) -> u32 {
        if self.bit_count < bit_count {
            self.refill();
        }
        let value = (self.accumulator & ((1u64 << bit_count) - 1)) as u32;
        self.accumulator >>= bit_count;
        self.bit_count -= bit_count;
        self.bits_used += u64::from(bit_count);
        value
    }
    /// At most 7 padding bits.
    fn is_done(&self) -> bool {
        self.bits_used.div_ceil(8) == self.input.len() as u64
    }
}

/// What one stream codes. `symbols`: the bytes of a structural stream, the bucket of each
/// value of a numeric one; `mantissas`: the mantissa bits of the values.
#[derive(Debug)]
pub(crate) struct StreamSymbols {
    pub(crate) symbols: Vec<u8>,
    pub(crate) contexts: Vec<u16>,
    pub(crate) mantissas: Vec<u8>,
}

#[derive(Debug, Default)]
pub(crate) struct StreamWriter {
    symbols: Vec<u8>,
    contexts: Vec<u16>,
    mantissas: BitWriter,
}

impl StreamWriter {
    #[inline(always)]
    pub(crate) fn push_symbol(&mut self, context: u32, symbol: u8) {
        debug_assert!(context <= 0xffff, "context {context:#x} over 16 bits");
        self.symbols.push(symbol);
        self.contexts.push(context as u16);
    }
    #[inline(always)]
    pub(crate) fn push_value(&mut self, context: u32, value: i32) {
        let (symbol, mantissa_bits, mantissa) = bucket(value);
        self.push_symbol(context, symbol as u8);
        self.mantissas.write(mantissa, mantissa_bits);
    }
    pub(crate) fn finish(self) -> StreamSymbols {
        StreamSymbols {
            symbols: self.symbols,
            contexts: self.contexts,
            mantissas: self.mantissas.finish(),
        }
    }
}

/// `None` when the model has no code for one of the symbols under its context.
pub(crate) fn encode_stream(stream: &StreamSymbols, file_model: &FileModel) -> Option<Vec<u8>> {
    pack_body(
        file_model,
        &stream.symbols,
        &stream.contexts,
        &stream.mantissas,
    )
}

/// One stream body under its model.
#[derive(Debug)]
pub(crate) struct StreamDecoder<'a> {
    model: &'a DecoderModel,
    decoder: RansDecoder<'a>,
    mantissas: BitReader<'a>,
}

impl<'a> StreamDecoder<'a> {
    /// Of a stream the segment does not code.
    pub(crate) fn empty() -> Self {
        StreamDecoder {
            model: &EMPTY_MODEL,
            decoder: RansDecoder::finished_empty(),
            mantissas: BitReader::new(&[]),
        }
    }
    pub(crate) fn new(body: &'a [u8], model: &'a DecoderModel) -> Result<Self> {
        let unpacked = unpack(body)?;
        let decoder = RansDecoder::new(unpacked.rans);
        if decoder.state < LOWER_BOUND {
            return Err(Error::Corrupt("rans stream"));
        }
        Ok(StreamDecoder {
            model,
            decoder,
            mantissas: BitReader::new(unpacked.extra),
        })
    }
    #[inline(always)]
    pub(crate) fn symbol(&mut self, context: u32) -> Option<u8> {
        let entry = self.model.entry(context & 0xffff);
        (self.model.decode(&mut self.decoder, entry)).map(|symbol| symbol as u8)
    }
    #[inline(always)]
    pub(crate) fn value(&mut self, context: u32) -> Option<i32> {
        let entry = self.model.entry(context);
        let symbol = self.model.decode(&mut self.decoder, entry)?;
        if symbol > 64 {
            return None;
        }
        // branchless: symbol 0 reads no bits and gives 0
        let width = symbol.div_ceil(2);
        let bit_count = width.saturating_sub(1);
        let lead = u32::from(width > 0) << bit_count;
        let magnitude = (lead | self.mantissas.read(bit_count)).cast_signed();
        Some(if symbol & 1 == 0 {
            magnitude.wrapping_neg()
        } else {
            magnitude
        })
    }
    /// A structural stream has no mantissa bits: its `extra` is empty.
    pub(crate) fn is_done(&self) -> bool {
        self.decoder.is_done() && self.mantissas.is_done()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Context as _;
    use pretty_assertions::assert_eq;

    fn models(
        symbols: &[u8],
        contexts: &[u16],
        alphabet_size: usize,
    ) -> anyhow::Result<(FileModel, DecoderModel)> {
        let mut tally = Tally::new(alphabet_size);
        tally.add(symbols, contexts);
        let file_model = tally.file_model();
        let model = read_model(&file_model.raw, alphabet_size, &TableMemory::new(u64::MAX))?;
        Ok((file_model, model))
    }

    #[test]
    fn meta_context_of_a_table_byte_is_the_byte_above_and_the_byte_before() {
        const TABLE: u16 = 1 << 10;
        let own_count = 1u32.to_le_bytes();
        let own_context = [200, 7];
        let fallback = [40, 3, 9];
        let own = [5, 6, 0];
        let raw_model = [&own_count[..], &own_context, &fallback, &own].concat();
        let contexts = meta_contexts(&raw_model, fallback.len());
        let expected = [
            // the count and the context: the byte before
            0,
            1,
            0,
            0,
            0,
            200,
            // the fallback table: nothing above, nothing before its first symbol
            TABLE,
            TABLE | 31 << 5,
            TABLE | 3 << 5,
            // the own table
            TABLE | 31,
            TABLE | 3 | 5 << 5,
            TABLE | 9 | 6 << 5,
        ];
        assert_eq!(contexts, expected);
        // an own count past the bytes: no table
        assert_eq!(meta_context(&[255; 8], 7, 3), 255);
    }

    #[test]
    fn byte_round_trip_and_limits() -> anyhow::Result<()> {
        // three contexts with different distributions: own tables
        let contexts: Vec<u16> = (0..5000u16).map(|index| index % 3).collect();
        let symbols: Vec<u8> = (0..5000u32)
            .map(|index| {
                [
                    (index * 7 % 13) as u8,
                    100 + (index % 5) as u8,
                    200 + (index % 2) as u8,
                ][(index % 3) as usize]
            })
            .collect();
        let stream = StreamSymbols {
            symbols,
            contexts,
            mantissas: Vec::new(),
        };
        let (symbols, contexts) = (&stream.symbols, &stream.contexts);
        let (file_model, model) = models(symbols, contexts, STRUCTURAL_ALPHABET_SIZE)?;
        let body = encode_stream(&stream, &file_model).context("every symbol has a code")?;
        let mut decoder = StreamDecoder::new(&body, &model)?;
        for (index, &symbol) in symbols.iter().enumerate() {
            assert_eq!(decoder.symbol(u32::from(contexts[index])), Some(symbol));
        }
        assert!(decoder.is_done());
        // the model of a byte stream is refused as a numeric stream's
        assert!(
            read_model(
                &file_model.raw,
                NUMERIC_ALPHABET_SIZE,
                &TableMemory::new(u64::MAX)
            )
            .is_err()
        );
        // a body cut short is refused; a symbol short does not finish
        assert!(StreamDecoder::new(&body[..body.len() - 2], &model).is_err());
        let mut decoder = StreamDecoder::new(&body, &model)?;
        for &context in &contexts[..symbols.len() - 1] {
            decoder.symbol(u32::from(context));
        }
        assert!(!decoder.is_done());
        Ok(())
    }

    #[test]
    fn quantized_count_over_the_maximum_is_refused() {
        let table_memory = TableMemory::new(u64::MAX);
        let no_own_contexts = 0u32.to_le_bytes();
        let alphabet_size = STRUCTURAL_ALPHABET_SIZE;
        let model_of =
            |quantized: u8| [&no_own_contexts[..], &[quantized; STRUCTURAL_ALPHABET_SIZE]].concat();
        assert!(read_model(&model_of(MAX_QUANTIZED as u8), alphabet_size, &table_memory).is_ok());
        let over = model_of(MAX_QUANTIZED as u8 + 1);
        assert!(read_model(&over, alphabet_size, &table_memory).is_err());
        assert_eq!(quantize(u32::MAX), MAX_QUANTIZED);
    }

    #[test]
    fn tables_take_the_memory_reserved() -> anyhow::Result<()> {
        let no_own_contexts = 0u32.to_le_bytes();
        let mut quantized = [0u8; NUMERIC_ALPHABET_SIZE];
        quantized[3] = 1;
        let single = [&no_own_contexts[..], &quantized].concat();
        let model = read_model(&single, NUMERIC_ALPHABET_SIZE, &TableMemory::new(0))?;
        assert_eq!((model.fallback, model.pool.len()), (ENTRY_SINGLE | 3, 0));

        quantized[4] = MAX_QUANTIZED as u8;
        let several = [&no_own_contexts[..], &quantized].concat();
        let model = read_model(&several, NUMERIC_ALPHABET_SIZE, &TableMemory::new(u64::MAX))?;
        assert_eq!(model.pool.len(), RANGE_COUNT + 2);
        let reserved = (model.pool.len() * 4 + model.map.len() * 4) as u64;
        assert!(read_model(&several, NUMERIC_ALPHABET_SIZE, &TableMemory::new(reserved)).is_ok());
        assert_eq!(
            read_model(
                &several,
                NUMERIC_ALPHABET_SIZE,
                &TableMemory::new(reserved - 1)
            )
            .err(),
            Some(Error::MemoryLimit("models"))
        );
        Ok(())
    }

    /// Every slot of a decoder table gives the symbol, first slot and frequency that the
    /// encoder's table has, also where ranges are shared and at the widest table.
    #[test]
    fn decoder_tables_match_the_encoder_tables() -> anyhow::Result<()> {
        let mut state = 1u32;
        let mut next = |below: u32| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (state >> 16) % below
        };
        for alphabet_size in [NUMERIC_ALPHABET_SIZE, STRUCTURAL_ALPHABET_SIZE] {
            for round in 0..200 {
                // from two symbols to all of them, from equal counts to one that dominates
                let present_percent = [3, 20, 60, 100][round % 4];
                let mut quantized: Vec<u8> = (0..alphabet_size)
                    .map(|_| {
                        let is_present = next(100) < present_percent;
                        if is_present {
                            1 + next(1 + round as u32 % 65) as u8
                        } else {
                            0
                        }
                    })
                    .collect();
                quantized[0] = 1;
                quantized[alphabet_size - 1] = MAX_QUANTIZED as u8;
                let raw_model = [&0u32.to_le_bytes()[..], &quantized].concat();
                let model = read_model(&raw_model, alphabet_size, &TableMemory::new(u64::MAX))?;
                let table = Table::from_quantized(&quantized);
                let mut symbol = 0;
                for slot in 0..FREQUENCY_TOTAL {
                    while table.cumulative[symbol + 1] <= slot {
                        symbol += 1;
                    }
                    let expected = symbol as u32
                        | table.cumulative[symbol] << FIRST_SLOT_SHIFT
                        | table.frequencies[symbol] << FREQUENCY_SHIFT;
                    let descriptor = model.descriptor(model.fallback as usize, slot);
                    assert_eq!(descriptor, Some(expected), "{alphabet_size} {round} {slot}");
                }
            }
        }
        Ok(())
    }

    /// Context 0 always codes one value: the only symbol of its table needs no table.
    #[test]
    fn single_symbol_and_narrow_tables_round_trip() -> anyhow::Result<()> {
        let values: Vec<(u32, i32)> = (0..40_000i32)
            .map(|index| ((index % 2).cast_unsigned(), (index % 2) * (index % 3 - 1)))
            .collect();
        let mut writer = StreamWriter::default();
        for (context, value) in &values {
            writer.push_value(*context, *value);
        }
        let stream = writer.finish();
        let (file_model, model) = models(&stream.symbols, &stream.contexts, NUMERIC_ALPHABET_SIZE)?;
        assert_eq!(model.entry(0), ENTRY_SINGLE);
        let body = encode_stream(&stream, &file_model).context("every symbol has a code")?;
        let mut decoder = StreamDecoder::new(&body, &model)?;
        for &(context, value) in &values {
            assert_eq!(decoder.value(context), Some(value));
        }
        assert!(decoder.is_done());
        Ok(())
    }

    #[test]
    fn counts_stay_at_the_maximum() {
        let mut tally = Tally::new(STRUCTURAL_ALPHABET_SIZE);
        tally.add(&[7], &[0]);
        tally.rows[7] = u32::MAX;
        tally.add(&[7], &[0]);
        assert_eq!(tally.rows[7], u32::MAX);
        let mut total = [u32::MAX - 1];
        add_counts(&mut total, &[5]);
        assert_eq!(total, [u32::MAX]);
    }

    #[test]
    fn numeric_round_trip() -> anyhow::Result<()> {
        let values: Vec<(u32, i32)> = (0..3000i32)
            .map(|index| ((index % 5).cast_unsigned(), (index * 37) % 2001 - 1000))
            .collect();
        let mut writer = StreamWriter::default();
        for (context, value) in &values {
            writer.push_value(*context, *value);
        }
        let stream = writer.finish();
        let (file_model, model) = models(&stream.symbols, &stream.contexts, NUMERIC_ALPHABET_SIZE)?;
        let body = encode_stream(&stream, &file_model).context("every symbol has a code")?;
        let mut decoder = StreamDecoder::new(&body, &model)?;
        for &(context, value) in &values {
            assert_eq!(decoder.value(context), Some(value));
        }
        assert!(decoder.is_done());
        Ok(())
    }
}
