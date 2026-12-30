/* FORMAT.md 2: a segment's coded bytes to its raw_len bytes in raw. */
static mvdz_error decode_segment(uint8_t *raw, uint32_t raw_len, const uint8_t *coded,
                                 uint32_t coded_len, walker *state, range_coder *coder) {
    if (coded_len == raw_len) {
        memcpy(raw, coded, raw_len);
        return ok();
    }
    if (coded_len > raw_len) {
        return corrupt("coded length");
    }
    mode coded_mode;
    if (!mode_from_byte(coded[0], &coded_mode)) {
        return corrupt("segment mode");
    }
    mvdz_error error = range_coder_start(coder, coded + 1, coded_len - 1u);
    if (error.kind == MVDZ_OK) {
        error = walk(state, raw, raw_len, coded_mode, coder);
    }
    if (error.kind == MVDZ_OK) {
        error = range_coder_finish(coder);
    }
    return error;
}
