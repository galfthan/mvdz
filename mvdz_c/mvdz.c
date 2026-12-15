/* Unity build: the modules in dependency order. Only the names of mvdz.h are exported. */
#include "mvdz.h"

#include <stdbool.h>
#include <stdlib.h>
#include <string.h>

#include "error.c"
#include "fields.c"
#include "math.c"
#include "format.c"
#include "crc32.c"
#include "sha256.c"
#include "range.c"
#include "walker.c"
#include "segment.c"
#include "protocol.c"
#include "decode.c"
#include "encode.c"
