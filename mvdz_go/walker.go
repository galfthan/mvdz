package mvdz

import (
	"bytes"
	"encoding/binary"
	"math/bits"
)

// walk runs the walk of FORMAT.md 5 to 7 over raw in both directions:
// encoding reads the symbols from raw, decoding fills raw from the coder.
// On failure frameStart is the offset of the frame that failed.
func walk(raw []byte, mode byte, coder *rangeCoder) (frameStart int, err error) {
	walker := &walker{raw: raw, coder: coder, coordSize: 2, angleSize: 1}
	if mode != 0 {
		walker.coordSize = 4
	}
	if mode == 2 {
		walker.angleSize = 2
	}
	var lastType, lastTime byte
	for walker.position < len(raw) {
		frameStart = walker.position
		if err := walker.frame(&lastType, &lastTime); err != nil {
			return frameStart, err
		}
	}
	return 0, nil
}

// walker is the segment state of FORMAT.md 5 to 7. Each segment starts from
// zero.
type walker struct {
	raw      []byte
	position int
	coder    *rangeCoder

	coordSize   int
	angleSize   int
	time        int32
	first       [8]int
	players     [256]player
	entities    [512]entity
	users       [256]user
	stats       [32][256]byte
	follower    [513]byte
	bitsHistory [256]byte
	lastPlayer  byte
	lastUser    int
	lastHeader  byte
	history     uint16
	point       [3]uint32
}

type player struct {
	flags    [2]byte
	frame    byte
	age      int
	time     int32
	interval int32
	tracks   [6]track
}

type entity struct {
	frame  byte
	tracks [6]track
}

type user struct {
	fields [10]byte
	angles [3]track
}

type track struct {
	last     uint32
	velocity int32
	residual int32
}

var usercmdHeader = []byte{23, 0, 0, 0, 1, 0}

const maxTempEntityKind = 13

// frame is FORMAT.md 5.2.
func (walker *walker) frame(lastType, lastTime *byte) error {
	var err error
	if *lastTime, err = walker.byte(fieldTime, int(*lastType)+256*int(*lastTime&15)); err != nil {
		return err
	}
	if *lastType, err = walker.byte(fieldType, int(*lastType)+256*boolInt(*lastTime != 0)); err != nil {
		return err
	}
	walker.time += int32(*lastTime)
	kind := int(*lastType & 7)
	if kind == demSet {
		return walker.plain(8)
	}
	if kind == 0 || kind == 7 {
		return corrupt("frame type")
	}
	if kind == demMultiple {
		mask, err := walker.word(fieldMask, 0, 4)
		if err != nil {
			return err
		}
		if mask == 0 {
			kind = 7
		}
	}
	length, err := walker.take(4)
	if err != nil {
		return err
	}
	start := walker.position
	payloadEnd := 0
	if walker.coder.isEncode {
		payloadLen := binary.LittleEndian.Uint32(length)
		if uint64(payloadLen) > uint64(len(walker.raw)-start) {
			return corrupt("payload length")
		}
		payloadEnd = start + int(payloadLen)
	}
	if err := walker.payload(kind, int(*lastType>>3), payloadEnd); err != nil {
		return err
	}
	if walker.coder.isEncode && walker.position != payloadEnd {
		return corrupt("short command")
	}
	binary.LittleEndian.PutUint32(length, uint32(walker.position-start))
	return nil
}

// payload is FORMAT.md 5.3. The encoder reads up to payloadEnd.
func (walker *walker) payload(kind, target, payloadEnd int) error {
	first := walker.first[kind]
	previous := 0
	for {
		source := byte(0)
		if walker.coder.isEncode {
			if walker.position > payloadEnd {
				return corrupt("short command")
			}
			source = nextCommand(walker.raw[walker.position:payloadEnd], kind, walker.coordSize)
		}
		command, err := walker.coder.symbol(fieldCommand, (kind*8+first)*64+previous, source)
		if err != nil {
			return err
		}
		if previous == 0 {
			walker.first[kind] = int(command & 7)
		}
		if command == 0 {
			return nil
		}
		if command == 255 {
			return walker.suffix(payloadEnd)
		}
		previous = int(command)
		if kind == 7 {
			if command != 1 {
				return corrupt("hidden command")
			}
			if err := walker.usercmd(); err != nil {
				return err
			}
			continue
		}
		commandByte, err := walker.take(1)
		if err != nil {
			return err
		}
		commandByte[0] = command
		if err := walker.body(command, target); err != nil {
			return err
		}
	}
}

// suffix is the rest of a payload as its length and plain bytes.
func (walker *walker) suffix(payloadEnd int) error {
	var source [4]byte
	binary.LittleEndian.PutUint32(source[:], uint32(payloadEnd-walker.position))
	count := 0
	for index := range 3 {
		symbol, err := walker.coder.symbol(fieldLength, index, source[index])
		if err != nil {
			return err
		}
		count |= int(symbol) << (8 * index)
	}
	if count == 0 {
		return corrupt("empty suffix")
	}
	return walker.plain(count)
}

// body is FORMAT.md 5.4.
func (walker *walker) body(command byte, target int) error {
	switch command {
	case svcPlayerInfo:
		return walker.player()
	case svcPacketEntities:
		return walker.packetEntities()
	case 48:
		header, err := walker.delta(fieldHeader, 0, walker.lastHeader)
		if err != nil {
			return err
		}
		walker.lastHeader = header
		return walker.packetEntities()
	case 3:
		index, err := walker.byte(fieldStatIndex, 0)
		if err != nil {
			return err
		}
		stat := &walker.stats[target][index]
		*stat, err = walker.delta(fieldStatValue, int(index), *stat)
		return err
	case 6:
		return walker.sound()
	case svcTempEntity:
		return walker.tempEntity()
	}
	bodyLen, isKnown := bodyLen(command, walker.coordSize)
	if !isKnown {
		return corrupt("command")
	}
	return walker.plain(bodyLen)
}

// player is FORMAT.md 7.1.
func (walker *walker) player() error {
	number, err := walker.byte(fieldPlayer, int(walker.lastPlayer))
	if err != nil {
		return err
	}
	walker.lastPlayer = number
	player := &walker.players[number]
	for index := range player.flags {
		if player.flags[index], err = walker.byte(fieldFlags, index*256+int(player.flags[index])); err != nil {
			return err
		}
	}
	flags := uint16(player.flags[0]) | uint16(player.flags[1])<<8
	frame, err := walker.delta(fieldFrame, int(player.frame)+256*player.age, player.frame)
	if err != nil {
		return err
	}
	if player.frame == frame {
		player.age = min(player.age+1, 7)
	} else {
		player.age = 0
	}
	player.frame = frame
	interval := walker.time - player.time
	for axis := range player.tracks {
		field, size := fieldPlayerOrigin, walker.coordSize
		if axis >= 3 {
			field, size = fieldPlayerAngle, 2
		}
		track := &player.tracks[axis]
		change := track.velocity
		if size == 2 && player.interval != 0 {
			change = change * min(interval, 32767) / player.interval
		}
		if err := walker.axis(track, field, axis%3, size, flags&(1<<axis) != 0, change); err != nil {
			return err
		}
	}
	player.time = walker.time
	player.interval = min(interval, 32767)
	const extraFlags = 1<<6 | 1<<7 | 1<<10 | 1<<11 // model, skin, effects, weapon frame
	return walker.plain(bits.OnesCount16(flags & extraFlags))
}

// packetEntities is FORMAT.md 7.2.
func (walker *walker) packetEntities() error {
	previous := 512
	for {
		follower := &walker.follower[previous]
		low, err := walker.delta(fieldGap, int(*follower), byte(previous))
		if err != nil {
			return err
		}
		*follower = low - byte(previous)
		high, err := walker.byte(fieldBits, int(walker.bitsHistory[low]))
		if err != nil {
			return err
		}
		word := uint16(low) | uint16(high)<<8
		if word == 0 {
			return nil
		}
		number := int(word & 511)
		previous = number
		walker.bitsHistory[low] = high
		bits := word &^ 511
		if bits&(1<<15) != 0 {
			moreBits, err := walker.byte(fieldMore, int(high))
			if err != nil {
				return err
			}
			bits |= uint16(moreBits)
		}
		more := uint16(0)
		if bits&(1<<7) != 0 {
			moreLow, err := walker.byte(fieldMore, 256)
			if err != nil {
				return err
			}
			more = uint16(moreLow)
			if more&(1<<7) != 0 {
				moreHigh, err := walker.byte(fieldMore, 257)
				if err != nil {
					return err
				}
				more |= uint16(moreHigh) << 8
			}
		}
		if bits&(1<<2) != 0 {
			err = walker.plain(1)
		} else if more&(1<<3) != 0 {
			err = walker.plain(2)
		}
		if err != nil {
			return err
		}
		entity := &walker.entities[number]
		if bits&(1<<13) != 0 {
			if entity.frame, err = walker.delta(fieldEntityFrame, 0, entity.frame); err != nil {
				return err
			}
		}
		if err := walker.plain(popcount16((bits >> 3) & 7)); err != nil {
			return err
		}
		for axis, angleBit := range [3]int{0, 12, 1} {
			origin := &entity.tracks[axis]
			if err := walker.axis(origin, fieldEntityOrigin, axis, walker.coordSize, bits&(1<<(9+axis)) != 0, origin.velocity); err != nil {
				return err
			}
			if err := walker.axis(&entity.tracks[3+axis], fieldEntityAngle, axis, walker.angleSize, bits&(1<<angleBit) != 0, 0); err != nil {
				return err
			}
		}
		if err := walker.plain(popcount16(more&7) + 3*boolInt(more&(1<<10) != 0)); err != nil {
			return err
		}
	}
}

// sound is FORMAT.md 7.3: the origin from the latest origin of its entity.
func (walker *walker) sound() error {
	channel, err := walker.word(fieldChannel, 0, 2)
	if err != nil {
		return err
	}
	if err := walker.plain(bits.OnesCount32(channel >> 14)); err != nil {
		return err
	}
	sound, err := walker.byte(fieldSound, int(channel&7))
	if err != nil {
		return err
	}
	number := int(channel>>3) & 1023
	tracks := &walker.entities[number&511].tracks
	if 1 <= number && number <= 32 {
		tracks = &walker.players[number-1].tracks
	}
	for axis := range 3 {
		if _, _, err := walker.value(fieldSoundOrigin, int(sound), walker.coordSize, tracks[axis].last); err != nil {
			return err
		}
	}
	return nil
}

// tempEntity is FORMAT.md 7.3: a beam from a player, then a point from the last.
func (walker *walker) tempEntity() error {
	kind, err := walker.byte(fieldKind, 0)
	if err != nil {
		return err
	}
	if kind > maxTempEntityKind {
		return corrupt("unsupported field")
	}
	if kind == 2 || kind == 12 {
		if err := walker.plain(1); err != nil {
			return err
		}
	}
	if kind == 5 || kind == 6 || kind == 9 {
		number, err := walker.word(fieldChannel, 2, 2)
		if err != nil {
			return err
		}
		for axis := range walker.point {
			prediction := uint32(0)
			if 1 <= number && number <= 32 {
				prediction = walker.players[number-1].tracks[axis].last
			}
			if walker.point[axis], _, err = walker.value(fieldTempOrigin, 0, walker.coordSize, prediction); err != nil {
				return err
			}
		}
	}
	for axis := range walker.point {
		if walker.point[axis], _, err = walker.value(fieldTempOrigin, int(kind)+1, walker.coordSize, walker.point[axis]); err != nil {
			return err
		}
	}
	return nil
}

// usercmd is FORMAT.md 7.4.
func (walker *walker) usercmd() error {
	header, err := walker.take(len(usercmdHeader))
	if err != nil {
		return err
	}
	copy(header, usercmdHeader)
	number, err := walker.byte(fieldUser, walker.lastUser)
	if err != nil {
		return err
	}
	walker.lastUser = (walker.lastUser<<5 | int(number&31)) & 1023
	user := &walker.users[number]
	for index := range user.fields {
		if index == 2 {
			for axis := range user.angles {
				angle := &user.angles[axis]
				if err := walker.axis(angle, fieldUserAngle, axis, 4, true, angle.velocity); err != nil {
					return err
				}
			}
		}
		if user.fields[index], err = walker.byte(fieldUserByte, index*256+int(user.fields[index])); err != nil {
			return err
		}
	}
	return nil
}

// axis is the track step of FORMAT.md 6.
func (walker *walker) axis(track *track, field field, axis, size int, isSent bool, change int32) error {
	if !isSent {
		track.velocity = 0
		track.residual = 0
		return nil
	}
	context := (axis*16+velocityWidth(track.velocity))*24 + min(int(bucket(track.residual)), 23)
	value, residual, err := walker.value(field, context, size, track.last+uint32(change))
	if err != nil {
		return err
	}
	widthSize := size
	if field == fieldUserAngle {
		widthSize = 2
	}
	track.velocity = difference(value, track.last, widthSize)
	track.last = value
	track.residual = residual
	return nil
}

// value is FORMAT.md 6: the value and its residual.
func (walker *walker) value(field field, context, size int, prediction uint32) (uint32, int32, error) {
	valueBytes, err := walker.take(size)
	if err != nil {
		return 0, 0, err
	}
	var source [4]byte
	copy(source[:], valueBytes)
	value := binary.LittleEndian.Uint32(source[:])
	isGrid := field == fieldUserAngle
	if walker.coder.isEncode && isGrid {
		grid, isOnGrid := gridFromFloat32Bits(value)
		if !isOnGrid {
			return 0, 0, corrupt("usercmd grid")
		}
		value = uint32(grid)
	}
	widthSize := size
	if isGrid {
		widthSize = 2
	}
	residual, err := walker.coder.residual(field, context, difference(value, prediction, widthSize))
	if err != nil {
		return 0, 0, err
	}
	if residual != difference(uint32(residual), 0, widthSize) {
		return 0, 0, corrupt("residual width")
	}
	value = (prediction + uint32(residual)) & (uint32(0xffffffff) >> (32 - 8*widthSize))
	if !walker.coder.isEncode {
		valueBits := value
		if isGrid {
			valueBits = gridToFloat32Bits(uint16(value))
		}
		binary.LittleEndian.PutUint32(source[:], valueBits)
		copy(valueBytes, source[:size])
	}
	return value, residual, nil
}

// plain is FORMAT.md 5.1: bytes in the context of the plain bytes before them.
func (walker *walker) plain(count int) error {
	plainBytes, err := walker.take(count)
	if err != nil {
		return err
	}
	for index, source := range plainBytes {
		symbol, err := walker.coder.symbol(fieldPlain, int(walker.history), source)
		if err != nil {
			return err
		}
		plainBytes[index] = symbol
		walker.history = walker.history<<8 | uint16(symbol)
	}
	return nil
}

func (walker *walker) word(field field, context, size int) (uint32, error) {
	value := uint32(0)
	for index := range size {
		symbol, err := walker.byte(field, context+index)
		if err != nil {
			return 0, err
		}
		value |= uint32(symbol) << (8 * index)
	}
	return value, nil
}

func (walker *walker) byte(field field, context int) (byte, error) {
	return walker.delta(field, context, 0)
}

// delta codes a byte as its difference from previous.
func (walker *walker) delta(field field, context int, previous byte) (byte, error) {
	if walker.position >= len(walker.raw) {
		return 0, corrupt("byte")
	}
	current := &walker.raw[walker.position]
	symbol, err := walker.coder.symbol(field, context, *current-previous)
	if err != nil {
		return 0, err
	}
	*current = symbol + previous
	walker.position++
	return *current, nil
}

func (walker *walker) take(count int) ([]byte, error) {
	if count > len(walker.raw)-walker.position {
		return nil, corrupt("field length")
	}
	taken := walker.raw[walker.position : walker.position+count]
	walker.position += count
	return taken, nil
}

// nextCommand is the command the encoder chooses at the start of rest, the
// unread bytes of the payload, FORMAT.md 5.3: 255 also for a body that would
// fail on the bytes ahead.
func nextCommand(rest []byte, kind, coordSize int) byte {
	if len(rest) == 0 {
		return 0
	}
	if kind == 7 {
		isUsercmd := len(rest) >= 29 && bytes.HasPrefix(rest, usercmdHeader)
		for offset := 9; isUsercmd && offset < 21; offset += 4 {
			_, isUsercmd = gridFromFloat32Bits(binary.LittleEndian.Uint32(rest[offset:]))
		}
		if isUsercmd {
			return 1
		}
		return 255
	}
	command := rest[0]
	isWalkable := false
	switch command {
	case 6, svcPlayerInfo, svcPacketEntities, 48:
		isWalkable = true
	case svcTempEntity:
		isWalkable = len(rest) > 1 && rest[1] <= maxTempEntityKind
	default:
		bodyLen, isKnown := bodyLen(command, coordSize)
		isWalkable = isKnown && bodyLen < len(rest)
	}
	if isWalkable {
		return command
	}
	return 255
}

// bodyLen is the body length of a command of FORMAT.md 5.4 with a body of
// fixed length, all plain bytes but command 3.
func bodyLen(command byte, coordSize int) (int, bool) {
	switch command {
	case 1, 27, 28, 34, 35:
		return 0, true
	case 24, 32, 44:
		return 1, true
	case 3, 39, 53:
		return 2, true
	case 14, 36:
		return 3, true
	case 37, 38:
		return 5, true
	case 19:
		return 2 + 3*coordSize, true
	}
	return 0, false
}

// difference is value - prediction as a signed number of size bytes.
func difference(value, prediction uint32, size int) int32 {
	shift := 32 - 8*size
	return int32((value-prediction)<<shift) >> shift
}

// velocityWidth is the bit length of the magnitude, at most 15.
func velocityWidth(velocity int32) int {
	magnitude := uint32(velocity)
	if velocity < 0 {
		magnitude = -magnitude
	}
	return min(bits.Len32(magnitude), 15)
}

func popcount16(value uint16) int {
	return bits.OnesCount16(value)
}

func boolInt(value bool) int {
	if value {
		return 1
	}
	return 0
}
