package mvdz

import (
	"cmp"
	"encoding/binary"
	"fmt"
	"math"
	"math/bits"
	"slices"
	"sync/atomic"
)

const (
	structuralAlphabetSize = 256
	numericAlphabetSize    = 65
	ownCountSize           = 4
	maxOwnCount            = 1 << 16
	scaleBits              = 12
	frequencyTotal         = 1 << scaleBits
	ransLowerBound         = 1 << 16
)

// streamModel is the model of one stream as the encoder codes with it,
// FORMAT.md 6.2.
type streamModel struct {
	raw     []byte
	tableOf []uint32    // by context: the index into tables; contexts past its end use the fallback
	tables  []ransTable // the fallback, then one per own context
}

// fileModels is by stream id; nil where the models block has none.
type fileModels [firstBlobStream]*streamModel

func (model *streamModel) table(context uint16) ransTable {
	if int(context) < len(model.tableOf) {
		return model.tables[model.tableOf[context]]
	}
	return model.tables[0]
}

// newTableOf takes the own contexts in ascending order.
func newTableOf(ownContexts []uint16) []uint32 {
	if len(ownContexts) == 0 {
		return nil
	}
	tableOf := make([]uint32, int(ownContexts[len(ownContexts)-1])+1)
	for index, context := range ownContexts {
		tableOf[context] = uint32(index + 1)
	}
	return tableOf
}

// ransTable is by symbol: a symbol owns the slots table[symbol] to
// table[symbol+1], FORMAT.md 6.3.
type ransTable []uint16

func newRansTables(quantizedTables []byte, alphabetSize int) []ransTable {
	tables := make([]ransTable, len(quantizedTables)/alphabetSize)
	for index := range tables {
		tables[index] = newRansTable(quantizedTables[index*alphabetSize:][:alphabetSize])
	}
	return tables
}

func newRansTable(quantized []byte) ransTable {
	weights := make([]uint64, len(quantized))
	for symbol, count := range quantized {
		weights[symbol] = quantizedWeight(uint32(count))
	}
	table := make(ransTable, len(quantized)+1)
	for symbol, frequency := range normalize(weights, frequencyTotal) {
		table[symbol+1] = table[symbol] + uint16(frequency)
	}
	return table
}

// find gives the frequency 0 for a symbol the table does not hold.
func (table ransTable) find(symbol uint8) (start uint32, frequency uint32) {
	start = uint32(table[symbol])
	return start, uint32(table[int(symbol)+1]) - start
}

// FORMAT.md 6.2
func rawModelLen(ownCount, alphabetSize int) int {
	return ownCountSize + 2*ownCount + (ownCount+1)*alphabetSize
}

// readModelHeader gives the own contexts and the quantized counts of every
// table, the fallback first; FORMAT.md 6.2.
func readModelHeader(raw []byte, alphabetSize int) (ownContexts []uint16, quantizedTables []byte, err error) {
	if len(raw) < ownCountSize {
		return nil, nil, corrupt("model")
	}
	declaredOwnCount := binary.LittleEndian.Uint32(raw)
	if declaredOwnCount > maxOwnCount || len(raw) != rawModelLen(int(declaredOwnCount), alphabetSize) {
		return nil, nil, corrupt("model")
	}
	ownCount := int(declaredOwnCount)
	ownContexts = make([]uint16, ownCount)
	for index := range ownContexts {
		ownContexts[index] = binary.LittleEndian.Uint16(raw[ownCountSize+2*index:])
		if index > 0 && ownContexts[index] <= ownContexts[index-1] {
			return nil, nil, corrupt("model")
		}
	}
	quantizedTables = raw[ownCountSize+2*ownCount:]
	for _, quantized := range quantizedTables {
		if quantized > maxQuantized {
			return nil, nil, corrupt("model")
		}
	}
	return ownContexts, quantizedTables, nil
}

// ransModels is the decoder's model by stream id; nil where the models block
// has none.
type ransModels [firstBlobStream]*decoderModel

// An entry of a decoderModel is the offset of a table in pool, or with
// entrySingle the only symbol of its table, or entryEmpty for a table
// without symbols.
const (
	entryEmpty  = 1 << 31
	entrySingle = 1 << 30
)

// rangeCount is the entries a table of several symbols takes beside its
// descriptors in the memory reserved, as the range entries of Rust and C do.
const rangeCount = 128

// The descriptor of a symbol: the symbol, its first slot and its frequency,
// which is 1 to 4095 in a table of several symbols.
const (
	firstSlotShift = 8
	frequencyShift = 20
	firstSlotMask  = frequencyTotal - 1
)

// decoderModel is the model of one stream as the decoder reads symbols with
// it, FORMAT.md 6.4. A table in pool is a descriptor for each present symbol,
// the most frequent first.
// ponytail: Rust and C find the symbol by the range of the slot; measured in
// Go, the search that starts at the most frequent symbol is faster.
type decoderModel struct {
	entryOf  []uint32 // by context; contexts past its end use fallback
	fallback uint32
	pool     []uint32
}

func newDecoderModel(raw []byte, alphabetSize int, memory *tableMemory) (*decoderModel, error) {
	ownContexts, quantizedTables, err := readModelHeader(raw, alphabetSize)
	if err != nil {
		return nil, err
	}
	tableCount := len(ownContexts) + 1
	// present (frequency >= 1) exactly when the quantized count is non-zero
	// (normalize): the layout is known before any table is built
	poolLen, reservedLen := 0, 0
	for index := range tableCount {
		presentCount := 0
		for _, count := range quantizedTables[index*alphabetSize:][:alphabetSize] {
			if count > 0 {
				presentCount++
			}
		}
		if presentCount > 1 {
			poolLen += presentCount
			reservedLen += rangeCount + presentCount
		}
	}
	entryOfLen := 0
	if len(ownContexts) > 0 {
		entryOfLen = int(ownContexts[len(ownContexts)-1]) + 1
	}
	if err := memory.reserve(int64(4 * (reservedLen + entryOfLen))); err != nil {
		return nil, err
	}
	// at most maxOwnCount+1 tables: every offset is below entrySingle
	model := &decoderModel{
		entryOf: make([]uint32, entryOfLen),
		pool:    make([]uint32, 0, poolLen),
	}
	entries := make([]uint32, tableCount)
	for index := range entries {
		entries[index] = model.appendTable(quantizedTables[index*alphabetSize:][:alphabetSize])
	}
	model.fallback = entries[0]
	for context := range model.entryOf {
		model.entryOf[context] = model.fallback
	}
	for index, context := range ownContexts {
		model.entryOf[context] = entries[index+1]
	}
	return model, nil
}

// appendTable gives the entry of a table. A table of several symbols goes to pool.
func (model *decoderModel) appendTable(quantized []byte) uint32 {
	// the present symbols alone: the others add nothing to normalize
	var presentSymbols []uint32
	var weights []uint64
	for symbol, count := range quantized {
		if count > 0 {
			presentSymbols = append(presentSymbols, uint32(symbol))
			weights = append(weights, quantizedWeight(uint32(count)))
		}
	}
	switch len(presentSymbols) {
	case 0:
		return entryEmpty
	case 1:
		return entrySingle | presentSymbols[0]
	}
	offset := len(model.pool)
	firstSlot := uint32(0)
	for index, frequency := range normalize(weights, frequencyTotal) {
		descriptor := presentSymbols[index] | firstSlot<<firstSlotShift | uint32(frequency)<<frequencyShift
		model.pool = append(model.pool, descriptor)
		firstSlot += uint32(frequency)
	}
	slices.SortFunc(model.pool[offset:], func(a, b uint32) int {
		return cmp.Or(cmp.Compare(b>>frequencyShift, a>>frequencyShift), cmp.Compare(a, b))
	})
	return uint32(offset)
}

// descriptor is of the symbol that holds slot, in the table at offset.
func (model *decoderModel) descriptor(offset uint32, slot uint32) uint32 {
	// the symbols of a table hold every slot: the search ends within it; a
	// slot below a symbol's first wraps past its frequency
	for index := offset; ; index++ {
		descriptor := model.pool[index]
		if slot-descriptor>>firstSlotShift&firstSlotMask < descriptor>>frequencyShift {
			return descriptor
		}
	}
}

// tableMemory is the decoder tables of a file's models, against the reader's
// memory limit.
type tableMemory struct {
	used atomic.Int64
	max  int64
}

func (memory *tableMemory) reserve(size int64) error {
	if memory.used.Add(size) > memory.max {
		return fmt.Errorf("%w: models", ErrMemoryLimit)
	}
	return nil
}

// metaContext is the context of byte index of a raw model under the meta
// model, FORMAT.md 2.2: in a table the byte above and the byte before it,
// else the byte before it. raw holds at least the bytes before index.
func metaContext(raw []byte, index int, alphabetSize int) uint16 {
	const (
		tableContexts = 1 << 10
		maxNeighbor   = 31
	)
	previous := uint8(0)
	if index > 0 {
		previous = raw[index-1]
	}
	if index < ownCountSize {
		return uint16(previous)
	}
	tablesOffset := ownCountSize + 2*int64(binary.LittleEndian.Uint32(raw))
	tableOffset := int64(index) - tablesOffset
	if tableOffset < 0 {
		return uint16(previous)
	}
	above, left := uint8(0), uint8(0)
	if tableOffset >= int64(alphabetSize) {
		above = raw[index-alphabetSize]
	}
	if tableOffset%int64(alphabetSize) != 0 {
		left = previous
	}
	return tableContexts | uint16(min(above, maxNeighbor)) | uint16(min(left, maxNeighbor))<<5
}

// metaValues is each byte of a raw model under its context.
func metaValues(raw []byte, alphabetSize int) []codedValue {
	values := make([]codedValue, len(raw))
	for index, symbol := range raw {
		values[index] = codedValue{metaContext(raw, index, alphabetSize), int32(symbol)}
	}
	return values
}

// listedModel is a model as the models block lists it.
type listedModel struct {
	stream int
	raw    []byte
}

// writeModelsBlock is the meta model as it is, then every raw model coded
// under it, FORMAT.md 2.2; rawLen is what the format limits.
func writeModelsBlock(models []listedModel) (body []byte, rawLen int, err error) {
	metaTally := streamTally{alphabetSize: structuralAlphabetSize}
	for _, listed := range models {
		metaTally.add(metaValues(listed.raw, streamAlphabetSize(listed.stream)), false)
	}
	meta := metaTally.model(metaTableCost)
	body = append(body, meta.raw...)
	rawLen = len(meta.raw)
	body = binary.LittleEndian.AppendUint32(body, uint32(len(models)))
	for _, listed := range models {
		coded, isCoded := encodeStream(meta, metaValues(listed.raw, streamAlphabetSize(listed.stream)), false)
		if !isCoded {
			return nil, 0, fmt.Errorf("%w: the meta model does not code a model", ErrInternal)
		}
		body = binary.LittleEndian.AppendUint32(body, uint32(listed.stream))
		body = binary.LittleEndian.AppendUint32(body, uint32(len(listed.raw)))
		body = binary.LittleEndian.AppendUint32(body, uint32(len(coded)))
		body = append(body, coded...)
		rawLen += len(listed.raw)
	}
	return body, rawLen, nil
}

// FORMAT.md 2.2. A file whose decoder tables take more than maxMemory is
// refused.
func readModelsBlock(body []byte, maxMemory int64) (*ransModels, error) {
	if len(body) < ownCountSize {
		return nil, corrupt("tables")
	}
	metaOwnCount := binary.LittleEndian.Uint32(body)
	if metaOwnCount > maxOwnCount {
		return nil, corrupt("tables")
	}
	fields := byteCursor{data: body}
	metaRaw := fields.readBytes(uint32(rawModelLen(int(metaOwnCount), structuralAlphabetSize)))
	if fields.isShort {
		return nil, corrupt("tables")
	}
	memory := tableMemory{max: maxMemory}
	meta, err := newDecoderModel(metaRaw, structuralAlphabetSize, &memory)
	if err != nil {
		return nil, err
	}

	type modelEntry struct {
		id, rawLen uint32
		coded      []byte
	}
	entryCount := fields.readUint32()
	if fields.isShort || entryCount == 0 || entryCount > firstBlobStream {
		return nil, corrupt("tables")
	}
	entries := make([]modelEntry, entryCount)
	nextID := uint32(0)
	rawTotal := uint64(len(metaRaw))
	for index := range entries {
		entry := &entries[index]
		entry.id = fields.readUint32()
		entry.rawLen = fields.readUint32()
		entry.coded = fields.readBytes(fields.readUint32())
		if fields.isShort || entry.id < nextID || entry.id >= firstBlobStream {
			return nil, corrupt("tables")
		}
		nextID = entry.id + 1
		rawTotal += uint64(entry.rawLen)
	}
	if !fields.isAtEnd() {
		return nil, corrupt("tables")
	}
	// before any model is decoded: no model allocates more than the format allows
	if rawTotal > maxModelsRawLen {
		return nil, corrupt("models size")
	}

	models := new(ransModels)
	errs := make([]error, len(entries))
	inParallel(len(entries), func(index int) {
		entry := entries[index]
		alphabetSize := streamAlphabetSize(int(entry.id))
		raw, err := decodeRawModel(entry.coded, entry.rawLen, alphabetSize, meta)
		if err == nil {
			models[entry.id], err = newDecoderModel(raw, alphabetSize, &memory)
		}
		errs[index] = err
	})
	for _, err := range errs {
		if err != nil {
			return nil, err
		}
	}
	return models, nil
}

func decodeRawModel(coded []byte, rawLen uint32, alphabetSize int, meta *decoderModel) ([]byte, error) {
	decoder, err := newStreamDecoder(meta, coded)
	if err != nil {
		return nil, err
	}
	raw := make([]byte, rawLen)
	for index := range raw {
		symbol, isDecoded := decoder.symbol(metaContext(raw, index, alphabetSize))
		if !isDecoded {
			return nil, corrupt("model")
		}
		raw[index] = symbol
	}
	if !decoder.isDone() {
		return nil, corrupt("model")
	}
	return raw, nil
}

// streamTally counts the symbols of one stream per context, over the
// segments of a demo.
type streamTally struct {
	alphabetSize int
	rowOf        []uint32 // by context: 1 + the row of its counts; 0 for a context not counted
	rows         []uint32 // alphabetSize counts per row
}

// add counts the symbols of a structural stream, the buckets of a numeric one.
func (tally *streamTally) add(values []codedValue, isNumeric bool) {
	for _, coded := range values {
		context := int(coded.context)
		if context >= len(tally.rowOf) {
			tally.rowOf = append(tally.rowOf, make([]uint32, context+1-len(tally.rowOf))...)
		}
		row := tally.rowOf[context]
		if row == 0 {
			tally.rows = append(tally.rows, make([]uint32, tally.alphabetSize)...)
			row = uint32(len(tally.rows) / tally.alphabetSize)
			tally.rowOf[context] = row
		}
		symbol := uint16(coded.value)
		if isNumeric {
			symbol = residualBucket(coded.value)
		}
		// FORMAT.md 8 rule 4: a count stays at its maximum
		if count := &tally.rows[int(row-1)*tally.alphabetSize+int(symbol)]; *count < math.MaxUint32 {
			*count++
		}
	}
}

// contexts are the counted ones, ascending.
func (tally *streamTally) contexts() []uint16 {
	var contexts []uint16
	for context, row := range tally.rowOf {
		if row != 0 {
			contexts = append(contexts, uint16(context))
		}
	}
	return contexts
}

// counts are of a counted context.
func (tally *streamTally) counts(context uint16) []uint32 {
	row := int(tally.rowOf[context] - 1)
	return tally.rows[row*tally.alphabetSize:][:tally.alphabetSize]
}

// tableCost is of an own table in the models block, in bits, FORMAT.md 8.
type tableCost struct {
	base      uint64
	perSymbol uint64
}

var (
	// The best of a sweep over 387 demos; part of the canonical encoder.
	streamTableCost = tableCost{base: 48, perSymbol: 6}
	// A table of the meta model is stored as it is, a byte per symbol.
	metaTableCost = tableCost{base: 16 + 8*256, perSymbol: 0}
)

// FORMAT.md 8 rule 4
func (tally *streamTally) model(cost tableCost) *streamModel {
	alphabetSize := tally.alphabetSize
	ownContexts, fallback := tally.ownContexts(cost)
	raw := make([]byte, 0, rawModelLen(len(ownContexts), alphabetSize))
	raw = binary.LittleEndian.AppendUint32(raw, uint32(len(ownContexts)))
	for _, context := range ownContexts {
		raw = binary.LittleEndian.AppendUint16(raw, context)
	}
	raw = appendQuantized(raw, fallback)
	for _, context := range ownContexts {
		raw = appendQuantized(raw, tally.counts(context))
	}
	quantizedTables := raw[ownCountSize+2*len(ownContexts):]
	return &streamModel{raw, newTableOf(ownContexts), newRansTables(quantizedTables, alphabetSize)}
}

// ownContexts are those cheaper with a table of their own, or that the
// fallback table cannot code, FORMAT.md 8 rule 4.
func (tally *streamTally) ownContexts(cost tableCost) ([]uint16, []uint32) {
	contexts := tally.contexts()
	alphabetSize := tally.alphabetSize
	fallback := make([]uint32, alphabetSize)
	for _, context := range contexts {
		addCounts(fallback, tally.counts(context))
	}
	var ownContexts []uint16
	for range 2 {
		rebuiltFallback := make([]uint32, alphabetSize)
		ownContexts = nil
		for _, context := range contexts {
			counts := tally.counts(context)
			presentCount := uint64(0)
			for _, count := range counts {
				if count > 0 {
					presentCount++
				}
			}
			ownCost := entropyBits(counts) + (cost.base+cost.perSymbol*presentCount)<<16
			fallbackCost, isCodable := crossBits(counts, fallback)
			isCheaperAsOwn := !isCodable || ownCost < fallbackCost
			if isCheaperAsOwn {
				ownContexts = append(ownContexts, context)
			} else {
				addCounts(rebuiltFallback, counts)
			}
		}
		fallback = rebuiltFallback
	}
	return ownContexts, fallback
}

// entropyBits is the size of the counted symbols coded with their own
// frequencies, in bits with 16 fraction bits as log2Fixed.
func entropyBits(counts []uint32) uint64 {
	size, _ := crossBits(counts, counts)
	return size
}

// crossBits is the size of the counted symbols coded with a table built from
// reference; false if that table lacks one of them.
func crossBits(counts []uint32, reference []uint32) (uint64, bool) {
	var total uint64
	for _, count := range reference {
		total += uint64(count)
	}
	logTotal := log2Fixed(max(total, 1))
	size := uint64(0)
	for symbol, count := range counts {
		if count == 0 {
			continue
		}
		if reference[symbol] == 0 {
			return 0, false
		}
		size += uint64(count) * (logTotal - log2Fixed(uint64(reference[symbol])))
	}
	return size, true
}

func appendQuantized(table []byte, counts []uint32) []byte {
	for _, count := range counts {
		table = append(table, uint8(quantize(count)))
	}
	return table
}

func addCounts(sum []uint32, counts []uint32) {
	for symbol, count := range counts {
		sum[symbol] = uint32(min(uint64(sum[symbol])+uint64(count), math.MaxUint32))
	}
}

func streamAlphabetSize(stream int) int {
	if stream >= firstNumericStream {
		return numericAlphabetSize
	}
	return structuralAlphabetSize
}

// bitWriter writes mantissa bits, FORMAT.md Appendix A: least significant
// bit first, the last byte padded with zeros.
type bitWriter struct {
	data     []byte
	bitCount int
}

func (writer *bitWriter) write(value uint32, count int) {
	for index := range count {
		if writer.bitCount%8 == 0 {
			writer.data = append(writer.data, 0)
		}
		bit := uint8(value>>index) & 1
		writer.data[len(writer.data)-1] |= bit << (writer.bitCount % 8)
		writer.bitCount++
	}
}

// bitReader reads mantissa bits, FORMAT.md 6.4: least significant bit
// first, zeros past the end.
type bitReader struct {
	data     []byte
	position int
}

func (reader *bitReader) read(count int) uint32 {
	var value uint32
	for index := range count {
		byteIndex := reader.position / 8
		if byteIndex < len(reader.data) {
			bit := reader.data[byteIndex] >> (reader.position % 8) & 1
			value |= uint32(bit) << index
		}
		reader.position++
	}
	return value
}

// FORMAT.md 6.5: the bits end within the last byte.
func (reader *bitReader) isDone() bool {
	return (reader.position+7)/8 == len(reader.data)
}

// streamDecoder decodes one structural or numeric stream of a segment,
// FORMAT.md 6.1, 6.4 and 6.5.
type streamDecoder struct {
	model        *decoderModel
	rans         []byte
	wordPosition int
	state        uint32
	mantissas    bitReader
}

func newStreamDecoder(model *decoderModel, body []byte) (*streamDecoder, error) {
	fields := byteCursor{data: body}
	rans := fields.readBytes(fields.readUint32())
	if fields.isShort {
		return nil, corrupt("rans stream")
	}
	decoder := &streamDecoder{
		model:     model,
		rans:      rans,
		mantissas: bitReader{data: body[fields.position:]},
	}
	high := decoder.word()
	decoder.state = high<<16 | decoder.word()
	if decoder.state < ransLowerBound {
		return nil, corrupt("rans stream")
	}
	return decoder, nil
}

// symbol is false if the context's table is empty.
func (decoder *streamDecoder) symbol(context uint16) (uint8, bool) {
	model := decoder.model
	entry := model.fallback
	if int(context) < len(model.entryOf) {
		entry = model.entryOf[context]
	}
	if entry == entryEmpty {
		return 0, false
	}
	// FORMAT.md 6.4: the only symbol of a table leaves the state as it is
	if entry&entrySingle != 0 {
		return uint8(entry), true
	}
	slot := decoder.state & (frequencyTotal - 1)
	descriptor := model.descriptor(entry, slot)
	firstSlot := descriptor >> firstSlotShift & firstSlotMask
	state := descriptor>>frequencyShift*(decoder.state>>scaleBits) + slot - firstSlot
	if state < ransLowerBound {
		state = state<<16 | decoder.word()
	}
	decoder.state = state
	return uint8(descriptor), true
}

// value is the next residual of a numeric stream: a bucket symbol, then
// the mantissa bits below the leading one.
func (decoder *streamDecoder) value(context uint16) (int32, bool) {
	bucket, isDecoded := decoder.symbol(context)
	if !isDecoded {
		return 0, false
	}
	bitLen := (int(bucket) + 1) / 2
	if bitLen == 0 {
		return 0, true
	}
	magnitude := uint32(1)<<(bitLen-1) | decoder.mantissas.read(bitLen-1)
	if bucket%2 == 0 {
		return -int32(magnitude), true
	}
	return int32(magnitude), true
}

func (decoder *streamDecoder) isDone() bool {
	return decoder.state == ransLowerBound &&
		decoder.wordPosition == len(decoder.rans) &&
		decoder.mantissas.isDone()
}

func (decoder *streamDecoder) word() uint32 {
	var word uint16
	if decoder.wordPosition+2 <= len(decoder.rans) {
		word = binary.LittleEndian.Uint16(decoder.rans[decoder.wordPosition:])
	}
	decoder.wordPosition += 2
	return uint32(word)
}

// encodeStream is false if the model does not hold a symbol, FORMAT.md 6.1
// and Appendix A.
func encodeStream(model *streamModel, values []codedValue, isNumeric bool) ([]byte, bool) {
	state := uint32(ransLowerBound)
	var reversedWords []uint16
	for index := len(values) - 1; index >= 0; index-- {
		symbol := uint8(values[index].value)
		if isNumeric {
			symbol = uint8(residualBucket(values[index].value))
		}
		table := model.table(values[index].context)
		start, frequency := table.find(symbol)
		if frequency == 0 {
			return nil, false
		}
		if uint64(state) >= uint64(frequency)<<20 {
			reversedWords = append(reversedWords, uint16(state))
			state >>= 16
		}
		state = (state/frequency)<<scaleBits + state%frequency + start
	}
	reversedWords = append(reversedWords, uint16(state), uint16(state>>16))

	var mantissas bitWriter
	if isNumeric {
		for _, coded := range values {
			magnitude := uint32(coded.value)
			if coded.value < 0 {
				magnitude = -magnitude
			}
			mantissas.write(magnitude, max(bits.Len32(magnitude)-1, 0))
		}
	}

	body := binary.LittleEndian.AppendUint32(nil, uint32(2*len(reversedWords)))
	for _, word := range slices.Backward(reversedWords) {
		body = binary.LittleEndian.AppendUint16(body, word)
	}
	return append(body, mantissas.data...), true
}
