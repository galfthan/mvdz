package mvdz

import "encoding/binary"

// The blob bytes of a segment as LZ77 tokens, FORMAT.md 6.6: a
// literal byte, or a match that copies bytes already produced. Three streams
// code them, with the models every other stream uses.

// lzToken is a literal or a match; a literal has length 0.
type lzToken struct {
	length   int
	distance int
	literal  uint8
}

// lzParse is the canonical parse, FORMAT.md 8 rule 10: the longest of at
// most maxChain earlier positions with the same hash, the nearest of equally
// long ones; a literal instead where the next position has a longer match.
func lzParse(data []byte) []lzToken {
	const minMatch = 4
	chains := newLZChains(data)
	var tokens []lzToken
	for position := 0; position < len(data); {
		length, start := chains.longestMatch(position)
		chains.insert(position)
		isMatch := length >= minMatch
		if isMatch {
			nextLen, _ := chains.longestMatch(position + 1)
			isMatch = nextLen <= length
		}
		if !isMatch {
			tokens = append(tokens, lzToken{literal: data[position]})
			position++
			continue
		}
		tokens = append(tokens, lzToken{length: length, distance: position - start})
		for covered := position + 1; covered < position+length; covered++ {
			chains.insert(covered)
		}
		position += length
	}
	return tokens
}

// lzChains is the earlier positions of the parse, by the hash of their four
// bytes: the latest position of each hash, and for each position the one
// before it.
type lzChains struct {
	data    []byte
	latest  []int
	earlier []int
}

const (
	lzHashBits = 15
	lzNone     = -1
)

func newLZChains(data []byte) *lzChains {
	latest := make([]int, 1<<lzHashBits)
	for slot := range latest {
		latest[slot] = lzNone
	}
	return &lzChains{data: data, latest: latest, earlier: make([]int, len(data))}
}

func (chains *lzChains) hash(position int) (int, bool) {
	if position+4 > len(chains.data) {
		return 0, false
	}
	product := binary.LittleEndian.Uint32(chains.data[position:]) * 0x9E3779B1
	return int(product >> (32 - lzHashBits)), true
}

func (chains *lzChains) insert(position int) {
	if slot, isHashed := chains.hash(position); isHashed {
		chains.earlier[position] = chains.latest[slot]
		chains.latest[slot] = position
	}
}

// longestMatch is the length and start of the longest match of position, 0
// without one.
func (chains *lzChains) longestMatch(position int) (bestLen, bestStart int) {
	const maxChain = 32
	candidate := lzNone
	if slot, isHashed := chains.hash(position); isHashed {
		candidate = chains.latest[slot]
	}
	for steps := 0; candidate != lzNone && steps < maxChain; steps++ {
		length := commonPrefixLen(chains.data[candidate:], chains.data[position:])
		if length > bestLen {
			bestLen, bestStart = length, candidate
		}
		candidate = chains.earlier[candidate]
	}
	return bestLen, bestStart
}

func commonPrefixLen(earlier []byte, later []byte) int {
	length := 0
	for length < len(later) && earlier[length] == later[length] {
		length++
	}
	return length
}

// blobClasses is which blob stream a blob byte belongs to, part of the
// context of its token; blobs are the blob streams of the segment in order.
type blobClasses struct {
	blobs []streamEntry
	end   int
	class uint16
}

// at is the class of the blob byte at position, which never goes back.
func (classes *blobClasses) at(position int) uint16 {
	const maxClass = 255
	for position >= classes.end && len(classes.blobs) > 0 {
		blob := classes.blobs[0]
		classes.blobs = classes.blobs[1:]
		classes.end += int(blob.len)
		classes.class = uint16(min(blob.id-firstBlobStream, maxClass))
	}
	return classes.class
}

// lzCode collects tokens as their streams code them; data is what they
// expand to.
func lzCode(data []byte, tokens []lzToken, blobs []streamEntry, streams *segmentStreams) {
	classes := blobClasses{blobs: blobs}
	position := 0
	previousLen := 0
	for _, token := range tokens {
		class := classes.at(position)
		lengthContext := residualBucket(int32(previousLen)) | class<<6
		streams.collected[streamLZLength] = append(streams.collected[streamLZLength], codedValue{lengthContext, int32(token.length)})
		if token.length == 0 {
			previousByte := uint8(0)
			if position > 0 {
				previousByte = data[position-1]
			}
			streams.collected[streamLZLiteral] = append(streams.collected[streamLZLiteral], codedValue{uint16(previousByte) | class<<8, int32(token.literal)})
			position++
		} else {
			distanceContext := residualBucket(int32(token.length)) | class<<6
			streams.collected[streamLZDistance] = append(streams.collected[streamLZDistance], codedValue{distanceContext, int32(token.distance)})
			position += token.length
		}
		previousLen = token.length
	}
}

// lzExpand decodes the blobTotal blob bytes of a segment from its tokens.
func lzExpand(streams *segmentStreams, blobTotal int, blobs []streamEntry) ([]byte, error) {
	classes := blobClasses{blobs: blobs}
	blobBytes := make([]byte, 0, blobTotal)
	previousLen := 0
	for len(blobBytes) < blobTotal {
		class := classes.at(len(blobBytes))
		codedLen, isDecoded := streams.residual(streamLZLength, residualBucket(int32(previousLen))|class<<6, 0)
		if !isDecoded || codedLen < 0 {
			return nil, corrupt("blob tokens")
		}
		length := int(codedLen)
		if length == 0 {
			previousByte := uint8(0)
			if len(blobBytes) > 0 {
				previousByte = blobBytes[len(blobBytes)-1]
			}
			literal, isDecoded := streams.symbol(streamLZLiteral, uint16(previousByte)|class<<8, 0)
			if !isDecoded {
				return nil, corrupt("blob tokens")
			}
			blobBytes = append(blobBytes, literal)
		} else {
			codedDistance, isDecoded := streams.residual(streamLZDistance, residualBucket(int32(length))|class<<6, 0)
			distance := int(codedDistance)
			isInside := isDecoded && distance >= 1 && distance <= len(blobBytes) && length <= blobTotal-len(blobBytes)
			if !isInside {
				return nil, corrupt("blob tokens")
			}
			// byte by byte: a match may run into the bytes it produces
			for range length {
				blobBytes = append(blobBytes, blobBytes[len(blobBytes)-distance])
			}
		}
		previousLen = length
	}
	return blobBytes, nil
}
