package mvdz

// Stream ids, FORMAT.md 3.2: the names there with a stream prefix.
const (
	// Structural streams: rANS symbols, decoded by the walker.
	streamTime              = 0
	streamType              = 1
	streamCommand           = 2
	streamPlayerFlags       = 3
	streamPlayerFrame       = 4
	streamPlayerWeaponFrame = 5
	streamEntityBits        = 6
	streamEntityMore        = 7
	streamEntityAngle       = 8
	streamStatIndex         = 9
	streamStatValue         = 10
	streamSoundChannel      = 11
	streamSoundNumber       = 12
	streamTempEntityType    = 13
	streamUsercmd           = 14
	streamLZLiteral         = 15 // literal bytes of the blob tokens

	// Numeric streams: rANS values, decoded by the walk and the blob tokens.
	streamPlayerOrigin      = 16
	streamPlayerAngle       = 17
	streamEntityOrigin      = 18
	streamSoundOrigin       = 19
	streamTempEntityOrigin  = 20
	streamPlayerFloatOrigin = 21
	streamEntityFloatOrigin = 22
	streamUsercmdAngle      = 23
	streamLZLength          = 24 // match lengths of the blob tokens, 0 for a literal
	streamLZDistance        = 25 // match distances of the blob tokens

	// Blob streams: plain bytes from the blob tokens, consumed by the walker.
	streamMask            = 26
	streamPlayerNumber    = 27
	streamPlayerMisc      = 28
	streamEntityHeader    = 29
	streamEntityGap       = 30
	streamEntityModel     = 31
	streamEntityFrame     = 32
	streamEntityMisc      = 33
	streamSoundMisc       = 34
	streamTempEntityMisc  = 35
	streamRaw             = 36
	streamTail            = 37
	streamSet             = 38
	streamHiddenMisc      = 39
	streamSoundFloat      = 40
	streamTempEntityFloat = 41
	streamGeneric         = 42 // the id is 42 plus the command byte

	firstNumericStream = 16
	firstBlobStream    = 26
	streamCount        = 298
)
