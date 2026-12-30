# MVDZ file format

An MVDZ file holds one demo losslessly. Each segment stands alone: stored
as is, or coded as one range stream whose models start empty and learn
from the symbols read. Sections 1, 2 and 4 to 8 specify decoding, section
3 the exact file an encoder writes. Test vectors are in `vectors/`.

## 1. Conventions

* `u8`, `u16` and `u32` are unsigned integers of that many bits.
  `i16` and `i32` are signed, two's complement. All multibyte fields
  are little-endian except the range coder's first and last word, which
  are most significant byte first. Text literals are ASCII.
* Offsets and indices start at zero. In layouts `|` concatenates and `*`
  repeats zero or more times. Ranges `a..b` exclude b and run upward.
  Statements run in order; an assignment evaluates its right side first.
* `low(n, x)` is the low n bits of x, unsigned. `signed(n, x)` takes the
  same bits as signed. A difference of n-bit values is taken modulo 2^n,
  then read with `signed` where specified. Evaluate expressions without
  narrowing except at these explicit wraps.
* `bit(x, i)` is bit i, either 0 or 1, bit 0 least significant.
  `popcount` counts set bits. `bit_length(x)` is the bit length of the
  magnitude of x, 0 for zero and 32 for -2147483648.
* Integer division truncates toward zero. A right shift of an unsigned
  value shifts in zeros. In expressions, multiplication and division
  bind before addition and subtraction, then shifts, then bitwise AND,
  then OR. Booleans in arithmetic are 1 for true, 0 for false.
* A size is fixed or the size of the demo, a length is measured in bytes,
  a count in items. A position moves, an offset is from a start.
* CRC-32 is the reflected CRC of gzip, polynomial 0xEDB88320, initial
  and final XOR 0xFFFFFFFF. CRC-32("123456789") = 0xCBF43926.
  SHA-256 is FIPS 180-4.
* The demo is the original bytes, any byte string shorter than 2^61
  bytes (the SHA-256 input limit); the file is the compressed bytes.
  `raw` is one segment of the demo, `coded` its form in the file.
* A frame is a time byte, a type byte and a body whose length follows
  from the type (3.1). Most bodies hold a payload, a sequence of
  commands. A hidden payload has kind 7 (5.2).
* The walk (5 to 7) visits every byte of a coded segment in order. The
  decoder writes what it reads from the range stream; the encoder codes
  the same bytes taken from its source, the segment's demo bytes.
* A suffix is the rest of a payload coded as plain bytes (5.3).

## 2. File layout

```
file    := "MVDZ" | 1 u32 | segment* | trailer
segment := len u32 | raw_len u32 | duration_ms u32 | crc32 u32 | coded[len]
trailer := 0 u32 | crc32 u32 | sha256[32]
```

If the first four bytes, or all of a shorter file, are not `MVDZ`, the
file is not MVDZ. Otherwise a file shorter than eight bytes is corrupt
and another version is unsupported. The next u32 starts a segment if
nonzero, the 40-byte trailer otherwise. Both lengths of a segment obey
`1 <= len <= raw_len <= 262144`. Check bounds before allocating. A file
with no segments decodes to the empty string.

* `len == raw_len` means stored. Copy all `len` bytes.
* `len < raw_len` means `coded := mode u8 | range[len-1]`. Modes 0, 1
  and 2 set `coord_size` to 2, 4 and 4 and `angle_size`, for entity
  angles only, to 1, 1 and 2. Modes 3, 4 and 5 are modes 0, 1 and 2
  with command 86 (7.5). Any other mode is an error. Read one range
  stream (section 4), walk until exactly `raw_len` demo bytes have been
  written (sections 5 to 7), then check the range end.
* Check each segment's CRC-32 over its raw bytes before releasing them.
  Concatenate the raw bytes in file order. Check that the CRC-32 of the
  whole demo equals the trailer's `crc32`, and that EOF follows the
  trailer immediately. No successful end of demo before these checks.

The encoder writes demo time in milliseconds per segment and the 32
digest bytes of SHA-256 of the entire demo in the trailer. Both are
claims and need not be checked. To verify the digest, compare it with
SHA-256 of the decoded demo. The demo's size and duration are the sums
of `raw_len` and `duration_ms` over the segments, read without
decoding. To verify the duration, compare it with the sum of the
durations that the cuts of 3.2 give the decoded demo. Reading the last
40 bytes alone cannot verify a file.

## 3. Encoder

The encoder writes exactly one file for a demo. Start in mode 0. While
bytes remain, inspect the next 262144 demo bytes, or all remaining bytes
if fewer. This window is independent of read sizes.

### 3.1 Frames and mode

By its type modulo 8 a frame's total length is 10 for 2, 10 plus the
u32 at offset 6 for 3, and 6 plus the u32 at offset 2 for 1, 4, 5 and
6. Types 0 and 7 start no frame. A missing byte or a length past the
window means no frame. Compare the u32 with the remaining space before
adding. No other check here.

Only frames of type 1 or 6 (low three bits) with byte 11 at offset 6
can announce a mode. Read a u32 tag at offset 7 within the frame, with
a candidate mode starting at 0. A tag of 28 announces the candidate.
Otherwise read a u32 of flags, update the candidate from the pair as
follows, and read the next tag.

* The four bytes `FTEX` and flag bit 15 set give candidate 2.
* The four bytes `MVD1` and flag bit 0 set raise it to at least 1.
* The four bytes `FTE2` and flag bit 3 set mark entity updates: the
  announced mode is then the candidate plus 3, however often it occurs.
* All other pairs leave the candidate alone. Running past the frame end
  before a tag of 28 means no announcement.

So a bare 28 announces 0, and the highest matching candidate wins. Only
the encoder's current mode persists between segments, also across a
segment stored because coding did not shrink it.

### 3.2 Segments

1. Starting at the window start, take consecutive whole frames. If the
   first announces a mode, use it for this and following segments.
   Stop before any later frame announcing a mode other than the
   current one. Also stop at the first missing or incomplete frame.
2. If frames were taken, they form the segment, and its duration is the
   sum of their time bytes. Walk them with the current mode from fresh
   walk, row and interval state. With the rules of 3.3 a walk over whole
   frames cannot fail. If the mode byte and range bytes together are at
   least `raw_len`, write the segment stored, keeping its duration.
   Otherwise write the mode and range bytes.
3. If no frame was taken, store the bytes before the smallest offset
   above 0 at which eight consecutive whole frames start, all within the
   window, or the whole window if there is none. The search uses only
   the length rules of 3.1. Its duration is zero, the mode is unchanged,
   and announcements in these bytes are ignored. Durations thus count
   only frames of step 2 and can differ from a damaged demo's game time.
4. Advance by the raw length and refill the window. Repeat from step 1.

Decode every segment and compare it with its source bytes before
writing it. A failed walk or comparison, I/O or allocation stops the
encoder with an error; none starts the recovery of step 3. A reader
checks none of the cuts, the mode choice or whether storing was
necessary.

### 3.3 Encoder rules

The encoder walks as the decoder does, with these differences.

* Interval (4.1): at the end append `value` as four bytes, most
  significant first.
* Rows (4.2): a byte present in a row is coded as its hit.
* Residual (4.3): encode the bucket, then the bits of the unsigned
  magnitude (also for -2^31) below its leading one, low chunk first.
* `byte` and `word` (5.1) take the next source bytes, `delta` encodes
  `low(8, source - p)`. The payload length u32 (5.2) has no symbol.
* Commands (5.3) look only at the unread bytes of this payload and
  consume nothing. With none left emit 0. In a hidden payload emit 1
  if the next 29 bytes form a usercmd record (7.4). In another payload
  emit the next byte if 5.4 lists it for the mode and its entire layout
  fits, including the zero head ending 47, 48 and 86, for 23 an effect
  of at most 13 and, for 86, no field bit 18, 30 or 31. Otherwise emit
  255 and the rest of the payload, the candidate byte included, even 0
  or 255. No end symbol follows.
* `predicted` (6) takes v from the source bytes, through `inverse` for
  UserAngle (7.4), and encodes `signed(w, v - prediction)`. For example
  with w = 16, prediction 65535 and v = 1, the residual is 2.

## 4. One adaptive range stream

Every `symbol(field, context)` gives one byte. Field names identify
independent model families. They are never serialized. There are also
uniform bits. All models and coder state are private to the segment.

### 4.1 Interval operations

Start `width = 4294967295`. The decoder takes four bytes, most significant
first, into `value`. The encoder starts with `value = 0` and no emitted bytes.
For a distribution of positive integer frequencies totaling `total`,
give each outcome a half-open interval of slots in the order specified,
starting at 0. Let `unit = floor(width / total)`.

* Decode the outcome whose interval contains `floor(value / unit)`.
  A slot at or above `total` is an error, including on the first operation.
* Encode the requested outcome. Either way, for its first slot `start`
  and frequency `frequency`, do the following.

```
offset = unit * start
decode: value -= offset
encode: value += offset
        if it carries out of 32 bits:
            add 1 to the emitted prefix as a big-endian integer
            value = low(32, value)
width = unit * frequency
while width < 2^24:
    decode: value = (value << 8) | next_byte()
    encode: emit value >> 24
            value = low(32, value << 8)
    width = width << 8
```

After a valid decode step `value < width`, so the shift loses no bits.
The prefix increment propagates through trailing 255 bytes, turning them
to zero. It never carries past the beginning. Keep the segment buffered
until finished. Use a wide sum or an unsigned carry test. Every missing
byte is an error.

`bits(k)` uses `2^k` outcomes 0 through `2^k - 1` in order, frequency 1
each. Here k is at most 16. Zero bits give 0 and change nothing.

**End.** After the walk the decoder requires `value == 0` and all bytes
read.

### 4.2 Rows

Each row starts empty and keeps byte counts in order of first appearance.
For n earlier symbols with d distinct bytes, use these intervals in order.

1. For each distinct byte in insertion order, frequency `2 * count - 1`.
2. One escape, frequency d. The total including escape is `2 * n`.

An empty row escapes without an interval operation. A hit increments
the count and returns the byte. On escape obtain the byte from the next
level, then append it with count 1 to each row that escaped. A byte
already present in such a row is an error. No rescaling, sorting or
exclusions.

`symbol(field, context)` tries the row for that pair, then the one
fallback row of the field, then `bits(8)`. Only levels reached are
updated. Fallback and ordinary rows never share counts.

The walk forms contexts below these counts. A reader may refuse others.
1: Header, EntityFrame, StatIndex, Effect. 3: Length. 4: Mask, Channel,
UpdateIndex, UpdateExtra. 8: Sound. 15: TempOrigin. 256: Player, Gap,
Bits, StatValue, SoundOrigin. 258: More. 384: UpdateTime. 512: Type,
Flags. 1024: User, UpdateFields. 1152: PlayerOrigin, PlayerAngle,
EntityOrigin, EntityAngle, UserAngle, Speed. 2048: Frame. 2560:
UserByte, UpdateByte. 4096: Time, Command. 65536: Plain.

### 4.3 Signed residuals

```
bucket(r) = 2 * bit_length(r) - (r > 0)

residual(field, context):
    symbol = symbol(field, context)
    if symbol == 0: return 0
    if symbol > 64: error
    exponent = (symbol - 1) / 2
    tail = bits(min(exponent, 16))
    if exponent > 16: tail |= bits(exponent - 16) << 16
    if exponent == 31 and (symbol != 64 or tail != 0): error
    magnitude = (1 << exponent) | tail
    return magnitude if symbol is odd else -magnitude
```

## 5. Walk

At each segment start zero all walk state, including every array
element, history and time. Only `coord_size`, `angle_size` and whether
command 86 exists come from `mode`. The decoder writes into a buffer of
exactly `raw_len` bytes. Writing or reserving past its end is an error.

### 5.1 Primitives

* `byte(F, c)` reads `symbol(F, c)`, writes the byte and returns it.
* `delta(F, c, p)` writes and returns `low(8, p + symbol(F, c))`.
* `word(F, c, n)` calls `byte(F, c+i)` for i in `0..n`, returning
  the unsigned little-endian value.
* `plain(n)` repeats the following n times. History includes only plain
  bytes and carries across calls in the segment. This includes every
  suffix and every small field assigned to `plain`.

```
plain_byte = byte(Plain, history)
history = low(16, (history << 8) | plain_byte)
```

### 5.2 Frames

Repeat until the output buffer is full at a frame boundary.

```
last_time = byte(Time, last_type + 256 * (last_time & 15))
last_type = byte(Type, last_type + 256 * (last_time != 0))
time += last_time
kind = last_type & 7
if kind in {0, 7}: error
if kind == 2: plain(8) and end this frame
if kind == 3:
    mask = word(Mask, 0, 4)
    if mask == 0: kind = 7
reserve 4 bytes for payload length
start = output position
payload(kind, last_type >> 3)
write (output position - start) as u32 in the reserved bytes
```

The time byte is added once per frame, including kind 2.

### 5.3 Payloads

There is one `first` entry per kind, including hidden kind 7. The entry
left by the last payload of the same kind is used throughout the current
payload. `previous` is 0 or a command of 5.4, so it stays below 64.

```
payload(kind, target):
    saved = first[kind]
    previous = 0
    loop:
        command = symbol(Command, (kind * 8 + saved) * 64 + previous)
        if previous == 0: first[kind] = command & 7
        if command == 0: return
        if command == 255:
            len = 0
            for i in 0..3: len |= symbol(Length, i) << (8 * i)
            if len == 0: error
            plain(len)
            return
        previous = command
        if kind == 7:
            if command != 1: error
            usercmd()
        else:
            write command as one byte
            body(command, target)
```

The decoder never needs to know what a suffix contains. The encoder
chooses commands by 3.3.

### 5.4 Ordinary command bodies

Only these command symbols are allowed besides 0 and 255.

| command | body |
|---|---|
| 1, 27, 28, 34, 35 | empty |
| 3 | `index = byte(StatIndex, 0)` then `stats[target][index] = delta(StatValue, index, stats[target][index])` |
| 6 | sound, 7.3 |
| 14, 36 | `plain(3)` |
| 19 | `plain(2 + 3 * coord_size)` |
| 23 | temp entity, 7.3 |
| 24, 32, 44 | `plain(1)` |
| 37, 38 | `plain(5)` |
| 39, 53 | `plain(2)` |
| 42 | player, 7.1 |
| 47 | packet entities, 7.2 |
| 48 | `last_header = delta(Header, 0, last_header)` then packet entities, 7.2 |
| 86 | entity updates, 7.5; allowed in modes 3 to 5 only |

`stats` has 32 targets and 256 indices. `last_header` is shared by
all commands 48. A command layout is a coding rule. It need not agree
with an extension of the game protocol.

## 6. Numeric fields

`predicted(F, c, size, prediction)` reads one residual (4.3) with field
F and context c. Its bit count w is `8 * size`, except that UserAngle
always uses w = 16. Require `signed(w, residual) == residual`. Return
`v = low(w, prediction + residual)` and the signed residual. Write v
in `size` bytes except for UserAngle, which writes `grid(v)` in four
bytes (7.4). A four-byte coordinate is its unsigned bit pattern.

A track holds `last` (unsigned), `velocity` and `residual` (signed).
Each player, entity and usercmd player has separate tracks per field
and axis. Use the same step for all of them. Parameters include a
track by reference, the axis i in `0..3` and a predicted change.

```
axis(track, F, i, size, is_sent, change):
    if not is_sent:
        track.velocity = track.residual = 0
        return
    context = (16*i + min(bit_length(track.velocity), 15)) * 24
              + min(bucket(track.residual), 23)
    prediction = track.last + change
    v, r = predicted(F, context, size, prediction)
    w = 16 if F == UserAngle else 8 * size
    track.velocity = signed(w, v - track.last)
    track.last = v
    track.residual = r
```

## 7. Layouts

All state named below is segment state unless local to the routine.
Array entries selected for updates are references. A `predicted` call
used as a scalar below returns just v.

### 7.1 Player

`players[256]` holds two flag bytes, frame, age, time, interval and
six tracks per entry. `last_player` is shared by all players.

```
last_player = byte(Player, last_player)
p = players[last_player]
for i in 0..2: p.flags[i] = byte(Flags, 256*i + p.flags[i])
flags = p.flags[0] | (p.flags[1] << 8)
frame = delta(Frame, p.frame + 256*p.age, p.frame)
p.age = min(7, p.age+1) if frame == p.frame else 0
p.frame = frame
interval = min(time - p.time, 32767)
for j in 0..6:
    track = p.tracks[j]
    F, size = (PlayerOrigin, coord_size) if j < 3 else (PlayerAngle, 2)
    change = track.velocity
    if size == 2 and p.interval != 0:
        change = (change * interval) / p.interval
    axis(track, F, j % 3, size, bit(flags, j), change)
p.time = time
p.interval = interval
plain(popcount(flags & 0x0CC0))        // model, skin, effects, weapon frame
```

Every player update records the frame time and the clamped interval,
even when it is zero. A zero interval disables scaling on the next
update. Player times are relative to the segment. Only two-byte fields
scale, so that the product fits signed 32 bits.

### 7.2 Packet entities

`entities[512]` holds a frame and six tracks per number. Two more
histories are `follower[513]` for the gap after a number, including
the packet start, and `bits_history[256]` indexed by low byte.

```
last_number = 512
loop:
    low_byte = delta(Gap, follower[last_number], low(8, last_number))
    follower[last_number] = low(8, low_byte - last_number)
    high = byte(Bits, bits_history[low_byte])
    head = low_byte | (high << 8)
    if head == 0: return
    number = head & 511
    last_number = number
    bits_history[low_byte] = high
    flags = head & 0xFE00
    if bit(flags, 15): flags |= byte(More, high)
    more = 0
    if bit(flags, 7):
        more = byte(More, 256)
        if bit(more, 7): more |= byte(More, 257) << 8
    if bit(flags, 2): plain(1)
    else if bit(more, 3): plain(2)
    e = entities[number]
    if bit(flags, 13): e.frame = delta(EntityFrame, 0, e.frame)
    plain(popcount((flags >> 3) & 7))
    for i in 0..3:
        t = e.tracks[i]
        axis(t, EntityOrigin, i, coord_size, bit(flags, 9+i), t.velocity)
        axis(e.tracks[3+i], EntityAngle, i, angle_size, bit(flags, [0,12,1][i]), 0)
    plain(popcount(more & 7) + 3 * bit(more, 10))
```

The zero head word is written too. The gap update includes this last
word, the bits history update excludes it. Extension bits never change
the nine-bit history index. Testing the extension bytes is
unconditional on the mode.

### 7.3 Sound and temp entity

For a sound, use the most recent origin on each axis. These reads
never advance an origin track.

```
channel = word(Channel, 0, 2)
plain(popcount(channel >> 14))
sound = byte(Sound, channel & 7)
number = (channel >> 3) & 1023
if 1 <= number <= 32: origin = players[number-1]
else: origin = entities[number & 511]
for i in 0..3: predicted(SoundOrigin, sound, coord_size, origin.tracks[i].last)
```

For temp entities one `point[3]` persists between commands. A beam
codes its start relative to a player, then its end relative to its start.

```
effect = byte(Effect, 0)
if effect > 13: error
if effect in {2,12}: plain(1)
if effect in {5,6,9}:
    number = word(Channel, 2, 2)
    for i in 0..3:
        pred = players[number-1].tracks[i].last if 1 <= number <= 32 else 0
        point[i] = predicted(TempOrigin, 0, coord_size, pred)
for i in 0..3:
    point[i] = predicted(TempOrigin, effect+1, coord_size, point[i])
```

### 7.4 Usercmd

A usercmd record is 29 bytes. The first six are `17 00 00 00 01 00` in
hex (length 23 and type 1). The three u32 words at offsets 9, 13 and 17
each equal `grid(g)` for some g in `0..65536`. This check is exact,
including for zero. Negative zero and NaNs fail.

`grid(g)` is the IEEE binary32 bit pattern of the exact rational
`signed(16, g) * 45 / 8192`, positive zero for g = 0: `grid(1)` is
`0x3BB40000`. The integer definitions below give the same mapping.

```
grid(g):
    n = signed(16, g)
    if n == 0: return 0
    m = abs(n) * 45
    w = bit_length(m)
    return ((n < 0) << 31) | ((w + 113) << 23) | ((m << (24-w)) & 0x7FFFFF)

inverse(angle_bits):
    shift = 137 - ((angle_bits >> 23) & 255)
    if shift < 0: fail
    m = 0 if shift >= 32 else ((angle_bits & 0x7FFFFF) | 0x800000) >> shift
    g = low(16, -(m / 45) if bit(angle_bits, 31) else m / 45)
    if grid(g) != angle_bits: fail
    return g
```

`users[256]` holds ten bytes and three angle tracks per player.
The ten bytes are drop, msec, the six move bytes in wire order, buttons
and impulse. The angle triplet sits between msec and the moves.

```
usercmd():
    write 23 as u32 and 1 as u16
    number = byte(User, last_user)
    last_user = low(10, (last_user << 5) | (number & 31))
    user = users[number]
    for j in 0..10:
        if j == 2:
            for i in 0..3:
                t = user.angles[i]
                axis(t, UserAngle, i, 4, true, t.velocity)
        user.fields[j] = byte(UserByte, 256*j + user.fields[j])
```

### 7.5 Entity updates

`updates[2048]` holds four field bytes, a frame, ten bytes, six tracks
and three speed tracks per slot. The ten bytes are two per move, the
prediction flags, move type, msec and weapon frame.
`update_follower[2049]` is the gap history of 7.2 for slots, including
the message start, and `update_time` one track. A record with bit 15
of its head set is a removal and has no body. `Gap` rows are those of
7.2.

```
axis(update_time, UpdateTime, 0, 4, true, update_time.velocity)
last_slot = 2048
last_high = 0
loop:
    low_byte = delta(Gap, update_follower[last_slot], low(8, last_slot))
    update_follower[last_slot] = low(8, low_byte - last_slot)
    context = (low_byte < low(8, last_slot)) + 2 * (low_byte == 0)
    high = delta(UpdateIndex, context, last_high)
    head = low_byte | (high << 8)
    if head == 0: return
    last_high = high & 63
    number = head & 16383
    if bit(head, 14): number |= byte(UpdateExtra, 0) << 14
    last_slot = number & 2047
    if bit(head, 15): continue
    u = updates[last_slot]
    fields = 0
    for i in 0..4:
        if i > 0 and not bit(fields, 8*i - 1): break
        u.fields[i] = byte(UpdateFields, 256*i + u.fields[i])
        fields |= u.fields[i] << (8*i)
    if bit(fields, 18) or bit(fields, 30) or bit(fields, 31): error
    wide = bit(fields, 9)
    if bit(fields, 0):
        u.frame = delta(Frame, u.frame, u.frame)
        plain(wide)
    is_player = 1 <= number <= 32
    for i in 0..3:
        t = u.tracks[i]
        F = PlayerOrigin if is_player else EntityOrigin
        axis(t, F, i, coord_size, bit(fields, 1 + (i == 2)), t.velocity)
    size = 2 if bit(fields, 6) else angle_size
    for i in [0, 2, 1]:
        F = PlayerAngle if is_player else EntityAngle
        axis(u.tracks[3+i], F, i, size, bit(fields, 3 + (i == 1)), 0)
    plain([0, 1, 2, 4][bit(fields, 5) + 2 * bit(fields, 29)])
    if bit(fields, 6): prediction(u)
    plain((1 + wide) * (bit(fields, 10) + bit(fields, 11))
          + popcount(fields & 0x35000) + 2 * bit(fields, 13))
    if bit(fields, 19) and (byte(UpdateExtra, 1) & 7) >= 6: plain(1)
    if bit(fields, 20):
        plain(1)
        plain(1 + bit(byte(UpdateExtra, 2), 7))
    plain(10 * bit(fields, 21))
    if bit(fields, 22):
        plain(1)
        plain(2 * bit(byte(UpdateExtra, 3), 7))
    plain(3 * bit(fields, 24) + 5 * bit(fields, 25) + bit(fields, 26)
          + (1 + wide) * bit(fields, 27) + 2 * bit(fields, 28))

update_byte(u, k):
    u.bytes[k] = byte(UpdateByte, 256*k + u.bytes[k])
    return u.bytes[k]

prediction(u):
    flags = update_byte(u, 6)
    for k in 0..6:
        if bit(flags, k / 2): update_byte(u, k)
    if bit(flags, 3): update_byte(u, 7)
    for i in 0..3:
        t = u.speeds[i]
        axis(t, Speed, i, 2, bit(flags, 4 + (i == 2)), t.velocity)
    if bit(flags, 6): update_byte(u, 8)
    if bit(flags, 7): plain(bit(update_byte(u, 9), 7))
```

The zero head word is written too. Field bytes that are not read keep
their value. Slots are shared by numbers that differ by a multiple of
2048. Fields 1 and 2 are the origin, 3 and 4 the angles, 6 the
prediction block; 18, 30 and 31 have no layout.

## 8. Limits and errors

A decoder refuses any violation of sections 2 and 4 to 7, with the
categories of section 2: not MVDZ, unsupported version, or corrupt. Keep
I/O and memory errors distinct. A streaming reader may have returned a
verified prefix when it reports failure.

* Use checked output spans. A reader needs at most one coded and one raw
  buffer per active segment besides bounded models and walk state. The
  models are the 92,848 context rows of 4.2 and 34 fallback rows. The
  file imposes no segment count allocation.
* Every completed frame, ordinary command, hidden record or entity
  iteration advances the output. The only other command symbols end
  the payload. There are at most `raw_len` byte symbols per valid segment.
  The four reserved length bytes pay for either an end or a suffix marker
  and three length symbols. Each byte can make at most one insertion in
  each of two rows, so a segment holds at most `2 * raw_len` row
  entries; this counts entries, not the slots of a store that relocates
  growing rows. A row has at most 256 entries. Its total is at most
  twice the raw length, below the normalized range. Stop immediately
  on a failed read or write, including a failed loop step.
* The format bounds output and decode time only per segment, by
  `raw_len`: small segments can expand a file thousands of times and
  decode slowly. Decoding untrusted files needs its own limits.
* Form high bits and shifts in unsigned types. Use the signed value
  only for differences, products and division where specified. Handle
  -2^31 without signed negation. A time sum within a segment fits i32
  since a frame is at least six bytes.
* CRC-32s detect damage. They do not authenticate the file. The
  duration and the trailer SHA-256 are claims a reader may verify
  (section 2); an archive must not trust those of a file it has not
  verified. The decoded bytes can still contain
  untrusted game commands and control bytes.
* Match the manifest size and SHA-256 for each valid vector. Refuse all
  vectors marked as errors, regardless of the diagnostic text. Files
  named `*.normal.*` are exact encoder output.
