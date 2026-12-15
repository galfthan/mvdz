# MVDZ file format

An MVDZ file holds one demo, losslessly. Any byte string can be a demo.
Each segment stands alone. A segment smaller in coded form is a single
range stream. The walk reads it in demo order. Its models start empty and
learn from the symbols read. A stored segment holds the demo bytes as is.

Sections 1 to 7 specify decoding. Section 3 and the encoder rules throughout
also specify the exact file to write. Test vectors are in `vectors/`.

## 1. Conventions

* `u8`, `u16`, `u32`, `u64` are unsigned integers of that many bits.
  `i16` and `i32` are signed, two's complement. All multibyte fields
  are little-endian except the range coder's final word.
* `low(n, x)` is the low n bits of x, unsigned. `signed(n, x)` takes the
  same bits as signed. Wrap addition and subtraction before these operations.
  `bit(x, i)` is bit i, either 0 or 1, bit 0 least significant.
  `popcount` counts set bits. `width(x)` is the bit length of the
  magnitude of x, 0 for zero and 32 for -2147483648.
* Division truncates toward zero. A right shift of an unsigned value
  shifts in zeros. Ranges `a..b` exclude b. In expressions, multiplication
  and division bind before addition and subtraction, then shifts, then
  bitwise AND, then OR. Booleans in arithmetic are 1 for true, 0 for false.
* A demo is the original bytes, a file is the compressed bytes. `raw` is
  one segment of the demo, `coded` its representation in the file.
  A size is fixed or the size of the demo, a length is measured in bytes,
  a count in items. A position moves, an offset is from a start.
* CRC-32 is the reflected CRC of gzip, polynomial 0xEDB88320, initial
  and final XOR 0xFFFFFFFF. CRC-32("123456789") = 0xCBF43926.
  SHA-256 is FIPS 180-4.

## 2. File layout

```
file    := "MVDZ" | 1 u32 | segment* | trailer
segment := len u32 | raw_len u32 | duration_ms u32 | crc32 u32 | coded[len]
trailer := 0 u32 | size u64 | duration_ms u64 | sha256[32]
```

Read the first eight bytes and require both magic and version. The next
u32 starts a segment if nonzero, the 52-byte trailer otherwise. Both
lengths of a segment obey `1 <= len <= raw_len <= 262144`. Check bounds
before allocating. A file with no segments decodes to the empty string.

* `len == raw_len` means stored. Copy all `len` bytes.
* `len < raw_len` means `coded := mode u8 | range[len-1]`.
  Use the widths below. Any other mode is an error. Read one range
  stream (section 4), walk until exactly `raw_len` demo bytes have
  been written (sections 5 to 7), then check the range end.
* Check each segment's CRC-32 over its raw bytes before releasing them.
  Concatenate the raw bytes in file order. Check that their total length
  equals `size` and EOF follows the trailer immediately. No successful
  end of demo before these checks.

| mode | coord size | entity angle size |
|---|---:|---:|
| 0 | 2 | 1 |
| 1 | 4 | 1 |
| 2 | 4 | 2 |

The encoder writes demo time in milliseconds per segment, their sum in
the trailer, and the 32 digest bytes of SHA-256 of the entire demo.
Duration and SHA-256 are claims and need not be checked. Reading the
last 52 bytes alone cannot verify a file.

## 3. Canonical encoding and cuts

Start in mode 0. While bytes remain, inspect the next 262144 demo bytes
or all remaining bytes if fewer. The window is independent of read sizes.

### 3.1 Frames and mode

A frame starts with time and type, one byte each. According to the type
modulo 8 its total length is

| type & 7 | length |
|---|---|
| 2 | 10 |
| 3 | 10 plus the u32 at offset 6 |
| 1, 4, 5, 6 | 6 plus the u32 at offset 2 |
| 0, 7 | no frame |

A missing byte or a length past the window means no frame. Compare the
u32 with the remaining space before adding. No other check here.

Only frames of type 1 or 6 (low three bits) with byte 11 at offset 6
can announce a mode. Read a sequence starting at offset 7 within the
frame. Start a candidate mode at 0. Read a u32. If it is 28, the frame
announces the candidate. Otherwise read a u32 of flags and repeat,
updating the candidate on the way as follows.

* First word ASCII `FTEX` and flag bit 15 set gives candidate 2.
* First word ASCII `MVD1` and flag bit 0 set raises it to at least 1.
* All other pairs leave the candidate alone. Running short before
  reaching 28 means no announcement.

### 3.2 Segments

1. Starting at the window start, take consecutive whole frames. If the
   first announces a mode, use it for this and following segments.
   Stop before any later frame announcing a mode other than the
   current one. Also stop at the first missing or incomplete frame.
2. Walk the frames taken with the current mode. If the walk fails in a
   frame after the first, keep only the frames before it and walk them
   again. The frames kept form the segment. Its duration is the sum of
   their time bytes.
3. If no frame was taken, or the walk fails in the first frame, store
   bytes up to the first positive offset in the window starting eight
   consecutive whole frames, or the whole window if none. Duration is
   zero, mode as in step 1. The search uses only the length rules of
   3.1, including for the eighth frame.
4. Advance by the raw length and refill the window. Repeat from step 1.

The encoder follows the decoder, taking the symbols to encode from
the source, using the differences specified below. A walk fails in a
frame that it would overrun, that fails a layout rule, or whose payload
does not end at its source length. Store a segment if the mode byte and
range bytes together are at least `raw_len`. Otherwise write the mode
and range bytes. Every segment is decoded
and compared with its input before being written. A disagreement is
an encoder error. An I/O or resource error is a failure, never EOF.

The reader does not check the cuts, mode selection or whether storage
was necessary. Segment lengths and mode determine decoding completely.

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

The prefix increment propagates through trailing 255 bytes, turning them
to zero. It never carries past the beginning. Keep the segment buffered
until finished. Use a wide sum or an unsigned carry test. Only the encoder
addition needs a carry. Every missing byte is an error.

`bits(k)` uses `2^k` outcomes 0 through `2^k - 1` in order, frequency 1
each. Here k is at most 16. Zero bits give 0 and change nothing.

**End.** After the walk the encoder appends `value` as four bytes, most
significant first. The decoder requires `value == 0` and all bytes read.

### 4.2 Rows

Each row starts empty and keeps byte counts in order of first appearance.
For n earlier symbols with d distinct bytes, use these intervals in order.

1. For each distinct byte in insertion order, frequency `2 * count - 1`.
2. One escape, frequency d. The total including escape is `2 * n`.

An empty row escapes without an interval operation. A hit increments
the count and returns the byte. On escape obtain the byte from the next
level, reject a byte already present in the escaping row, then append it
there with count 1. No rescaling, sorting or exclusions.

`symbol(field, context)` tries the row for that pair, then a fallback row
for the field, then `bits(8)`. Only levels reached are updated. The
Plain field has a separate fallback row per preceding plain byte (5.1).
Fallback and ordinary rows never share counts.

The walk forms contexts below these counts. A reader may refuse others.

| count | fields |
|---:|---|
| 1 | Header, EntityFrame, StatIndex, Kind |
| 3 | Length |
| 4 | Mask, Channel |
| 8 | Sound |
| 15 | TempOrigin |
| 258 | More |
| 256 | Player, Gap, Bits, StatValue, SoundOrigin |
| 512 | Type, Flags |
| 1024 | User |
| 1152 | PlayerOrigin, PlayerAngle, EntityOrigin, EntityAngle, UserAngle |
| 2048 | Frame |
| 2560 | UserByte |
| 4096 | Time, Command |
| 65536 | Plain |

### 4.3 Signed residuals

```
bucket(r) = 0 if r == 0 else 2 * width(r) - 1 + (r < 0)

residual(field, context):
    symbol = symbol(field, context)
    if symbol == 0: return 0
    if symbol > 64: error
    count = (symbol - 1) / 2
    tail = bits(min(count, 16))
    if count > 16: tail |= bits(count - 16) << 16
    if count == 31 and (symbol != 64 or tail != 0): error
    magnitude = (1 << count) | tail
    return magnitude if symbol is odd else -magnitude
```

Encode the bucket followed by the magnitude bits below its leading one,
low chunk first as above. Use unsigned magnitude, including for -2^31.
A residual outside the signed range of its field is an error.

## 5. Walk

At each segment start zero all state, including every array element,
history and time. Only the two widths come from `mode`. The decoder
writes into a buffer of exactly `raw_len` bytes. Writing or reserving
past its end is an error. The encoder reads those same bytes in order.

### 5.1 Primitives

* `byte(F, c)` reads `symbol(F, c)`, writes the byte and returns it.
* `delta(F, c, p)` writes and returns `low(8, p + symbol(F, c))`.
  Encode `low(8, source - p)`.
* `word(F, c, n)` calls `byte(F, c+i)` for i in `0..n`, returning
  the unsigned little-endian value.
* `plain(n)` repeats the following n times. History includes only plain
  bytes and carries across calls in the segment. This includes every
  opaque suffix and every small field assigned to `plain`.

```
context = low(16, history)
value = byte(Plain, context)      // fallback row indexed by low(8, history)
history = low(16, (history << 8) | value)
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

The encoder reads the source u32 as the exact length of this payload.
There is no range symbol for that length.

### 5.3 Payloads

There is one `first` entry per kind, including hidden kind 7. The
previous payload's entry is used throughout the current payload.
`previous` is 0 or a command of 5.4, so it stays below 64.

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

The encoder chooses the next command as follows.

1. At the exact payload end choose 0.
2. For kind 7 choose 1 only when the next 29 bytes in this payload
   form a usercmd record as defined in 7.4.
3. For any other kind choose the next byte when listed in 5.4, unless
   its body has a fixed length and ends past the payload end, or it is
   23 and the byte after it is above 13.
4. Otherwise choose 255. Encode the entire remaining payload, starting
   at that byte, as its three-byte length and plain bytes. This includes
   source commands 0 and 255. No end symbol follows this suffix.

A command with a known layout runs as specified. In particular a short
body for a known command fails the walk in that frame (3.2).
The decoder never needs to know what a suffix contains.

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

`stats` has 32 targets and 256 indices. `last_header` is shared by
all commands 48. A command layout is a coding rule. It need not agree
with an extension of the game protocol.

## 6. Numeric fields

`value(F, c, size, prediction)` reads one residual (4.3) with field F
and context c. Its width w is `8 * size` bits, except that UserAngle
always uses w = 16. Require `signed(w, residual) == residual`. Return
`v = low(w, prediction + residual)` and the signed residual. Write v
in `size` bytes except for UserAngle, which writes `grid(v)` in four
bytes (7.4). A four-byte coordinate is its unsigned bit pattern.

The encoder obtains v from the source bytes, using the inverse of
`grid` for UserAngle. Encode `signed(w, v - prediction)`. For example
with w = 16, prediction 65535 and v = 1, the residual is 2.

A track holds `last` (unsigned), `velocity` and `residual` (signed).
Each player, entity and usercmd player has separate tracks per field
and axis. Use the same step for all of them. Parameters include a
track by reference, the axis i in `0..3` and a predicted change.

```
axis(track, F, i, size, is_sent, change):
    if not is_sent:
        track.velocity = track.residual = 0
        return
    context = (16*i + min(width(track.velocity), 15)) * 24
              + min(bucket(track.residual), 23)
    prediction = low(32, track.last + change)
    v, r = value(F, context, size, prediction)
    w = 16 if F == UserAngle else 8 * size
    track.velocity = signed(w, v - track.last)
    track.last = v
    track.residual = r
```

## 7. Layouts

All state named below is segment state unless local to the routine.
Array entries selected for updates are references. A `value` call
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

Timestamps advance on every record. Player times are relative to the
segment. Only two-byte fields scale, so that the product fits signed
32 bits.

### 7.2 Packet entities

`entities[512]` holds a frame and six tracks per number. Two more
histories are `follower[513]` for the gap after a number, including
the packet start, and `bits_history[256]` indexed by low byte.

```
previous = 512
loop:
    low_byte = delta(Gap, follower[previous], low(8, previous))
    follower[previous] = low(8, low_byte - previous)
    high = byte(Bits, bits_history[low_byte])
    word = low_byte | (high << 8)
    if word == 0: return
    number = word & 511
    previous = number
    bits_history[low_byte] = high
    bits = word & 0xFE00
    if bit(bits, 15): bits |= byte(More, high)
    more = 0
    if bit(bits, 7):
        more = byte(More, 256)
        if bit(more, 7): more |= byte(More, 257) << 8
    if bit(bits, 2): plain(1)
    else if bit(more, 3): plain(2)
    e = entities[number]
    if bit(bits, 13): e.frame = delta(EntityFrame, 0, e.frame)
    plain(popcount((bits >> 3) & 7))
    for i in 0..3:
        t = e.tracks[i]
        axis(t, EntityOrigin, i, coord_size, bit(bits, 9+i), t.velocity)
        axis(e.tracks[3+i], EntityAngle, i, angle_size, bit(bits, [0,12,1][i]), 0)
    plain(popcount(more & 7) + 3 * bit(more, 10))
```

The zero word is written too. The gap update includes this last word,
the bits history update excludes it. Extension bits never change the
nine-bit history index. Testing the extension bytes is unconditional
on the mode.

### 7.3 Sound and temp entity

For a sound, use the most recent origin on each axis. These reads
never advance an origin track.

```
channel = word(Channel, 0, 2)
plain(popcount(channel >> 14))
sound = byte(Sound, channel & 7)
number = (channel >> 3) & 1023
if 1 <= number <= 32: source = players[number-1]
else: source = entities[number & 511]
for i in 0..3: value(SoundOrigin, sound, coord_size, source.tracks[i].last)
```

For temp entities one `point[3]` persists between commands. A beam
codes its start relative to a player, then its end relative to its start.

```
kind = byte(Kind, 0)
if kind > 13: error
if kind in {2,12}: plain(1)
if kind in {5,6,9}:
    number = word(Channel, 2, 2)
    for i in 0..3:
        pred = players[number-1].tracks[i].last if 1 <= number <= 32 else 0
        point[i] = value(TempOrigin, 0, coord_size, pred)
for i in 0..3:
    point[i] = value(TempOrigin, kind+1, coord_size, point[i])
```

### 7.4 Usercmd

The source record is 29 bytes. The first six must be `17 00 00 00 01 00`
in hex (length 23 and type 1). The three u32 words at offsets 9, 13
and 17 must each equal `grid(g)` for some g in `0..65536`. This check is
exact, including for zero. Negative zero and NaNs fail.

`grid(g)` is the IEEE binary32 bit pattern of `signed(16, g) * 45 / 8192`.
All values are exact. Here are integer definitions in both directions.

```
grid(g):
    n = signed(16, g)
    if n == 0: return 0
    m = abs(n) * 45
    w = width(m)
    return ((n < 0) << 31) | ((w + 113) << 23) | ((m << (24-w)) & 0x7FFFFF)

inverse(bits):
    shift = 137 - ((bits >> 23) & 255)
    if shift < 0: fail
    m = 0 if shift >= 32 else ((bits & 0x7FFFFF) | 0x800000) >> shift
    g = low(16, -(m / 45) if bit(bits, 31) else m / 45)
    if grid(g) != bits: fail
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

## 8. Limits and errors

A reader refuses any violation. A missing magic means not MVDZ, a
complete other version means unsupported version. Any other malformed
file is corrupt. Keep I/O and memory errors distinct. A streaming reader
may have returned a verified prefix when it reports failure.

* Use checked output spans. Never allocate from the trailer size. Add
  raw lengths without overflow in 64 bits. A reader needs at most one
  coded and one raw buffer per active segment besides bounded models
  and walk state. The models are the 87,720 context rows of 4.2 and
  283 fallback rows. The file imposes no segment count allocation.
* Every completed frame, ordinary command, hidden record or entity
  iteration advances the output. The only other command symbols end
  the payload. There are at most `raw_len` byte symbols per valid segment.
  The four reserved length bytes pay for either an end or a suffix marker
  and three length symbols. Each byte can make at most one insertion in
  each of two rows, so a segment holds at most `2 * raw_len` row
  entries. A row has at most 256 entries. Its total is at most
  twice the raw length, below the normalized range. Stop immediately
  on a failed read or write, including a failed loop step.
* Form high bits and shifts in unsigned types. Use the signed value
  only for differences, products and division where specified. Handle
  -2^31 without signed negation. A time sum within a segment fits i32
  since a frame is at least six bytes. The encoder refuses size or
  duration totals beyond u64.
* Segment CRCs detect damage. They do not authenticate the file. Compute a
  trusted digest over the reconstructed demo if needed. The decoded
  bytes can still contain untrusted game commands and control bytes.
* Match the manifest size and SHA-256 for each valid vector. Refuse all
  vectors marked as errors, regardless of the diagnostic text.
