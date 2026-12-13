/* axis_track is the history of one axis, FORMAT.md 5.2: 16-bit values or the f32 bits
 * of float coordinates. */
typedef struct axis_track {
    uint32_t last;
    uint32_t previous;
    int32_t residual;
} axis_track;

typedef struct frame_times {
    uint32_t last;
    uint32_t previous;
} frame_times;

static int32_t axis_track_velocity(const axis_track *track) {
    return (int16_t)(track->last - track->previous);
}

static uint32_t axis_track_context(const axis_track *track, uint32_t axis) {
    return min_uint32(residual_bucket(track->residual), 23) |
           min_uint32(residual_bucket(axis_track_velocity(track)), 23) << 5 | axis << 10;
}

static void axis_track_push(axis_track *track, uint32_t value, int32_t residual) {
    track->previous = track->last;
    track->last = value;
    track->residual = residual;
}

/* Notes a value left out of its update: it did not change. */
static void axis_track_hold(axis_track *track) {
    axis_track_push(track, track->last, 0);
}

static uint32_t axis_track_predict_linear(const axis_track *track) {
    return track->last + (track->last - track->previous);
}

/* Scales the last velocity by the time deltas when they differ. */
static uint16_t axis_track_predict_time_scaled(const axis_track *track, int32_t now,
                                               int32_t before) {
    bool is_unscaled = now == before || before <= 0 || now < 0;
    if (is_unscaled) {
        return (uint16_t)axis_track_predict_linear(track);
    }
    int32_t scaled =
        div_round(axis_track_velocity(track) * min_int32(now, 32767), min_int32(before, 32767));
    return (uint16_t)(track->last + (uint32_t)scaled);
}

/* deltas takes time as the last, FORMAT.md 5.2. */
static void deltas(frame_times *times, uint32_t time, int32_t *now, int32_t *before) {
    *now = (int32_t)(time - times->last);
    *before = (int32_t)(times->last - times->previous);
    times->previous = times->last;
    times->last = time;
}

static void last_values(const axis_track *tracks, uint16_t *values) {
    for (uint32_t axis = 0; axis < 3; axis++) {
        values[axis] = (uint16_t)tracks[axis].last;
    }
}
