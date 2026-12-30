/* Encoder and decoder for MVDZ files: losslessly compressed QuakeWorld MVD demos (FORMAT.md). */
#ifndef MVDZ_H
#define MVDZ_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Error categories, FORMAT.md 8. */
typedef enum mvdz_error_kind {
    MVDZ_OK,
    MVDZ_CORRUPT,
    MVDZ_INTERNAL,
    MVDZ_IO,
    MVDZ_MEMORY_LIMIT,
    MVDZ_NOT_MVDZ,
    MVDZ_STOPPED,
    MVDZ_UNSUPPORTED_VERSION
} mvdz_error_kind;

/* message is a static string: the rule that was broken; NULL for MVDZ_OK. */
typedef struct mvdz_error {
    mvdz_error_kind kind;
    const char *message;
} mvdz_error;

/* Supplies the input in order, the demo to encode or the file to decode: puts up to len bytes
 * in buffer and returns the count, 0 only at the end, negative on a read error (MVDZ_IO, as is
 * a count above len). Short counts are read again. */
typedef ptrdiff_t (*mvdz_read)(void *context, uint8_t *buffer, size_t len);

/* Receives the output in order, a segment at a time: the file when encoding, the demo when
 * decoding (at most 256 KiB a call, 16 bytes more when encoding). segment is valid during the
 * call. Returning false stops: the error is MVDZ_STOPPED. */
typedef bool (*mvdz_write)(void *context, const uint8_t *segment, size_t segment_len);

/* Decodes an MVDZ file from read to the demo it holds, passed to write. Neither the
 * file nor the demo is held. A segment is written after its CRC-32 is checked; the
 * whole-demo checks come after the last segment, so an error can follow segments
 * already written. The segment size bounds the memory. */
mvdz_error mvdz_decode(mvdz_read read, void *read_context, mvdz_write write, void *write_context);

/* Encodes the demo from read to an MVDZ file passed to write, in one pass on one thread. Any
 * bytes are accepted. The file depends on the demo only, not on the read sizes. Every segment
 * is decoded and compared before it is written (MVDZ_INTERNAL). Memory is a few segments and
 * the models, about 4 MiB. */
mvdz_error mvdz_encode(mvdz_read read, void *read_context, mvdz_write write, void *write_context);

#ifdef __cplusplus
}
#endif

#endif
