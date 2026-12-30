package mvdz

import (
	"bytes"
	"encoding/binary"
	"math/bits"
	"sync"
)

// walk runs the walk of FORMAT.md 5 to 7 over raw in both directions:
// encoding reads the symbols from raw, decoding fills raw from the coder.
func walk(raw []byte, mode mode, coder *rangeCoder) error {
	state := walkers.Get().(*walker)
	defer walkers.Put(state)
	*state = walker{raw: raw, coder: coder, coordSize: mode.coordSize(), angleSize: mode.angleSize()}
	if mode.hasUpdates {
		state.updates = new(updates)
	}
	var lastType, lastTime byte
	for state.position < len(raw) {
		if err := state.frame(&lastType, &lastTime); err != nil {
			return err
		}
	}
	return nil
}

// walkers keeps the state of finished walks to save its allocation.
var walkers = sync.Pool{New: func() any { return new(walker) }}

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
	updates     *updates
}

type updates struct {
	slots    [updateCount]update
	follower [updateCount + 1]byte
	time     track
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

type update struct {
	fields [4]byte
	frame  byte
	tracks [6]track
	speeds [3]track
	bytes  [updateByteWeaponFrame + 1]byte
}

// The index in update.bytes after the two bytes of each of the three moves.
const (
	updateByteFlags = 6 + iota
	updateByteMoveType
	updateByteMsec
	updateByteWeaponFrame
)

type track struct {
	last     uint32
	velocity int32
	residual int32
}

var usercmdHeader = []byte{23, 0, 0, 0, 1, 0}

const maxTempEntityEffect = 13

const usercmdSize = 29

const updateCount = 2048

const (
	updateHeadNumber    = 1<<14 - 1
	updateHeadIsLong    = 1 << 14
	updateHeadIsRemoval = 1 << 15
)

const (
	updateFieldFrame       = 1 << 0
	updateFieldOriginXY    = 1 << 1
	updateFieldOriginZ     = 1 << 2
	updateFieldAnglesXZ    = 1 << 3
	updateFieldAngleY      = 1 << 4
	updateFieldEffects     = 1 << 5
	updateFieldPrediction  = 1 << 6
	updateFieldWideIndices = 1 << 9
	updateFieldModel       = 1 << 10
	updateFieldSkin        = 1 << 11
	updateFieldColorMap    = 1 << 12
	updateFieldSolid       = 1 << 13
	updateFieldFlags       = 1 << 14
	updateFieldAlpha       = 1 << 16
	updateFieldScale       = 1 << 17
	updateFieldBones       = 1 << 18
	updateFieldDrawFlags   = 1 << 19
	updateFieldTag         = 1 << 20
	updateFieldLight       = 1 << 21
	updateFieldTrail       = 1 << 22
	updateFieldColorMod    = 1 << 24
	updateFieldGlow        = 1 << 25
	updateFieldFatness     = 1 << 26
	updateFieldModel2      = 1 << 27
	updateFieldGravity     = 1 << 28
	updateFieldWideEffects = 1 << 29

	updateFieldOneByte = updateFieldColorMap | updateFieldFlags | updateFieldAlpha | updateFieldScale
	// Bone data and two bits without a layout.
	updateFieldUnsized = updateFieldBones | 1<<30 | 1<<31
)

// By axis.
var (
	updateFieldOrigins = [3]uint32{updateFieldOriginXY, updateFieldOriginXY, updateFieldOriginZ}
	updateFieldAngles  = [3]uint32{updateFieldAnglesXZ, updateFieldAngleY, updateFieldAnglesXZ}
)

const (
	predictionFlagMoves       = 1<<3 - 1
	predictionFlagMoveType    = 1 << 3
	predictionFlagSpeedXY     = 1 << 4
	predictionFlagSpeedZ      = 1 << 5
	predictionFlagMsec        = 1 << 6
	predictionFlagWeaponFrame = 1 << 7
)

// By axis.
var predictionFlagSpeeds = [3]byte{predictionFlagSpeedXY, predictionFlagSpeedXY, predictionFlagSpeedZ}

// playerExtraFlags are model, skin, effects, weapon frame: plain bytes after
// the axes.
const playerExtraFlags = 1<<6 | 1<<7 | 1<<10 | 1<<11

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
			source = walker.nextCommand(walker.raw[walker.position:payloadEnd], kind)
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
	case svcEntityUpdates:
		return walker.entityUpdates()
	}
	bodyLen, isKnown := fixedBodyLen(command, walker.coordSize)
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
	return walker.plain(bits.OnesCount16(flags & playerExtraFlags))
}

// packetEntities is FORMAT.md 7.2.
func (walker *walker) packetEntities() error {
	lastNumber := 512
	for {
		follower := &walker.follower[lastNumber]
		low, err := walker.delta(fieldGap, int(*follower), byte(lastNumber))
		if err != nil {
			return err
		}
		*follower = low - byte(lastNumber)
		high, err := walker.byte(fieldBits, int(walker.bitsHistory[low]))
		if err != nil {
			return err
		}
		head := uint16(low) | uint16(high)<<8
		if head == 0 {
			return nil
		}
		number := int(head & 511)
		lastNumber = number
		walker.bitsHistory[low] = high
		flags := head &^ 511
		if flags&(1<<15) != 0 {
			moreBits, err := walker.byte(fieldMore, int(high))
			if err != nil {
				return err
			}
			flags |= uint16(moreBits)
		}
		more := uint16(0)
		if flags&(1<<7) != 0 {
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
		if flags&(1<<2) != 0 {
			err = walker.plain(1)
		} else if more&(1<<3) != 0 {
			err = walker.plain(2)
		}
		if err != nil {
			return err
		}
		entity := &walker.entities[number]
		if flags&(1<<13) != 0 {
			if entity.frame, err = walker.delta(fieldEntityFrame, 0, entity.frame); err != nil {
				return err
			}
		}
		if err := walker.plain(popcount16((flags >> 3) & 7)); err != nil {
			return err
		}
		for axis, angleBit := range [3]int{0, 12, 1} {
			origin := &entity.tracks[axis]
			if err := walker.axis(origin, fieldEntityOrigin, axis, walker.coordSize, flags&(1<<(9+axis)) != 0, origin.velocity); err != nil {
				return err
			}
			if err := walker.axis(&entity.tracks[3+axis], fieldEntityAngle, axis, walker.angleSize, flags&(1<<angleBit) != 0, 0); err != nil {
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
		if _, _, err := walker.predicted(fieldSoundOrigin, int(sound), walker.coordSize, tracks[axis].last); err != nil {
			return err
		}
	}
	return nil
}

// tempEntity is FORMAT.md 7.3: a beam from a player, then a point from the last.
func (walker *walker) tempEntity() error {
	effect, err := walker.byte(fieldEffect, 0)
	if err != nil {
		return err
	}
	if effect > maxTempEntityEffect {
		return corrupt("unsupported field")
	}
	if effect == 2 || effect == 12 {
		if err := walker.plain(1); err != nil {
			return err
		}
	}
	if effect == 5 || effect == 6 || effect == 9 {
		number, err := walker.word(fieldChannel, 2, 2)
		if err != nil {
			return err
		}
		for axis := range walker.point {
			prediction := uint32(0)
			if 1 <= number && number <= 32 {
				prediction = walker.players[number-1].tracks[axis].last
			}
			if walker.point[axis], _, err = walker.predicted(fieldTempOrigin, 0, walker.coordSize, prediction); err != nil {
				return err
			}
		}
	}
	for axis := range walker.point {
		if walker.point[axis], _, err = walker.predicted(fieldTempOrigin, int(effect)+1, walker.coordSize, walker.point[axis]); err != nil {
			return err
		}
	}
	return nil
}

// entityUpdates is FORMAT.md 7.5.
func (walker *walker) entityUpdates() error {
	updates := walker.updates
	if updates == nil {
		return corrupt("command")
	}
	if err := walker.axis(&updates.time, fieldUpdateTime, 0, 4, true, updates.time.velocity); err != nil {
		return err
	}
	lastSlot := updateCount
	lastHigh := byte(0)
	for {
		follower := &updates.follower[lastSlot]
		low, err := walker.delta(fieldGap, int(*follower), byte(lastSlot))
		if err != nil {
			return err
		}
		*follower = low - byte(lastSlot)
		context := boolInt(low < byte(lastSlot)) + 2*boolInt(low == 0)
		high, err := walker.delta(fieldUpdateIndex, context, lastHigh)
		if err != nil {
			return err
		}
		head := uint16(low) | uint16(high)<<8
		if head == 0 {
			return nil
		}
		lastHigh = high &^ ((updateHeadIsRemoval | updateHeadIsLong) >> 8)
		number := int(head & updateHeadNumber)
		if head&updateHeadIsLong != 0 {
			extra, err := walker.byte(fieldUpdateExtra, 0)
			if err != nil {
				return err
			}
			number |= int(extra) << 14
		}
		lastSlot = number % updateCount
		if head&updateHeadIsRemoval != 0 {
			continue
		}
		if err := walker.update(&updates.slots[lastSlot], number); err != nil {
			return err
		}
	}
}

func (walker *walker) update(update *update, number int) error {
	var err error
	fields := uint32(0)
	for index := range update.fields {
		isChained := index == 0 || fields&(1<<(8*index-1)) != 0
		if !isChained {
			break
		}
		if update.fields[index], err = walker.byte(fieldUpdateFields, 256*index+int(update.fields[index])); err != nil {
			return err
		}
		fields |= uint32(update.fields[index]) << (8 * index)
	}
	if fields&updateFieldUnsized != 0 {
		return corrupt("unsupported field")
	}
	count := func(field uint32) int { return boolInt(fields&field != 0) }
	indexSize := 1 + count(updateFieldWideIndices)
	if fields&updateFieldFrame != 0 {
		if update.frame, err = walker.delta(fieldFrame, int(update.frame), update.frame); err != nil {
			return err
		}
		if err := walker.plain(indexSize - 1); err != nil {
			return err
		}
	}
	origin, angle := fieldEntityOrigin, fieldEntityAngle
	if 1 <= number && number <= 32 {
		origin, angle = fieldPlayerOrigin, fieldPlayerAngle
	}
	for axis := range 3 {
		track := &update.tracks[axis]
		isSent := fields&updateFieldOrigins[axis] != 0
		if err := walker.axis(track, origin, axis, walker.coordSize, isSent, track.velocity); err != nil {
			return err
		}
	}
	hasPrediction := fields&updateFieldPrediction != 0
	angleSize := walker.angleSize
	if hasPrediction {
		angleSize = 2
	}
	for _, axis := range [3]int{0, 2, 1} {
		isSent := fields&updateFieldAngles[axis] != 0
		if err := walker.axis(&update.tracks[3+axis], angle, axis, angleSize, isSent, 0); err != nil {
			return err
		}
	}
	if err := walker.plain(effectsSize(fields)); err != nil {
		return err
	}
	if hasPrediction {
		if err := walker.prediction(update); err != nil {
			return err
		}
	}
	fixedLen := (count(updateFieldModel)+count(updateFieldSkin))*indexSize +
		bits.OnesCount32(fields&updateFieldOneByte) + 2*count(updateFieldSolid)
	if err := walker.plain(fixedLen); err != nil {
		return err
	}
	if fields&updateFieldDrawFlags != 0 {
		drawFlags, err := walker.byte(fieldUpdateExtra, 1)
		if err != nil {
			return err
		}
		if err := walker.plain(boolInt(hasLight(drawFlags))); err != nil {
			return err
		}
	}
	if fields&updateFieldTag != 0 {
		if err := walker.plain(1); err != nil {
			return err
		}
		tag, err := walker.byte(fieldUpdateExtra, 2)
		if err != nil {
			return err
		}
		if err := walker.plain(1 + boolInt(isLong(tag))); err != nil {
			return err
		}
	}
	if err := walker.plain(10 * count(updateFieldLight)); err != nil {
		return err
	}
	if fields&updateFieldTrail != 0 {
		if err := walker.plain(1); err != nil {
			return err
		}
		trail, err := walker.byte(fieldUpdateExtra, 3)
		if err != nil {
			return err
		}
		hasEmitter := isLong(trail)
		if err := walker.plain(2 * boolInt(hasEmitter)); err != nil {
			return err
		}
	}
	return walker.plain(tailLen(fields, indexSize))
}

func (walker *walker) prediction(update *update) error {
	flags, err := walker.updateByte(update, updateByteFlags)
	if err != nil {
		return err
	}
	for index := range updateByteFlags {
		if flags&(1<<(index/2)) != 0 {
			if _, err := walker.updateByte(update, index); err != nil {
				return err
			}
		}
	}
	if flags&predictionFlagMoveType != 0 {
		if _, err := walker.updateByte(update, updateByteMoveType); err != nil {
			return err
		}
	}
	for axis := range update.speeds {
		track := &update.speeds[axis]
		isSent := flags&predictionFlagSpeeds[axis] != 0
		if err := walker.axis(track, fieldSpeed, axis, 2, isSent, track.velocity); err != nil {
			return err
		}
	}
	if flags&predictionFlagMsec != 0 {
		if _, err := walker.updateByte(update, updateByteMsec); err != nil {
			return err
		}
	}
	if flags&predictionFlagWeaponFrame == 0 {
		return nil
	}
	weaponFrame, err := walker.updateByte(update, updateByteWeaponFrame)
	if err != nil {
		return err
	}
	hasLongFrame := isLong(weaponFrame)
	return walker.plain(boolInt(hasLongFrame))
}

func (walker *walker) updateByte(update *update, index int) (byte, error) {
	var err error
	update.bytes[index], err = walker.byte(fieldUpdateByte, 256*index+int(update.bytes[index]))
	return update.bytes[index], err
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
	context := (axis*16+velocityBitLength(track.velocity))*24 + min(int(bucket(track.residual)), 23)
	value, residual, err := walker.predicted(field, context, size, track.last+uint32(change))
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

// predicted is FORMAT.md 6: the value and its residual.
func (walker *walker) predicted(field field, context, size int, prediction uint32) (uint32, int32, error) {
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
// unread bytes of the payload, FORMAT.md 5.3: the command if its whole layout
// fits in rest and passes its tests, else 255.
func (walker *walker) nextCommand(rest []byte, kind int) byte {
	if len(rest) == 0 {
		return 0
	}
	if kind == 7 {
		if isUsercmd(rest) {
			return 1
		}
		return 255
	}
	commandLen, isWalkable := walker.commandLen(rest)
	if isWalkable && commandLen <= len(rest) {
		return rest[0]
	}
	return 255
}

func isUsercmd(rest []byte) bool {
	if len(rest) < usercmdSize || !bytes.HasPrefix(rest, usercmdHeader) {
		return false
	}
	for offset := 9; offset < 21; offset += 4 {
		if _, isGrid := gridFromFloat32Bits(binary.LittleEndian.Uint32(rest[offset:])); !isGrid {
			return false
		}
	}
	return true
}

// commandLen is the length of the command at the start of rest with its
// body, as the walk reads it; false for an unknown command, a failed test or
// a packet that runs past rest.
func (walker *walker) commandLen(rest []byte) (int, bool) {
	coordSize, angleSize := walker.coordSize, walker.angleSize
	body := rest[1:]
	bodyLen := 0
	switch command := rest[0]; command {
	case svcPlayerInfo:
		if len(body) < 3 {
			return 0, false
		}
		flags := binary.LittleEndian.Uint16(body[1:])
		bodyLen = 4 + bits.OnesCount16(flags&7)*coordSize + bits.OnesCount16(flags&0o70)*2 +
			bits.OnesCount16(flags&playerExtraFlags)
	case svcPacketEntities, 48:
		position := 0
		if command == 48 {
			position = 1
		}
		var isWhole bool
		bodyLen, isWhole = entitiesLen(body, position, coordSize, angleSize)
		if !isWhole {
			return 0, false
		}
	case 6:
		if len(body) < 2 {
			return 0, false
		}
		bodyLen = 3 + bits.OnesCount8(body[1]>>6) + 3*coordSize
	case svcTempEntity:
		if len(body) < 1 || body[0] > maxTempEntityEffect {
			return 0, false
		}
		beamLen := 0
		switch body[0] {
		case 2, 12:
			beamLen = 1
		case 5, 6, 9:
			beamLen = 2 + 3*coordSize
		}
		bodyLen = 1 + beamLen + 3*coordSize
	case svcEntityUpdates:
		if walker.updates == nil {
			return 0, false
		}
		var isWhole bool
		bodyLen, isWhole = updatesLen(body, coordSize, angleSize)
		if !isWhole {
			return 0, false
		}
	default:
		var isKnown bool
		bodyLen, isKnown = fixedBodyLen(command, coordSize)
		if !isKnown {
			return 0, false
		}
	}
	return 1 + bodyLen, true
}

// entitiesLen is FORMAT.md 7.2: the bytes of the updates from position
// through the terminator; false if they run past body.
func entitiesLen(body []byte, position, coordSize, angleSize int) (int, bool) {
	for {
		if position+2 > len(body) {
			return 0, false
		}
		flags := binary.LittleEndian.Uint16(body[position:])
		position += 2
		if flags == 0 {
			return position, true
		}
		flags &^= 511
		if flags&(1<<15) != 0 {
			if position >= len(body) {
				return 0, false
			}
			flags |= uint16(body[position])
			position++
		}
		more := uint16(0)
		if flags&(1<<7) != 0 {
			if position >= len(body) {
				return 0, false
			}
			more = uint16(body[position])
			position++
			if more&(1<<7) != 0 {
				if position >= len(body) {
					return 0, false
				}
				more |= uint16(body[position]) << 8
				position++
			}
		}
		if flags&(1<<2) != 0 {
			position++
		} else if more&(1<<3) != 0 {
			position += 2
		}
		position += bits.OnesCount16(flags&(1<<13|7<<3)) + bits.OnesCount16(flags&(7<<9))*coordSize +
			bits.OnesCount16(flags&(1<<12|3))*angleSize + bits.OnesCount16(more&7) +
			3*boolInt(more&(1<<10) != 0)
	}
}

// updatesLen is FORMAT.md 7.5: the bytes of the time and the records through
// the terminator; false if they run past body.
func updatesLen(body []byte, coordSize, angleSize int) (int, bool) {
	const timeSize = 4
	position := timeSize
	for {
		if position+2 > len(body) {
			return 0, false
		}
		head := binary.LittleEndian.Uint16(body[position:])
		position += 2
		if head == 0 {
			return position, true
		}
		position += boolInt(head&updateHeadIsLong != 0)
		if head&updateHeadIsRemoval != 0 {
			continue
		}
		if position > len(body) {
			return 0, false
		}
		recordLen, isWhole := updateLen(body[position:], coordSize, angleSize)
		if !isWhole {
			return 0, false
		}
		position += recordLen
	}
}

// updateLen is false for a field without a layout or a record whose length
// lies past its end.
func updateLen(record []byte, coordSize, angleSize int) (int, bool) {
	position := 0
	fields := uint32(0)
	for index := range 4 {
		isChained := index == 0 || fields&(1<<(8*index-1)) != 0
		if !isChained {
			break
		}
		if position >= len(record) {
			return 0, false
		}
		fields |= uint32(record[position]) << (8 * index)
		position++
	}
	if fields&updateFieldUnsized != 0 {
		return 0, false
	}
	count := func(field uint32) int { return boolInt(fields&field != 0) }
	indexSize := 1 + count(updateFieldWideIndices)
	hasPrediction := fields&updateFieldPrediction != 0
	if hasPrediction {
		angleSize = 2
	}
	position += count(updateFieldFrame)*indexSize +
		(2*count(updateFieldOriginXY)+count(updateFieldOriginZ))*coordSize +
		(2*count(updateFieldAnglesXZ)+count(updateFieldAngleY))*angleSize + effectsSize(fields)
	if hasPrediction {
		if position > len(record) {
			return 0, false
		}
		blockLen, isWhole := predictionLen(record[position:])
		if !isWhole {
			return 0, false
		}
		position += blockLen
	}
	position += (count(updateFieldModel)+count(updateFieldSkin))*indexSize +
		bits.OnesCount32(fields&updateFieldOneByte) + 2*count(updateFieldSolid)
	if fields&updateFieldDrawFlags != 0 {
		if position >= len(record) {
			return 0, false
		}
		position += 1 + boolInt(hasLight(record[position]))
	}
	if fields&updateFieldTag != 0 {
		if position+1 >= len(record) {
			return 0, false
		}
		position += 3 + boolInt(isLong(record[position+1]))
	}
	position += 10 * count(updateFieldLight)
	if fields&updateFieldTrail != 0 {
		if position+1 >= len(record) {
			return 0, false
		}
		position += 2 + 2*boolInt(isLong(record[position+1]))
	}
	return position + tailLen(fields, indexSize), true
}

func predictionLen(block []byte) (int, bool) {
	if len(block) == 0 {
		return 0, false
	}
	flags := block[0]
	count := func(flag byte) int { return boolInt(flags&flag != 0) }
	blockLen := 1 + 2*bits.OnesCount8(flags&predictionFlagMoves) + count(predictionFlagMoveType) +
		4*count(predictionFlagSpeedXY) + 2*count(predictionFlagSpeedZ) + count(predictionFlagMsec)
	if flags&predictionFlagWeaponFrame == 0 {
		return blockLen, true
	}
	if blockLen >= len(block) {
		return 0, false
	}
	return blockLen + 1 + boolInt(isLong(block[blockLen])), true
}

func effectsSize(fields uint32) int {
	hasEffects := fields&updateFieldEffects != 0
	isWide := fields&updateFieldWideEffects != 0
	switch {
	case hasEffects && isWide:
		return 4
	case isWide:
		return 2
	case hasEffects:
		return 1
	}
	return 0
}

// tailLen is the count of the plain bytes that end a record.
func tailLen(fields uint32, indexSize int) int {
	count := func(field uint32) int { return boolInt(fields&field != 0) }
	return 3*count(updateFieldColorMod) + 5*count(updateFieldGlow) + count(updateFieldFatness) +
		count(updateFieldModel2)*indexSize + 2*count(updateFieldGravity)
}

func hasLight(drawFlags byte) bool {
	return drawFlags&7 >= 6
}

// isLong is whether the top bit of a byte announces one more byte, or an
// emitter after a trail.
func isLong(value byte) bool {
	return value&(1<<7) != 0
}

// fixedBodyLen is the body length of a command of FORMAT.md 5.4 with a body of
// fixed length, all plain bytes but command 3.
func fixedBodyLen(command byte, coordSize int) (int, bool) {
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

// velocityBitLength is the bit length of the magnitude, at most 15.
func velocityBitLength(velocity int32) int {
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
