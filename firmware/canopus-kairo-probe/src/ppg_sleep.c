#include "ppg_internal.h"

/* Canopus sleep virtual nodes. The wire format is documented in
 * docs/reference/canopus-sleep-topics.md; keep offsets and validation in
 * sync with crates/kairo-core/src/sleep.rs. */

#define SLEEP_STAGE_CAPACITY 1800u
#define SLEEP_STAGE_SLOT_MS UINT64_C(30000)
#define SLEEP_STAGE_POLL_MS 1000u
#define SLEEP_STAGE_BACKFILL_BATCH 16u
#define SLEEP_FINAL_POLL_MS 2000u
#define SLEEP_FINAL_MAX_SESSIONS 8u
#define SLEEP_FINAL_SESSION_SIZE 1488u
#define SLEEP_FINAL_FILE_MAX \
    (1u + SLEEP_FINAL_MAX_SESSIONS * SLEEP_FINAL_SESSION_SIZE)
#define SLEEP_FINAL_QUEUE_RECORDS 128u
#define SLEEP_UNIX_MIN_MS UINT64_C(1577836800000)
#define SLEEP_UNIX_MAX_MS UINT64_C(4102444800000)
#define SLEEP_UNIX_MIN_S UINT64_C(1577836800)
#define SLEEP_UNIX_MAX_S UINT64_C(4102444800)

#define SLEEP_ALGO_SLP_GLOBAL UINT32_C(0x2010b920)
#define SLEEP_SLPA_ALGO_PTR_OFFSET 0x28u
#define SLEEP_SLPA_STATE_OFFSET 0x97eu
#define SLEEP_SLPA_STGA_PTR_OFFSET 0xe40u
#define SLEEP_STGA_ENABLED_OFFSET 0x26u
#define SLEEP_STGA_START_OFFSET 0x60u
#define SLEEP_STGA_STAGES_OFFSET 0x70u
#define SLEEP_STGA_COUNT_OFFSET 0x77au

#define SLEEP_RECORD_VERSION 1u
#define SLEEP_STAGE_KIND_STAGE 1u
#define SLEEP_STAGE_KIND_END 2u
#define SLEEP_STAGE_FLAG_BACKFILL 1u
#define SLEEP_FINAL_KIND_BEGIN 1u
#define SLEEP_FINAL_KIND_INTERVAL 2u
#define SLEEP_FINAL_KIND_COMMIT 3u
#define SLEEP_NO_STAGE 0xffu

#define SLEEP_FINAL_DIRECTORY "/data/fitness/view/sleep"
#define SLEEP_FINAL_SUFFIX "_stage_for_ui"
#define SLEEP_FINAL_KV_VALUE_LEN 44u

struct sleep_record_queue {
    uint8_t records[SLEEP_FINAL_QUEUE_RECORDS][PPG_SLEEP_RECORD_SIZE];
    uint8_t capacity;
    uint8_t head;
    uint8_t count;
};

struct sleep_stage_state {
    struct sleep_record_queue queue;
    uint8_t current[SLEEP_STAGE_CAPACITY];
    uint8_t emitted[SLEEP_STAGE_CAPACITY];
    uint64_t session_id;
    uint64_t current_start_ms;
    uint64_t emitted_start_ms;
    uint16_t current_count;
    uint16_t emitted_count;
    uint32_t sequence;
    uint32_t last_poll_ms;
    uint16_t backfill_next;
    uint8_t active;
    uint8_t emitted_valid;
    uint8_t backfill_active;
    uint8_t need_sync;
    uint8_t poll_pending;
    uint8_t invalid_streak;
    uint8_t resubscribe;
};

struct sleep_final_source {
    uint32_t date;
    uint32_t digest;
    uint32_t revision;
    uint32_t emitted_digest;
    uint64_t session_id;
    uint8_t index;
    uint8_t used;
    uint8_t emitted_valid;
};

struct sleep_final_state {
    struct sleep_record_queue queue;
    struct sleep_final_source sources[SLEEP_FINAL_MAX_SESSIONS];
    uint32_t sequence;
    uint32_t last_poll_ms;
    uint32_t scan_date;
    uint16_t scan_sessions;
    uint16_t scan_index;
    uint8_t scan_continue;
    uint8_t need_sync;
};

static struct sleep_stage_state s_stage;
static struct sleep_final_state s_final;
static uint8_t s_final_file[SLEEP_FINAL_FILE_MAX];

static uint8_t sleep_read_u8(uint32_t address)
{
    return *(volatile const uint8_t *)(uintptr_t)address;
}

static uint16_t sleep_read_u16(uint32_t address)
{
    return (uint16_t)((uint16_t)sleep_read_u8(address) |
                      ((uint16_t)sleep_read_u8(address + 1u) << 8u));
}

static uint32_t sleep_read_u32(uint32_t address)
{
    return *(volatile const uint32_t *)(uintptr_t)address;
}

static uint64_t sleep_read_u64(uint32_t address)
{
    uint64_t low = sleep_read_u32(address);
    uint64_t high = sleep_read_u32(address + 4u);
    return low | (high << 32u);
}

static int sleep_pointer_plausible(uint32_t address)
{
    return (address & 3u) == 0u &&
           address >= UINT32_C(0x20000000) &&
           address < UINT32_C(0xf0000000);
}

static int sleep_read_chain(uint32_t *slp_out, uint32_t *stg_out)
{
    uint32_t algo = sleep_read_u32(SLEEP_ALGO_SLP_GLOBAL);
    uint32_t slp;
    uint32_t stg;
    uint32_t algo_again;
    uint32_t slp_again;
    if (!sleep_pointer_plausible(algo)) return 0;
    slp = sleep_read_u32(algo + SLEEP_SLPA_ALGO_PTR_OFFSET);
    if (!sleep_pointer_plausible(slp)) return 0;
    stg = sleep_read_u32(slp + SLEEP_SLPA_STGA_PTR_OFFSET);
    if (!sleep_pointer_plausible(stg)) return 0;
    algo_again = sleep_read_u32(SLEEP_ALGO_SLP_GLOBAL);
    slp_again = sleep_read_u32(algo + SLEEP_SLPA_ALGO_PTR_OFFSET);
    if (algo_again != algo || slp_again != slp ||
        sleep_read_u32(slp + SLEEP_SLPA_STGA_PTR_OFFSET) != stg) {
        return 0;
    }
    *slp_out = slp;
    *stg_out = stg;
    return 1;
}

/* The Supervisor realtime_ms currently extends the monotonic clock. The stock
 * firmware clock_gettime(CLOCK_REALTIME=0) is the same source used by the
 * sleep algorithms, so use it for the wire's UTC milliseconds. */
static int sleep_wall_time_ms(uint64_t *out)
{
    stock_timespec_t ts;
    uint64_t seconds;
    if (!out || canopus_fw_clock_gettime(0u, &ts) != 0) return 0;
    if (ts.tv_sec < (int64_t)SLEEP_UNIX_MIN_S ||
        ts.tv_sec > (int64_t)SLEEP_UNIX_MAX_S ||
        ts.tv_nsec < 0 || ts.tv_nsec >= 1000000000) {
        return 0;
    }
    seconds = (uint64_t)ts.tv_sec;
    *out = seconds * 1000u + (uint64_t)ts.tv_nsec / 1000000u;
    return 1;
}

static uint64_t sleep_mix64(uint64_t value)
{
    value ^= value >> 30u;
    value *= UINT64_C(0xbf58476d1ce4e5b9);
    value ^= value >> 27u;
    value *= UINT64_C(0x94d049bb133111eb);
    value ^= value >> 31u;
    return value;
}

static uint32_t sleep_queue_push(struct sleep_record_queue *queue,
                                 const uint8_t record[PPG_SLEEP_RECORD_SIZE])
{
    uint32_t slot;
    if (!queue || queue->capacity == 0u ||
        queue->count >= queue->capacity) {
        return 0u;
    }
    slot = ((uint32_t)queue->head + queue->count) % queue->capacity;
    ppg_copy_bytes(queue->records[slot], record, PPG_SLEEP_RECORD_SIZE);
    queue->count++;
    return 1u;
}

static uint32_t sleep_queue_take(struct sleep_record_queue *queue,
                                 uint8_t *out,
                                 uint32_t capacity)
{
    uint32_t available;
    uint32_t wanted;
    uint32_t copied = 0u;
    if (!queue || !out || queue->capacity == 0u) return 0u;
    available = (uint32_t)queue->count * PPG_SLEEP_RECORD_SIZE;
    wanted = capacity - capacity % PPG_SLEEP_RECORD_SIZE;
    if (wanted > available) wanted = available;
    while (copied < wanted) {
        ppg_copy_bytes(out + copied, queue->records[queue->head],
                       PPG_SLEEP_RECORD_SIZE);
        queue->head = (uint8_t)((queue->head + 1u) %
                                queue->capacity);
        queue->count--;
        copied += PPG_SLEEP_RECORD_SIZE;
    }
    return copied;
}

static void sleep_queue_reset(struct sleep_record_queue *queue,
                              uint32_t capacity)
{
    if (!queue) return;
    queue->capacity = (uint8_t)capacity;
    queue->head = 0u;
    queue->count = 0u;
}

static void sleep_encode_stage(uint8_t record[PPG_SLEEP_RECORD_SIZE],
                               uint8_t kind,
                               uint8_t stage,
                               uint8_t flags,
                               uint32_t sequence,
                               uint64_t session_id,
                               uint16_t slot_index,
                               uint64_t slot_start_ms,
                               uint64_t observed_ms)
{
    uint32_t i;
    for (i = 0u; i < PPG_SLEEP_RECORD_SIZE; i++) record[i] = 0u;
    record[0] = SLEEP_RECORD_VERSION;
    record[1] = kind;
    record[2] = stage;
    record[3] = flags;
    ppg_put_u32(record + 4u, sequence);
    ppg_put_u64(record + 8u, session_id);
    ppg_put_u16(record + 16u, slot_index);
    ppg_put_u64(record + 24u, slot_start_ms);
    ppg_put_u64(record + 32u, observed_ms);
}

static int sleep_stage_session_is_valid(uint64_t start_ms, uint16_t count)
{
    uint64_t end_ms;
    if (count == 0u || count > SLEEP_STAGE_CAPACITY ||
        start_ms < SLEEP_UNIX_MIN_MS || start_ms >= SLEEP_UNIX_MAX_MS) {
        return 0;
    }
    end_ms = start_ms + (uint64_t)count * SLEEP_STAGE_SLOT_MS;
    return end_ms <= SLEEP_UNIX_MAX_MS;
}

enum sleep_snapshot_result {
    SLEEP_SNAPSHOT_UNAVAILABLE = 0,
    SLEEP_SNAPSHOT_INACTIVE = 1,
    SLEEP_SNAPSHOT_VALID = 2,
};

static int sleep_stage_take_snapshot(struct sleep_stage_state *state)
{
    uint32_t attempt;
    for (attempt = 0u; attempt < 3u; attempt++) {
        uint32_t slp;
        uint32_t stg;
        uint32_t slp_again;
        uint32_t stg_again;
        uint64_t start_ms;
        uint64_t start_again;
        uint16_t count;
        uint16_t count_again;
        uint8_t slp_state;
        uint8_t enabled;
        uint16_t i;
        int stable = 1;
        if (!sleep_read_chain(&slp, &stg)) continue;
        slp_state = sleep_read_u8(slp + SLEEP_SLPA_STATE_OFFSET);
        enabled = sleep_read_u8(stg + SLEEP_STGA_ENABLED_OFFSET);
        if (slp_state == 1u || enabled != 1u) {
            if (!sleep_read_chain(&slp_again, &stg_again) ||
                slp_again != slp || stg_again != stg ||
                sleep_read_u8(slp + SLEEP_SLPA_STATE_OFFSET) != slp_state ||
                sleep_read_u8(stg + SLEEP_STGA_ENABLED_OFFSET) != enabled) {
                continue;
            }
            return SLEEP_SNAPSHOT_INACTIVE;
        }
        start_ms = sleep_read_u64(stg + SLEEP_STGA_START_OFFSET);
        start_again = sleep_read_u64(stg + SLEEP_STGA_START_OFFSET);
        count = sleep_read_u16(stg + SLEEP_STGA_COUNT_OFFSET);
        count_again = sleep_read_u16(stg + SLEEP_STGA_COUNT_OFFSET);
        if (start_ms != start_again || count != count_again ||
            !sleep_stage_session_is_valid(start_ms, count)) {
            continue;
        }
        for (i = 0u; i < count; i++) {
            uint8_t stage = sleep_read_u8(
                stg + SLEEP_STGA_STAGES_OFFSET + (uint32_t)i);
            if (stage > 3u) {
                stable = 0;
                break;
            }
            state->current[i] = stage;
        }
        if (!stable) continue;
        if (!sleep_read_chain(&slp_again, &stg_again) ||
            slp_again != slp || stg_again != stg ||
            sleep_read_u8(slp + SLEEP_SLPA_STATE_OFFSET) == 1u ||
            sleep_read_u8(stg + SLEEP_STGA_ENABLED_OFFSET) != 1u ||
            sleep_read_u64(stg + SLEEP_STGA_START_OFFSET) != start_ms ||
            sleep_read_u16(stg + SLEEP_STGA_COUNT_OFFSET) != count) {
            continue;
        }
        for (i = 0u; i < count; i++) {
            if (state->current[i] != sleep_read_u8(
                    stg + SLEEP_STGA_STAGES_OFFSET + (uint32_t)i)) {
                stable = 0;
                break;
            }
        }
        if (!stable) continue;
        state->current_start_ms = start_ms;
        state->current_count = count;
        return SLEEP_SNAPSHOT_VALID;
    }
    return SLEEP_SNAPSHOT_UNAVAILABLE;
}

static void sleep_stage_start_session(struct sleep_stage_state *state,
                                      uint64_t observed_ms)
{
    uint64_t seed = state->current_start_ms ^
                    sleep_mix64((observed_ms << 32u) ^
                                UINT64_C(0xc5a0ca9e5eef1a70));
    state->session_id = seed ? seed : 1u;
    state->active = 1u;
    state->emitted_valid = 0u;
    state->invalid_streak = 0u;
}

static void sleep_stage_finish_emission(struct sleep_stage_state *state)
{
    uint16_t i;
    for (i = 0u; i < state->current_count; i++) {
        state->emitted[i] = state->current[i];
    }
    state->emitted_count = state->current_count;
    state->emitted_start_ms = state->current_start_ms;
    state->emitted_valid = 1u;
}

static void sleep_stage_fill_backfill(struct sleep_stage_state *state,
                                      uint64_t observed_ms)
{
    uint8_t record[PPG_SLEEP_RECORD_SIZE];
    while (state->backfill_next < state->current_count &&
           state->queue.count < state->queue.capacity) {
        uint16_t index = state->backfill_next++;
        state->sequence++;
        sleep_encode_stage(record, SLEEP_STAGE_KIND_STAGE,
                           state->current[index], SLEEP_STAGE_FLAG_BACKFILL,
                           state->sequence, state->session_id, index,
                           state->current_start_ms +
                               (uint64_t)index * SLEEP_STAGE_SLOT_MS,
                           observed_ms);
        (void)sleep_queue_push(&state->queue, record);
    }
    if (state->backfill_next >= state->current_count) {
        state->backfill_active = 0u;
        sleep_stage_finish_emission(state);
        state->poll_pending = 1u;
    }
}

static int sleep_stage_timeline_continuous(
    const struct sleep_stage_state *state)
{
    uint64_t delta;
    uint32_t delta32;
    uint32_t slots;
    if (!state->emitted_valid || state->session_id == 0u ||
        state->current_count == 0u || state->emitted_count == 0u) {
        return 0;
    }
    if (state->current_start_ms == state->emitted_start_ms) return 1;
    if (state->current_start_ms < state->emitted_start_ms) return 0;
    delta = state->current_start_ms - state->emitted_start_ms;
    if (delta > UINT32_MAX) return 0;
    delta32 = (uint32_t)delta;
    if (delta32 % (uint32_t)SLEEP_STAGE_SLOT_MS != 0u) return 0;
    slots = delta32 / (uint32_t)SLEEP_STAGE_SLOT_MS;
    return slots > 0u && slots < state->emitted_count;
}

static int sleep_stage_begin_sync(struct sleep_stage_state *state,
                                  uint64_t observed_ms)
{
    int snapshot = sleep_stage_take_snapshot(state);
    if (snapshot == SLEEP_SNAPSHOT_UNAVAILABLE) return 0;
    if (snapshot == SLEEP_SNAPSHOT_INACTIVE) {
        state->backfill_active = 0u;
        state->poll_pending = 1u;
        state->resubscribe = 0u;
        return 1;
    }
    if (state->resubscribe) {
        if (!sleep_stage_timeline_continuous(state)) {
            sleep_stage_start_session(state, observed_ms);
        }
        state->resubscribe = 0u;
    } else if (!state->active) {
        sleep_stage_start_session(state, observed_ms);
    } else if (state->emitted_valid &&
               state->current_start_ms != state->emitted_start_ms) {
        sleep_stage_start_session(state, observed_ms);
    }
    state->emitted_valid = 0u;
    state->emitted_count = 0u;
    state->emitted_start_ms = state->current_start_ms;
    state->backfill_active = 1u;
    state->backfill_next = 0u;
    sleep_stage_fill_backfill(state, observed_ms);
    return 1;
}

static int sleep_stage_rolling_slots(const struct sleep_stage_state *state,
                                     uint32_t *slots_out)
{
    uint64_t delta;
    uint32_t delta32;
    uint32_t slots;
    if (!state->emitted_valid || state->emitted_count == 0u ||
        state->current_start_ms <= state->emitted_start_ms) {
        return 0;
    }
    delta = state->current_start_ms - state->emitted_start_ms;
    if (delta > UINT32_MAX) return 0;
    delta32 = (uint32_t)delta;
    if (delta32 % (uint32_t)SLEEP_STAGE_SLOT_MS != 0u) return 0;
    slots = delta32 / (uint32_t)SLEEP_STAGE_SLOT_MS;
    if (slots == 0u || slots >= state->emitted_count) return 0;
    if (slots_out) *slots_out = slots;
    return 1;
}

static void sleep_stage_remap_after_roll(struct sleep_stage_state *state,
                                         uint32_t slots)
{
    uint16_t keep = state->emitted_count > slots
                        ? (uint16_t)(state->emitted_count - slots) : 0u;
    uint16_t i;
    if (keep > state->current_count) keep = state->current_count;
    for (i = 0u; i < keep; i++) {
        state->emitted[i] = state->emitted[i + slots];
    }
    for (i = keep; i < state->current_count; i++) {
        state->emitted[i] = SLEEP_NO_STAGE;
    }
    state->emitted_count = keep;
    state->emitted_start_ms = state->current_start_ms;
    state->emitted_valid = 1u;
}

static void sleep_stage_poll(struct sleep_stage_state *state,
                             uint32_t now_ms)
{
    uint8_t record[PPG_SLEEP_RECORD_SIZE];
    uint64_t observed_ms;
    uint16_t i;
    int snapshot = sleep_stage_take_snapshot(state);
    state->last_poll_ms = now_ms;
    state->poll_pending = 0u;
    if (snapshot == SLEEP_SNAPSHOT_UNAVAILABLE) return;
    if (snapshot == SLEEP_SNAPSHOT_INACTIVE) {
        state->invalid_streak++;
        if (state->active && state->invalid_streak >= 2u &&
            sleep_wall_time_ms(&observed_ms)) {
            state->sequence++;
            sleep_encode_stage(record, SLEEP_STAGE_KIND_END,
                               SLEEP_NO_STAGE, 0u, state->sequence,
                               state->session_id, 0u, 0u, observed_ms);
            if (sleep_queue_push(&state->queue, record)) {
                state->active = 0u;
                state->emitted_valid = 0u;
            } else {
                state->invalid_streak = 1u;
            }
        }
        return;
    }
    state->invalid_streak = 0u;
    if (!sleep_wall_time_ms(&observed_ms)) return;
    if (!state->active) {
        sleep_stage_start_session(state, observed_ms);
    } else if (state->current_start_ms != state->emitted_start_ms &&
               state->emitted_valid) {
        uint32_t slots = 0u;
        if (sleep_stage_rolling_slots(state, &slots)) {
            sleep_stage_remap_after_roll(state, slots);
        } else {
            state->sequence++;
            sleep_encode_stage(record, SLEEP_STAGE_KIND_END,
                               SLEEP_NO_STAGE, 0u, state->sequence,
                               state->session_id, 0u, 0u, observed_ms);
            if (!sleep_queue_push(&state->queue, record)) {
                state->poll_pending = 1u;
                return;
            }
            sleep_stage_start_session(state, observed_ms);
        }
    }
    if (!state->emitted_valid) {
        state->emitted_count = 0u;
        state->emitted_start_ms = state->current_start_ms;
        state->emitted_valid = 1u;
    }
    for (i = 0u; i < state->current_count; i++) {
        if (i < state->emitted_count &&
            state->emitted[i] == state->current[i]) {
            continue;
        }
        if (state->queue.count >= state->queue.capacity) {
            state->poll_pending = 1u;
            return;
        }
        state->sequence++;
        sleep_encode_stage(record, SLEEP_STAGE_KIND_STAGE,
                           state->current[i], 0u, state->sequence,
                           state->session_id, i,
                           state->current_start_ms +
                               (uint64_t)i * SLEEP_STAGE_SLOT_MS,
                           observed_ms);
        (void)sleep_queue_push(&state->queue, record);
        state->emitted[i] = state->current[i];
        if (i + 1u > state->emitted_count) state->emitted_count = i + 1u;
    }
    state->emitted_start_ms = state->current_start_ms;
}

static void sleep_final_encode(uint8_t record[PPG_SLEEP_RECORD_SIZE],
                               uint8_t kind,
                               uint8_t stage,
                               uint32_t sequence,
                               uint64_t session_id,
                               uint16_t index_or_count,
                               uint32_t revision,
                               uint64_t start_ms,
                               uint64_t end_ms)
{
    uint32_t i;
    for (i = 0u; i < PPG_SLEEP_RECORD_SIZE; i++) record[i] = 0u;
    record[0] = SLEEP_RECORD_VERSION;
    record[1] = kind;
    record[2] = stage;
    ppg_put_u32(record + 4u, sequence);
    ppg_put_u64(record + 8u, session_id);
    ppg_put_u16(record + 16u, index_or_count);
    ppg_put_u32(record + 20u, revision);
    ppg_put_u64(record + 24u, start_ms);
    ppg_put_u64(record + 32u, end_ms);
}

static uint32_t sleep_final_digest(const uint8_t *session, uint16_t count)
{
    uint32_t hash = UINT32_C(2166136261);
    uint32_t i;
    uint32_t j;
    for (i = 0x5a0u; i < 0x5b8u; i++) {
        hash = (hash ^ session[i]) * UINT32_C(16777619);
    }
    for (i = 0u; i < count; i++) {
        const uint8_t *interval = session + (uint32_t)i * 12u;
        for (j = 0u; j < 12u; j++) {
            if (j >= 1u && j < 4u) continue;
            hash = (hash ^ interval[j]) * UINT32_C(16777619);
        }
    }
    return hash;
}

static int sleep_final_session_valid(const uint8_t *session,
                                     uint16_t *count_out,
                                     uint64_t *start_s_out,
                                     uint64_t *end_s_out)
{
    uint32_t count = ppg_get_u32(session + 0x5a0u);
    uint64_t start_s = ppg_get_u64(session + 0x5a8u);
    uint64_t end_s = ppg_get_u64(session + 0x5b0u);
    uint32_t prev_end = 0u;
    uint32_t i;
    if (session[0x5a7u] != 1u || count == 0u || count > 120u ||
        start_s < SLEEP_UNIX_MIN_S || start_s >= SLEEP_UNIX_MAX_S ||
        end_s <= start_s || end_s > SLEEP_UNIX_MAX_S) {
        return 0;
    }
    for (i = 0u; i < count; i++) {
        const uint8_t *interval = session + i * 12u;
        uint32_t interval_start = ppg_get_u32(interval + 4u);
        uint32_t interval_end = ppg_get_u32(interval + 8u);
        if (interval[0] > 3u ||
            (uint64_t)interval_start < start_s ||
            (uint64_t)interval_end > end_s ||
            interval_end <= interval_start ||
            (i > 0u && interval_start < prev_end)) {
            return 0;
        }
        prev_end = interval_end;
    }
    *count_out = (uint16_t)count;
    *start_s_out = start_s;
    *end_s_out = end_s;
    return 1;
}

static int sleep_final_latest_date(const struct canopus_context_v1 *ctx,
                                   uint32_t *date_out)
{
    void *dir;
    uint32_t newest = 0u;
    if (!ctx || !ctx->fs || !ctx->fs->opendir || !ctx->fs->readdir ||
        !ctx->fs->closedir) {
        return 0;
    }
    dir = ctx->fs->opendir(ctx, SLEEP_FINAL_DIRECTORY);
    if (!dir) return 0;
    for (;;) {
        struct canopus_fs_dirent entry;
        uint32_t i;
        uint32_t date = 0u;
        int32_t rc = ctx->fs->readdir(ctx, dir, &entry);
        int ok = 1;
        if (rc != 0) break;
        if (entry.is_dir || ppg_strlen(entry.name) != 21u) continue;
        for (i = 0u; i < 8u; i++) {
            if (entry.name[i] < '0' || entry.name[i] > '9') {
                ok = 0;
                break;
            }
            date = date * 10u + (uint32_t)(entry.name[i] - '0');
        }
        if (!ok || !ppg_streq(entry.name + 8u, SLEEP_FINAL_SUFFIX)) continue;
        if (date > newest) newest = date;
    }
    (void)ctx->fs->closedir(ctx, dir);
    if (newest == 0u) return 0;
    *date_out = newest;
    return 1;
}

static uint32_t sleep_final_file_hash(const uint8_t *data, uint32_t len)
{
    uint32_t hash = UINT32_C(2166136261);
    uint32_t i;
    for (i = 0u; i < len; i++) {
        hash = (hash ^ data[i]) * UINT32_C(16777619);
    }
    return hash;
}

static int sleep_final_load_latest_once(const struct canopus_context_v1 *ctx,
                                        uint32_t *date_out,
                                        uint32_t *sessions_out,
                                        uint32_t *hash_out)
{
    uint32_t date;
    char path[PPG_PATH_MAX];
    char digits[9];
    uint32_t base;
    uint32_t i;
    int32_t fd;
    int64_t size;
    uint32_t sessions;
    uint32_t wanted;
    uint32_t total = 0u;
    if (!sleep_final_latest_date(ctx, &date)) return 0;
    for (i = 0u; i < 8u; i++) {
        digits[7u - i] = (char)('0' + date % 10u);
        date /= 10u;
    }
    digits[8] = '\0';
    ppg_copy_string(path, sizeof(path), SLEEP_FINAL_DIRECTORY "/");
    base = ppg_strlen(path);
    ppg_copy_string(path + base, sizeof(path) - base, digits);
    base = ppg_strlen(path);
    ppg_copy_string(path + base, sizeof(path) - base, SLEEP_FINAL_SUFFIX);
    if (!ctx->fs->open || !ctx->fs->read || !ctx->fs->close ||
        !ctx->fs->size) {
        return 0;
    }
    fd = ctx->fs->open(ctx, path, CANOPUS_FS_READ);
    if (fd < 0) return 0;
    size = ctx->fs->size(ctx, fd);
    if (size < 1) {
        (void)ctx->fs->close(ctx, fd);
        return 0;
    }
    {
        uint8_t first = 0u;
        uint32_t got = 0u;
        int32_t rc;
        while (got < 1u &&
               (rc = ctx->fs->read(ctx, fd, &first + got, 1u - got)) > 0) {
            got += (uint32_t)rc;
        }
        if (got != 1u || first >= SLEEP_FINAL_MAX_SESSIONS) {
            (void)ctx->fs->close(ctx, fd);
            return 0;
        }
        sessions = (uint32_t)first + 1u;
        wanted = 1u + sessions * SLEEP_FINAL_SESSION_SIZE;
        if (size < (int64_t)wanted) {
            (void)ctx->fs->close(ctx, fd);
            return 0;
        }
        s_final_file[0] = first;
    }
    while (total + 1u < wanted) {
        int32_t rc = ctx->fs->read(ctx, fd, s_final_file + 1u + total,
                                   wanted - 1u - total);
        if (rc <= 0) break;
        total += (uint32_t)rc;
    }
    (void)ctx->fs->close(ctx, fd);
    if (total + 1u != wanted) return 0;
    *date_out = 0u;
    for (i = 0u; i < 8u; i++) {
        *date_out = *date_out * 10u + (uint32_t)(digits[i] - '0');
    }
    *sessions_out = sessions;
    *hash_out = sleep_final_file_hash(s_final_file, wanted);
    return 1;
}

static int sleep_final_load_latest(const struct canopus_context_v1 *ctx,
                                   uint32_t *date_out,
                                   uint32_t *sessions_out)
{
    uint32_t first_date = 0u;
    uint32_t first_sessions = 0u;
    uint32_t first_hash = 0u;
    uint32_t second_date = 0u;
    uint32_t second_sessions = 0u;
    uint32_t second_hash = 0u;
    if (!sleep_final_load_latest_once(ctx, &first_date, &first_sessions,
                                      &first_hash)) {
        return 0;
    }
    if (!sleep_final_load_latest_once(ctx, &second_date, &second_sessions,
                                      &second_hash)) {
        return 0;
    }
    if (first_date != second_date || first_sessions != second_sessions ||
        first_hash != second_hash) {
        return 0;
    }
    *date_out = second_date;
    *sessions_out = second_sessions;
    return 1;
}

static struct sleep_final_source *sleep_final_track(
    uint32_t date, uint8_t index)
{
    uint32_t i;
    struct sleep_final_source *empty = 0;
    struct sleep_final_source *oldest = 0;
    for (i = 0u; i < SLEEP_FINAL_MAX_SESSIONS; i++) {
        struct sleep_final_source *source = &s_final.sources[i];
        if (source->used && source->date == date && source->index == index) {
            return source;
        }
        if (!source->used && !empty) empty = source;
        if (source->used &&
            (!oldest || source->date < oldest->date ||
             (source->date == oldest->date && source->index < oldest->index))) {
            oldest = source;
        }
    }
    if (empty) {
        oldest = empty;
    } else if (!oldest || oldest->date == date) {
        return 0;
    }
    ppg_copy_bytes(oldest, &(struct sleep_final_source){0},
                   sizeof(*oldest));
    oldest->used = 1u;
    oldest->date = date;
    oldest->index = index;
    return oldest;
}

static char sleep_hex_digit(uint32_t value)
{
    return (char)(value < 10u ? ('0' + value) : ('a' + value - 10u));
}

static void sleep_hex8(char *out, uint32_t value)
{
    uint32_t i;
    for (i = 0u; i < 8u; i++) {
        out[7u - i] = sleep_hex_digit(value & 0xfu);
        value >>= 4u;
    }
}

static int sleep_parse_hex8(const char *in, uint32_t *out)
{
    uint32_t value = 0u;
    uint32_t i;
    for (i = 0u; i < 8u; i++) {
        uint32_t digit;
        char ch = in[i];
        if (ch >= '0' && ch <= '9') digit = (uint32_t)(ch - '0');
        else if (ch >= 'a' && ch <= 'f') digit = (uint32_t)(ch - 'a') + 10u;
        else if (ch >= 'A' && ch <= 'F') digit = (uint32_t)(ch - 'A') + 10u;
        else return 0;
        value = (value << 4u) | digit;
    }
    *out = value;
    return 1;
}

static void sleep_dec8(char *out, uint32_t value)
{
    uint32_t i;
    for (i = 0u; i < 8u; i++) {
        out[7u - i] = (char)('0' + value % 10u);
        value /= 10u;
    }
}

static int sleep_parse_dec8(const char *in, uint32_t *out)
{
    uint32_t value = 0u;
    uint32_t i;
    for (i = 0u; i < 8u; i++) {
        if (in[i] < '0' || in[i] > '9') return 0;
        value = value * 10u + (uint32_t)(in[i] - '0');
    }
    *out = value;
    return 1;
}

static void sleep_final_kv_key(uint8_t index, char key[8])
{
    key[0] = 's';
    key[1] = 'l';
    key[2] = 'p';
    key[3] = '_';
    key[4] = 'f';
    key[5] = (char)('0' + index);
    key[6] = '\0';
}

static void sleep_final_kv_load(const struct canopus_context_v1 *ctx,
                                struct sleep_final_source *source)
{
    char key[8];
    char value[48];
    int32_t n;
    uint32_t date;
    uint32_t session_lo;
    uint32_t session_hi;
    uint32_t revision;
    uint32_t digest;
    uint64_t session_id;
    if (!ctx || !ctx->kv || !ctx->kv->get_string || !source) return;
    sleep_final_kv_key(source->index, key);
    n = ctx->kv->get_string(ctx, key, value, sizeof(value) - 1u);
    if (n < (int32_t)SLEEP_FINAL_KV_VALUE_LEN) return;
    value[SLEEP_FINAL_KV_VALUE_LEN] = '\0';
    if (!sleep_parse_dec8(value, &date) || value[8] != ':' ||
        !sleep_parse_hex8(value + 9u, &session_lo) || value[17] != ':' ||
        !sleep_parse_hex8(value + 18u, &session_hi) || value[26] != ':' ||
        !sleep_parse_hex8(value + 27u, &revision) || value[35] != ':' ||
        !sleep_parse_hex8(value + 36u, &digest)) {
        return;
    }
    session_id = (uint64_t)session_lo | ((uint64_t)session_hi << 32u);
    if (date != source->date || session_id != source->session_id ||
        revision == 0u) {
        return;
    }
    source->revision = revision;
    source->digest = digest;
}

static void sleep_final_kv_save(const struct canopus_context_v1 *ctx,
                                const struct sleep_final_source *source)
{
    char key[8];
    char value[SLEEP_FINAL_KV_VALUE_LEN + 1u];
    if (!ctx || !ctx->kv || !ctx->kv->set_string || !source ||
        source->revision == 0u) {
        return;
    }
    sleep_final_kv_key(source->index, key);
    sleep_dec8(value, source->date);
    value[8] = ':';
    sleep_hex8(value + 9u, (uint32_t)source->session_id);
    value[17] = ':';
    sleep_hex8(value + 18u, (uint32_t)(source->session_id >> 32u));
    value[26] = ':';
    sleep_hex8(value + 27u, source->revision);
    value[35] = ':';
    sleep_hex8(value + 36u, source->digest);
    value[SLEEP_FINAL_KV_VALUE_LEN] = '\0';
    (void)ctx->kv->set_string(ctx, key, value);
}

static int sleep_final_enqueue_snapshot(const struct canopus_context_v1 *ctx,
                                        const uint8_t *session,
                                        uint32_t date,
                                        uint8_t index,
                                        uint16_t count,
                                        uint64_t start_s,
                                        uint64_t end_s)
{
    uint8_t record[PPG_SLEEP_RECORD_SIZE];
    uint32_t digest = sleep_final_digest(session, count);
    uint64_t session_id = sleep_mix64(
        ((uint64_t)date << 32u) ^ ((uint64_t)index << 24u) ^ start_s);
    struct sleep_final_source *track = sleep_final_track(date, index);
    uint32_t revision;
    uint16_t i;
    if (!track) return 0;
    if (session_id == 0u) session_id = 1u;
    if (track->session_id != session_id) {
        track->session_id = session_id;
        track->digest = 0u;
        track->revision = 0u;
        track->emitted_digest = 0u;
        track->emitted_valid = 0u;
        sleep_final_kv_load(ctx, track);
    }
    if (track->revision == 0u) {
        track->revision = 1u;
        track->digest = digest;
        sleep_final_kv_save(ctx, track);
    } else if (track->digest != digest) {
        track->digest = digest;
        track->revision++;
        if (track->revision == 0u) track->revision = 1u;
        sleep_final_kv_save(ctx, track);
    }
    if (track->emitted_valid && track->emitted_digest == digest) {
        return 0;
    }
    if (s_final.queue.count != 0u) return 0;
    revision = track->revision;
    s_final.sequence++;
    sleep_final_encode(record, SLEEP_FINAL_KIND_BEGIN, SLEEP_NO_STAGE,
                       s_final.sequence, session_id, count, revision,
                       start_s * 1000u, end_s * 1000u);
    (void)sleep_queue_push(&s_final.queue, record);
    for (i = 0u; i < count; i++) {
        const uint8_t *interval = session + (uint32_t)i * 12u;
        uint64_t interval_start = ppg_get_u32(interval + 4u);
        uint64_t interval_end = ppg_get_u32(interval + 8u);
        s_final.sequence++;
        sleep_final_encode(record, SLEEP_FINAL_KIND_INTERVAL, interval[0],
                           s_final.sequence, session_id, i, revision,
                           interval_start * 1000u, interval_end * 1000u);
        (void)sleep_queue_push(&s_final.queue, record);
    }
    s_final.sequence++;
    sleep_final_encode(record, SLEEP_FINAL_KIND_COMMIT, SLEEP_NO_STAGE,
                       s_final.sequence, session_id, count, revision,
                       start_s * 1000u, end_s * 1000u);
    (void)sleep_queue_push(&s_final.queue, record);
    track->emitted_valid = 1u;
    track->emitted_digest = digest;
    return 1;
}

static void sleep_final_scan_loaded(const struct canopus_context_v1 *ctx,
                                    uint32_t now_ms)
{
    while (s_final.scan_index < s_final.scan_sessions) {
        uint32_t i = s_final.scan_index;
        const uint8_t *session = s_final_file + 1u +
                                 i * SLEEP_FINAL_SESSION_SIZE;
        uint16_t count;
        uint64_t start_s;
        uint64_t end_s;
        if (sleep_final_session_valid(session, &count, &start_s, &end_s) &&
            sleep_final_enqueue_snapshot(ctx, session, s_final.scan_date,
                                         (uint8_t)i, count, start_s, end_s)) {
            s_final.scan_index = (uint16_t)(i + 1u);
            s_final.scan_continue =
                s_final.scan_index < s_final.scan_sessions ? 1u : 0u;
            if (!s_final.scan_continue) {
                s_final.scan_index = 0u;
                s_final.last_poll_ms = now_ms;
            }
            return;
        }
        s_final.scan_index++;
    }
    s_final.scan_continue = 0u;
    s_final.scan_index = 0u;
    s_final.last_poll_ms = now_ms;
}

static void sleep_final_scan(const struct canopus_context_v1 *ctx,
                             uint32_t now_ms)
{
    uint32_t date = 0u;
    uint32_t sessions = 0u;
    s_final.need_sync = 0u;
    if (!sleep_final_load_latest(ctx, &date, &sessions)) {
        s_final.scan_continue = 0u;
        s_final.scan_index = 0u;
        s_final.last_poll_ms = now_ms;
        return;
    }
    s_final.scan_date = date;
    s_final.scan_sessions = (uint16_t)sessions;
    s_final.scan_index = 0u;
    s_final.scan_continue = 1u;
    sleep_final_scan_loaded(ctx, now_ms);
}

uint8_t ppg_sleep_topic_kind(const char *name)
{
    if (!name) return 0u;
    if (ppg_streq(name, "canopus_sleep_stage0")) {
        return PPG_SLEEP_VIRTUAL_STAGE;
    }
    if (ppg_streq(name, "canopus_sleep_summary0")) {
        return PPG_SLEEP_VIRTUAL_SUMMARY;
    }
    return 0u;
}

void ppg_sleep_add_topics(void)
{
    ppg_add_topic("canopus_sleep_stage0", "canopus://sleep/stage",
                  PPG_SLEEP_STAGE_TOPIC_ID);
    ppg_add_topic("canopus_sleep_summary0", "canopus://sleep/summary",
                  PPG_SLEEP_SUMMARY_TOPIC_ID);
}

void ppg_sleep_reset(void)
{
    uint32_t i;
    uint8_t *stage_bytes = (uint8_t *)&s_stage;
    uint8_t *final_bytes = (uint8_t *)&s_final;
    for (i = 0u; i < sizeof(s_stage); i++) stage_bytes[i] = 0u;
    for (i = 0u; i < sizeof(s_final); i++) final_bytes[i] = 0u;
    sleep_queue_reset(&s_stage.queue, SLEEP_STAGE_BACKFILL_BATCH);
    sleep_queue_reset(&s_final.queue, SLEEP_FINAL_QUEUE_RECORDS);
    s_stage.need_sync = 1u;
    s_final.need_sync = 1u;
}

void ppg_sleep_open(const struct canopus_context_v1 *ctx, uint8_t kind)
{
    uint32_t i;
    (void)ctx;
    if (kind == PPG_SLEEP_VIRTUAL_STAGE) {
        sleep_queue_reset(&s_stage.queue, SLEEP_STAGE_BACKFILL_BATCH);
        s_stage.sequence = 0u;
        s_stage.backfill_active = 0u;
        s_stage.backfill_next = 0u;
        s_stage.need_sync = 1u;
        s_stage.poll_pending = 1u;
        s_stage.last_poll_ms = 0u;
        s_stage.invalid_streak = 0u;
        if (s_stage.active && s_stage.session_id != 0u &&
            s_stage.emitted_valid) {
            s_stage.resubscribe = 1u;
        } else {
            s_stage.resubscribe = 0u;
            s_stage.active = 0u;
            s_stage.emitted_valid = 0u;
            s_stage.emitted_count = 0u;
            s_stage.session_id = 0u;
        }
    } else if (kind == PPG_SLEEP_VIRTUAL_SUMMARY) {
        sleep_queue_reset(&s_final.queue, SLEEP_FINAL_QUEUE_RECORDS);
        s_final.need_sync = 1u;
        s_final.last_poll_ms = 0u;
        s_final.scan_continue = 0u;
        s_final.scan_index = 0u;
        s_final.scan_sessions = 0u;
        for (i = 0u; i < SLEEP_FINAL_MAX_SESSIONS; i++) {
            s_final.sources[i].emitted_valid = 0u;
        }
    }
}

int32_t ppg_sleep_read(const struct canopus_context_v1 *ctx,
                       uint8_t kind,
                       uint8_t *out,
                       uint32_t capacity)
{
    uint32_t now_ms;
    uint64_t observed_ms;
    if (!ctx || !ctx->time || !ctx->time->monotonic_ms || !out) return 0;
    now_ms = ctx->time->monotonic_ms(ctx);
    if (kind == PPG_SLEEP_VIRTUAL_STAGE) {
        if (s_stage.queue.count == 0u) {
            if (s_stage.need_sync && sleep_wall_time_ms(&observed_ms)) {
                if (sleep_stage_begin_sync(&s_stage, observed_ms)) {
                    s_stage.need_sync = 0u;
                }
            }
            if (s_stage.queue.count == 0u && s_stage.backfill_active &&
                sleep_wall_time_ms(&observed_ms)) {
                sleep_stage_fill_backfill(&s_stage, observed_ms);
            }
            if (s_stage.queue.count == 0u && !s_stage.backfill_active &&
                (s_stage.poll_pending ||
                 (uint32_t)(now_ms - s_stage.last_poll_ms) >=
                     SLEEP_STAGE_POLL_MS)) {
                sleep_stage_poll(&s_stage, now_ms);
            }
        }
        return (int32_t)sleep_queue_take(&s_stage.queue, out, capacity);
    }
    if (kind == PPG_SLEEP_VIRTUAL_SUMMARY) {
        if (s_final.queue.count == 0u &&
            (s_final.scan_continue || s_final.need_sync ||
             s_final.last_poll_ms == 0u ||
             (uint32_t)(now_ms - s_final.last_poll_ms) >=
                 SLEEP_FINAL_POLL_MS)) {
            if (s_final.scan_continue) {
                sleep_final_scan_loaded(ctx, now_ms);
            } else {
                s_final.need_sync = 0u;
                sleep_final_scan(ctx, now_ms);
            }
        }
        return (int32_t)sleep_queue_take(&s_final.queue, out, capacity);
    }
    return 0;
}
