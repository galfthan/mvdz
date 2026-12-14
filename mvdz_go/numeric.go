package mvdz

// axisTrack is the history of one axis, FORMAT.md 5.2: 16-bit values or the
// f32 bits of float coordinates.
type axisTrack struct {
	last, previous uint32
	residual       int32
}

func (track *axisTrack) context(axis int) uint16 {
	return min(residualBucket(track.residual), 23) | min(residualBucket(track.velocity()), 23)<<5 | uint16(axis)<<10
}

func (track *axisTrack) velocity() int32 {
	return int32(int16(track.last - track.previous))
}

func (track *axisTrack) push(value uint32, residual int32) {
	track.previous = track.last
	track.last = value
	track.residual = residual
}

// hold notes a value left out of its update: it did not change.
func (track *axisTrack) hold() {
	track.push(track.last, 0)
}

func (track *axisTrack) predictLinear() uint32 {
	return track.last + (track.last - track.previous)
}

// predictTimeScaled scales the last velocity by the time deltas when they differ.
func (track *axisTrack) predictTimeScaled(now, before int32) uint16 {
	isUnscaled := now == before || before <= 0 || now < 0
	if isUnscaled {
		return uint16(track.predictLinear())
	}
	return uint16(track.last) + uint16(divRound(track.velocity()*min(now, 32767), min(before, 32767)))
}

type frameTimes struct {
	last, previous uint32
}

// deltas takes time as the last, FORMAT.md 5.2.
func (times *frameTimes) deltas(time uint32) (now, before int32) {
	now = int32(time - times.last)
	before = int32(times.last - times.previous)
	times.previous = times.last
	times.last = time
	return now, before
}

func lastValues(tracks *[3]axisTrack) [3]uint16 {
	return [3]uint16{uint16(tracks[0].last), uint16(tracks[1].last), uint16(tracks[2].last)}
}
