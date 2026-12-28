#include "ppg_internal.h"

/* Live microphone streaming: native 16 kHz mono PCM16 capture (callback
 * copies raw samples into a lock-free ring) -> timer runs the stock recorder
 * audio algorithm and encodes 40 ms IMA ADPCM frames (640 samples -> 320
 * bytes) -> 352-byte KAU1 frames at 16 kHz over CanopusConnect. No local
 * file is written. */

typedef int32_t (*ppg_audio_cfg_fn)(const void *config);
typedef int32_t (*ppg_audio_open_fn)(const struct ppg_audio_config *config);
typedef int32_t (*ppg_audio_start_fn)(int32_t handle);
typedef int32_t (*ppg_audio_stop_fn)(int32_t handle);
typedef int32_t (*ppg_audio_close_fn)(int32_t handle);
typedef int32_t (*ppg_audio_mode_query_fn)(void);
typedef void (*ppg_audio_feature_fn)(uint32_t feature, int32_t enable);
typedef int32_t (*ppg_audio_alg_init_fn)(void);
typedef int32_t (*ppg_audio_alg_apply_fn)(void *pcm, uint32_t bytes);
typedef void (*ppg_audio_alg_deinit_fn)(void);

struct ppg_audio_alg_config {
    uint8_t vbr;
    uint8_t reserved;
    uint16_t sample_rate;
    uint16_t format;
    uint16_t pad;
    uint32_t param;
};

/* Firmware sound-stream wrappers for xiaomi-band-10-pro-3.101.043
 * (Thumb entry addresses; allowlisted in Canopus.toml). */
static const struct {
    uint32_t cfg;
    uint32_t open;
    uint32_t start;
    uint32_t stop;
    uint32_t close;
    uint32_t mode_query;
    uint32_t feature;
    uint32_t alg_init;
    uint32_t alg_apply;
    uint32_t alg_deinit;
} ppg_audio_fw = {
    UINT32_C(0x0c220a29),
    UINT32_C(0x0c2204a5),
    UINT32_C(0x0c220691),
    UINT32_C(0x0c2206d9),
    UINT32_C(0x0c22063d),
    UINT32_C(0x0c234925),
    UINT32_C(0x0c225f69),
    UINT32_C(0x0c6c7dc9),
    UINT32_C(0x0c6c7fc9),
    UINT32_C(0x0c6c7f51),
};

static int32_t ppg_audio_alg_rc = 0;
static int32_t ppg_audio_alg_init_rc = 0;
static int32_t ppg_audio_alg_apply_rc = 0;
static int32_t ppg_audio_wake_screen_rc = 0;
static uint8_t ppg_audio_alg_initialized = 0u;
static void *ppg_audio_pm_lock = 0;
static uint8_t ppg_audio_pm_locked = 0u;

static const int8_t ppg_adpcm_index_table[16] = {
    -1, -1, -1, -1, 2, 4, 6, 8,
    -1, -1, -1, -1, 2, 4, 6, 8
};

static const int16_t ppg_adpcm_step_table[89] = {
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17,
    19, 21, 23, 25, 28, 31, 34, 37, 41, 45,
    50, 55, 60, 66, 73, 80, 88, 97, 107, 118,
    130, 143, 157, 173, 190, 209, 230, 253, 279, 307,
    337, 371, 408, 449, 494, 544, 598, 658, 724, 796,
    876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066,
    2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358,
    5894, 6484, 7132, 7845, 8630, 9493, 10442, 11487, 12635, 13899,
    15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767
};

static int32_t ppg_audio_clamp_pred(int32_t value)
{
    if (value > 32767) return 32767;
    if (value < -32768) return -32768;
    return value;
}

static uint8_t ppg_adpcm_encode(int16_t sample, int32_t *pred, int32_t *index)
{
    int32_t step = ppg_adpcm_step_table[*index];
    int32_t diff = (int32_t)sample - *pred;
    uint8_t code = 0u;
    int32_t delta;
    if (diff < 0) {
        code = 8u;
        diff = -diff;
    }
    if (diff >= step) {
        code |= 4u;
        diff -= step;
    }
    step >>= 1;
    if (diff >= step) {
        code |= 2u;
        diff -= step;
    }
    step >>= 1;
    if (diff >= step) code |= 1u;

    step = ppg_adpcm_step_table[*index];
    delta = step >> 3;
    if (code & 4u) delta += step;
    if (code & 2u) delta += step >> 1;
    if (code & 1u) delta += step >> 2;
    if (code & 8u) {
        *pred -= delta;
    } else {
        *pred += delta;
    }
    *pred = ppg_audio_clamp_pred(*pred);
    *index += ppg_adpcm_index_table[code];
    if (*index < 0) *index = 0;
    if (*index > 88) *index = 88;
    return code;
}

static void ppg_audio_emit_frame(const int16_t *samples)
{
    uint32_t head = ppg_state.audio_head;
    uint32_t tail = ppg_state.audio_tail;
    uint8_t *packet;
    int32_t pred;
    int32_t index;
    uint32_t i;

    if (head - tail >= PPG_AUDIO_RING_SLOTS) {
        ppg_state.audio_dropped++;
        return;
    }
    packet = ppg_state.audio_ring[head % PPG_AUDIO_RING_SLOTS].data;
    for (i = 0u; i < PPG_AUDIO_HEADER_SIZE; i++) packet[i] = 0u;
    packet[0] = 'K';
    packet[1] = 'A';
    packet[2] = 'U';
    packet[3] = '1';
    packet[4] = 1u;
    packet[5] = (uint8_t)PPG_AUDIO_CODEC_IMA_ADPCM;
    packet[6] = (uint8_t)PPG_AUDIO_FRAME_MS;
    packet[7] = 0u;
    ppg_put_u32(packet + 8, ppg_state.audio_stream_id);
    ppg_put_u32(packet + 12, ppg_state.audio_seq);
    ppg_put_u16(packet + 16, (uint16_t)PPG_AUDIO_SAMPLE_RATE);
    packet[18] = 1u;
    packet[19] = 16u;
    ppg_put_u16(packet + 20, (uint16_t)PPG_AUDIO_FRAME_SAMPLES);
    ppg_put_u16(packet + 22, (uint16_t)PPG_AUDIO_PAYLOAD_SIZE);
    pred = ppg_audio_clamp_pred(ppg_state.audio_pred);
    index = ppg_state.audio_index;
    if (index < 0) index = 0;
    if (index > 88) index = 88;
    ppg_put_u16(packet + 24, (uint16_t)(int16_t)pred);
    packet[26] = (uint8_t)index;
    packet[27] = 0u;
    ppg_put_u16(packet + 28, (uint16_t)PPG_AUDIO_FRAME_SAMPLES);
    ppg_put_u16(packet + 30, 0u);

    for (i = 0u; i < PPG_AUDIO_FRAME_SAMPLES; i += 2u) {
        int16_t first = samples[i];
        int16_t second = samples[i + 1u];
        uint8_t lo = ppg_adpcm_encode(first, &pred, &index);
        uint8_t hi = ppg_adpcm_encode(second, &pred, &index);
        packet[PPG_AUDIO_HEADER_SIZE + i / 2u] = (uint8_t)(lo | (hi << 4));
    }
    ppg_state.audio_pred = pred;
    ppg_state.audio_index = index;
    ppg_state.audio_seq++;
    __sync_synchronize();
    ppg_state.audio_head = head + 1u;
}

/* Invoked from the native audio stream callback (not module task context).
 * Keep this path tiny: publish raw samples into the SPSC PCM ring; all
 * algorithm/framing/ADPCM work runs in the timer. */
static void ppg_audio_capture_cb(const uint8_t *pcm, uint32_t bytes)
{
    uint32_t i;
    uint32_t head;
    uint32_t tail;

    ppg_state.audio_cb_calls++;
    ppg_state.audio_cb_bytes += bytes;
    if (bytes > ppg_state.audio_cb_max_bytes) ppg_state.audio_cb_max_bytes = bytes;
    if (!ppg_state.audio_active || !pcm || (bytes & 1u) != 0u) return;
    head = ppg_state.audio_pcm_head;
    tail = ppg_state.audio_pcm_tail;
    for (i = 0u; i + 1u < bytes; i += 2u) {
        int16_t sample = (int16_t)((uint16_t)pcm[i] |
                                   ((uint16_t)pcm[i + 1u] << 8));
        if (head - tail < PPG_AUDIO_PCM_RING_SAMPLES) {
            ppg_state.audio_pcm_ring[head & PPG_AUDIO_PCM_RING_MASK] = sample;
            head++;
        } else {
            ppg_state.audio_pcm_dropped++;
        }
    }
    __sync_synchronize();
    ppg_state.audio_pcm_head = head;
}

void ppg_audio_reset(void)
{
    uint32_t i;
    ppg_state.audio_handle = -1;
    ppg_state.audio_active = 0u;
    ppg_state.audio_stream_id = 0u;
    ppg_state.audio_seq = 0u;
    ppg_state.audio_packets = 0u;
    ppg_state.audio_bytes = 0u;
    ppg_state.audio_dropped = 0u;
    ppg_state.audio_cb_calls = 0u;
    ppg_state.audio_cb_bytes = 0u;
    ppg_state.audio_cb_max_bytes = 0u;
    ppg_state.audio_tx_busy = 0u;
    ppg_state.audio_pcm_dropped = 0u;
    ppg_state.audio_wake_lock = -1;
    ppg_audio_alg_rc = 0;
    ppg_audio_alg_init_rc = 0;
    ppg_audio_alg_apply_rc = 0;
    ppg_audio_alg_initialized = 0u;
    ppg_audio_wake_screen_rc = 0;
    ppg_audio_pm_locked = 0u;
    ppg_state.audio_pred = 0;
    ppg_state.audio_index = 0;
    ppg_state.audio_pcm_head = 0u;
    ppg_state.audio_pcm_tail = 0u;
    ppg_state.audio_head = 0u;
    ppg_state.audio_tail = 0u;
    for (i = 0u; i < PPG_AUDIO_RING_SLOTS; i++) {
        uint32_t j;
        for (j = 0u; j < PPG_AUDIO_PACKET_SIZE; j++) {
            ppg_state.audio_ring[i].data[j] = 0u;
        }
    }
}

/* Stock PowerManager full-power wakelock (level 26): unlike the Supervisor's
 * level-6 screen lock, this keeps the CPU/audio path powered while the panel
 * is off, matching the stock recorder. The native object is kept for the
 * module lifetime (tag NULL uses PowerManager's own persistent default). */
typedef void *(*ppg_pm_lock_create_fn)(uint32_t level_and_flags, const char *tag);
typedef void (*ppg_pm_lock_op_fn)(void *wakelock);

static void ppg_audio_pm_acquire(void)
{
    ppg_pm_lock_create_fn create_fn;
    ppg_pm_lock_op_fn acquire_fn;
    if (!ppg_audio_pm_lock) {
        create_fn = (ppg_pm_lock_create_fn)(uintptr_t)UINT32_C(0x0ca6e7d5);
        ppg_audio_pm_lock = create_fn(26u, 0);
    }
    if (ppg_audio_pm_lock) {
        acquire_fn = (ppg_pm_lock_op_fn)(uintptr_t)UINT32_C(0x0ca6e9dd);
        acquire_fn(ppg_audio_pm_lock);
        ppg_audio_pm_locked = 1u;
    }
}

static void ppg_audio_pm_release(void)
{
    ppg_pm_lock_op_fn release_fn;
    if (!ppg_audio_pm_lock || !ppg_audio_pm_locked) return;
    release_fn = (ppg_pm_lock_op_fn)(uintptr_t)UINT32_C(0x0ca6ea99);
    release_fn(ppg_audio_pm_lock);
    ppg_audio_pm_locked = 0u;
}

static void ppg_audio_acquire_wake_lock(const struct canopus_context_v1 *ctx)
{
    ppg_state.audio_wake_lock = -1;
    ppg_audio_wake_screen_rc = 0;
    if (ctx && canopus_services_has(ctx, CANOPUS_SVC_DISPLAY, 1u) &&
        ctx->display && ctx->display->acquire_wake_lock) {
        int32_t lock = ctx->display->acquire_wake_lock(ctx, CANOPUS_WAKELOCK_SCREEN);
        if (lock >= 0) ppg_state.audio_wake_lock = lock;
    }
    ppg_audio_pm_acquire();
}

static void ppg_audio_release_wake_lock(const struct canopus_context_v1 *ctx)
{
    if (!ctx) ctx = ppg_state.ctx;
    if (ctx && ppg_state.audio_wake_lock >= 0 && ctx->display &&
        ctx->display->release_wake_lock) {
        (void)ctx->display->release_wake_lock(ctx, ppg_state.audio_wake_lock);
    }
    ppg_state.audio_wake_lock = -1;
}

static void ppg_audio_stock_teardown(void)
{
    if (!ppg_audio_alg_initialized) return;
    ppg_audio_feature_fn feature_fn =
        (ppg_audio_feature_fn)(uintptr_t)ppg_audio_fw.feature;
    ppg_audio_mode_query_fn mode_query_fn =
        (ppg_audio_mode_query_fn)(uintptr_t)ppg_audio_fw.mode_query;
    ppg_audio_alg_deinit_fn alg_deinit_fn =
        (ppg_audio_alg_deinit_fn)(uintptr_t)ppg_audio_fw.alg_deinit;
    feature_fn(1u, 0);
    (void)mode_query_fn();
    alg_deinit_fn();
    ppg_audio_alg_initialized = 0u;
}

void ppg_audio_cleanup(const struct canopus_context_v1 *ctx)
{
    int32_t handle = ppg_state.audio_handle;
    if (handle >= 0) {
        ppg_audio_stop_fn stop_fn = (ppg_audio_stop_fn)(uintptr_t)ppg_audio_fw.stop;
        ppg_audio_close_fn close_fn = (ppg_audio_close_fn)(uintptr_t)ppg_audio_fw.close;
        ppg_state.audio_active = 0u;
        (void)stop_fn(handle);
        (void)close_fn(handle);
    }
    ppg_audio_stock_teardown();
    ppg_audio_pm_release();
    ppg_audio_release_wake_lock(ctx);
    ppg_state.audio_handle = -1;
    ppg_state.audio_active = 0u;
    ppg_state.audio_head = 0u;
    ppg_state.audio_tail = 0u;
    ppg_state.audio_pcm_head = 0u;
    ppg_state.audio_pcm_tail = 0u;
}

void ppg_audio_tick(const struct canopus_context_v1 *ctx)
{
    uint32_t pcm_head;
    uint32_t pcm_tail;
    uint32_t head;
    uint32_t tail;
    uint32_t sent;
    uint32_t produced;

    if (!ppg_state.audio_active) return;
    __sync_synchronize();
    /* Run the stock recorder algorithm and encode queued PCM into KAU
     * packets outside the capture callback. Each 40 ms output frame is
     * 640 raw 16 kHz samples -> two 320-sample algorithm chunks -> 640
     * output samples kept at full 16 kHz (no pair decimation). */
    for (produced = 0u; produced < 2u; produced++) {
        ppg_audio_alg_apply_fn alg_apply_fn =
            (ppg_audio_alg_apply_fn)(uintptr_t)ppg_audio_fw.alg_apply;
        uint32_t chunk;
        uint32_t j;
        pcm_head = ppg_state.audio_pcm_head;
        pcm_tail = ppg_state.audio_pcm_tail;
        if (pcm_head - pcm_tail < PPG_AUDIO_RAW_FRAME_SAMPLES) break;
        head = ppg_state.audio_head;
        tail = ppg_state.audio_tail;
        if (head - tail >= PPG_AUDIO_RING_SLOTS) break;
        for (chunk = 0u;
             chunk < PPG_AUDIO_RAW_FRAME_SAMPLES / PPG_AUDIO_ALG_CHUNK_SAMPLES;
             chunk++) {
            uint32_t base = pcm_tail + chunk * PPG_AUDIO_ALG_CHUNK_SAMPLES;
            for (j = 0u; j < PPG_AUDIO_ALG_CHUNK_SAMPLES; j++) {
                ppg_state.audio_alg_buf[j] =
                    ppg_state.audio_pcm_ring[(base + j) & PPG_AUDIO_PCM_RING_MASK];
            }
            ppg_audio_alg_apply_rc =
                alg_apply_fn(ppg_state.audio_alg_buf,
                             PPG_AUDIO_ALG_CHUNK_SAMPLES * 2u);
            for (j = 0u; j < PPG_AUDIO_ALG_CHUNK_SAMPLES; j++) {
                ppg_state.audio_frame_pcm[chunk * PPG_AUDIO_ALG_CHUNK_SAMPLES + j] =
                    ppg_state.audio_alg_buf[j];
            }
        }
        ppg_audio_emit_frame(ppg_state.audio_frame_pcm);
        ppg_state.audio_pcm_tail = pcm_tail + PPG_AUDIO_RAW_FRAME_SAMPLES;
    }
    if (!ctx || !ctx->connect || !ctx->connect->send) return;
    __sync_synchronize();
    head = ppg_state.audio_head;
    tail = ppg_state.audio_tail;
    if (tail != head && head - tail > PPG_AUDIO_BACKLOG_LIMIT) {
        uint32_t skip = (head - tail) - PPG_AUDIO_BACKLOG_KEEP;
        tail += skip;
        ppg_state.audio_tail = tail;
        ppg_state.audio_dropped += skip;
    }
    for (sent = 0u; sent < 2u && tail != head; sent++) {
        const uint8_t *packet =
            ppg_state.audio_ring[tail % PPG_AUDIO_RING_SLOTS].data;
        int32_t rc = ctx->connect->send(ctx, CANOPUS_CONNECT_BINARY,
                                        packet, PPG_AUDIO_PACKET_SIZE);
        if (rc == CANOPUS_SVC_OK) {
            tail++;
            ppg_state.audio_tail = tail;
            ppg_state.audio_packets++;
            ppg_state.audio_bytes += PPG_AUDIO_PACKET_SIZE;
            continue;
        }
        if (rc == CANOPUS_SVC_ERR_BUSY) {
            ppg_state.audio_tx_busy++;
            return;
        }
        tail++;
        ppg_state.audio_tail = tail;
        ppg_state.audio_dropped++;
    }
}

void ppg_audio_status_fields(struct ppg_text_buf *buf)
{
    ppg_buf_puts(buf, " audio=");
    ppg_buf_puts(buf, ppg_state.audio_active ? "recording" : "idle");
    ppg_buf_puts(buf, " audio_active=");
    ppg_buf_u32(buf, ppg_state.audio_active ? 1u : 0u);
    ppg_buf_puts(buf, " audio_stream_id=");
    ppg_buf_u32(buf, ppg_state.audio_stream_id);
    ppg_buf_puts(buf, " audio_packets=");
    ppg_buf_u32(buf, ppg_state.audio_packets);
    ppg_buf_puts(buf, " audio_bytes=");
    ppg_buf_u32(buf, ppg_state.audio_bytes);
    ppg_buf_puts(buf, " audio_dropped=");
    ppg_buf_u32(buf, ppg_state.audio_dropped);
}

static void ppg_audio_active_clear_and_stop_timer(
    const struct canopus_context_v1 *ctx);

static void ppg_audio_reply_status(const struct canopus_context_v1 *ctx,
                                   const char *prefix)
{
    struct ppg_text_buf buf;
    ppg_buf_init(&buf);
    ppg_buf_puts(&buf, prefix);
    ppg_buf_puts(&buf, " state=");
    ppg_buf_puts(&buf, ppg_state.audio_active ? "recording" : "idle");
    ppg_buf_puts(&buf, " stream_id=");
    ppg_buf_u32(&buf, ppg_state.audio_stream_id);
    ppg_buf_puts(&buf, " packets=");
    ppg_buf_u32(&buf, ppg_state.audio_packets);
    ppg_buf_puts(&buf, " bytes=");
    ppg_buf_u32(&buf, ppg_state.audio_bytes);
    ppg_buf_puts(&buf, " dropped=");
    ppg_buf_u32(&buf, ppg_state.audio_dropped);
    ppg_buf_puts(&buf, " cb_calls=");
    ppg_buf_u32(&buf, ppg_state.audio_cb_calls);
    ppg_buf_puts(&buf, " cb_bytes=");
    ppg_buf_u32(&buf, ppg_state.audio_cb_bytes);
    ppg_buf_puts(&buf, " cb_max=");
    ppg_buf_u32(&buf, ppg_state.audio_cb_max_bytes);
    ppg_buf_puts(&buf, " pcm_drop=");
    ppg_buf_u32(&buf, ppg_state.audio_pcm_dropped);
    ppg_buf_puts(&buf, " tx_busy=");
    ppg_buf_u32(&buf, ppg_state.audio_tx_busy);
    ppg_buf_puts(&buf, " elapsed_ms=");
    ppg_buf_u32(&buf, ctx->time->monotonic_ms(ctx) - ppg_state.audio_stream_id);
    ppg_buf_puts(&buf, " wake=");
    ppg_buf_i32(&buf, ppg_state.audio_wake_lock);
    ppg_buf_puts(&buf, " wake_screen=");
    ppg_buf_i32(&buf, ppg_audio_wake_screen_rc);
    ppg_buf_puts(&buf, " screen=");
    ppg_buf_i32(&buf, (ctx && ctx->display && ctx->display->is_screen_on)
                           ? ctx->display->is_screen_on(ctx)
                           : -1);
    ppg_buf_puts(&buf, " bg=");
    ppg_buf_i32(&buf, ppg_state.bg_rc);
    ppg_buf_puts(&buf, " pm_lock=");
    ppg_buf_u32(&buf, ppg_audio_pm_locked ? 1u : 0u);
    ppg_buf_puts(&buf, " alg=");
    ppg_buf_i32(&buf, ppg_audio_alg_rc);
    ppg_buf_puts(&buf, " alg_init=");
    ppg_buf_i32(&buf, ppg_audio_alg_init_rc);
    ppg_buf_puts(&buf, " alg_apply=");
    ppg_buf_i32(&buf, ppg_audio_alg_apply_rc);
    ppg_buf_puts(&buf, " codec=adpcm sample_rate=");
    ppg_buf_u32(&buf, PPG_AUDIO_SAMPLE_RATE);
    ppg_buf_puts(&buf, " channels=1 bits=16 frame_ms=");
    ppg_buf_u32(&buf, PPG_AUDIO_FRAME_MS);
    ppg_buf_puts(&buf, " packet_bytes=");
    ppg_buf_u32(&buf, PPG_AUDIO_PACKET_SIZE);
    (void)ppg_send_text(ctx, &buf);
    ppg_tx_flush(ctx, 5u);
}

static void ppg_audio_start(const struct canopus_context_v1 *ctx)
{
    struct ppg_audio_config config;
    struct ppg_audio_alg_config alg;
    ppg_audio_cfg_fn cfg_fn;
    ppg_audio_open_fn open_fn;
    ppg_audio_start_fn start_fn;
    ppg_audio_close_fn close_fn;
    const char *stage = "audio_timer";
    int32_t background_rc = CANOPUS_SVC_OK;
    int32_t handle;
    int32_t rc;
    uint32_t i;
    uint32_t stream_id;

    if (ppg_state.audio_active) {
        ppg_audio_reply_status(ctx, "AUDIO_ALREADY");
        return;
    }
    if (ppg_state.capturing || ppg_state.recording || ppg_state.probing ||
        ppg_state.replaying) {
        ppg_send_error(ctx, "busy");
        return;
    }
    rc = ppg_ensure_timer(ctx, &stage, &background_rc);
    if (rc < 0) {
        ppg_send_timer_error(ctx, stage, rc, ppg_state.timer_id, background_rc);
        ppg_tx_flush(ctx, 5u);
        return;
    }
    ppg_audio_reset();
    ppg_audio_acquire_wake_lock(ctx);
    stream_id = ctx->time->monotonic_ms(ctx);
    if (stream_id == 0u) stream_id = 1u;
    ppg_state.audio_stream_id = stream_id;
    for (i = 0u; i < sizeof(config); i++) ((uint8_t *)&config)[i] = 0u;
    config.sample_rate = (uint16_t)PPG_AUDIO_CONFIG_RATE;
    config.frame_ms = 20u;
    config.bits_per_sample = 16u;
    config.channels = 1u;
    config.buffer_count = 2u;
    config.sample_bytes = 16u;
    config.mode = 0u;
    config.flag = 1u;
    config.callback = (uint32_t)(uintptr_t)ppg_audio_capture_cb;

    for (i = 0u; i < sizeof(alg); i++) ((uint8_t *)&alg)[i] = 0u;
    alg.sample_rate = (uint16_t)PPG_AUDIO_CONFIG_RATE;
    alg.format = 0x0801u;
    alg.param = UINT32_C(0x2013eb84);
    cfg_fn = (ppg_audio_cfg_fn)(uintptr_t)ppg_audio_fw.cfg;
    ppg_audio_alg_rc = cfg_fn(&alg);
    {
        ppg_audio_mode_query_fn mode_query_fn =
            (ppg_audio_mode_query_fn)(uintptr_t)ppg_audio_fw.mode_query;
        ppg_audio_feature_fn feature_fn =
            (ppg_audio_feature_fn)(uintptr_t)ppg_audio_fw.feature;
        ppg_audio_alg_init_fn alg_init_fn =
            (ppg_audio_alg_init_fn)(uintptr_t)ppg_audio_fw.alg_init;
        (void)mode_query_fn();
        feature_fn(1u, 1);
        ppg_audio_alg_init_rc = alg_init_fn();
        ppg_audio_alg_initialized = 1u;
    }

    open_fn = (ppg_audio_open_fn)(uintptr_t)ppg_audio_fw.open;
    start_fn = (ppg_audio_start_fn)(uintptr_t)ppg_audio_fw.start;
    close_fn = (ppg_audio_close_fn)(uintptr_t)ppg_audio_fw.close;
    handle = open_fn(&config);
    if (handle < 0) {
        struct ppg_text_buf buf;
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "ERROR code=audio_open rc=");
        ppg_buf_i32(&buf, handle);
        (void)ppg_send_text(ctx, &buf);
        ppg_audio_stock_teardown();
        ppg_audio_pm_release();
        ppg_audio_release_wake_lock(ctx);
        if (!ppg_state.capturing && !ppg_state.recording &&
            !ppg_state.probing && !ppg_state.replaying) {
            ppg_audio_active_clear_and_stop_timer(ctx);
        }
        return;
    }
    ppg_state.audio_handle = handle;
    ppg_state.audio_active = 1u;
    rc = start_fn(handle);
    if (rc < 0) {
        ppg_state.audio_active = 0u;
        ppg_state.audio_handle = -1;
        (void)close_fn(handle);
        {
            struct ppg_text_buf buf;
            ppg_buf_init(&buf);
            ppg_buf_puts(&buf, "ERROR code=audio_start rc=");
            ppg_buf_i32(&buf, rc);
            (void)ppg_send_text(ctx, &buf);
        }
        ppg_audio_stock_teardown();
        ppg_audio_pm_release();
        ppg_audio_release_wake_lock(ctx);
        ppg_audio_active_clear_and_stop_timer(ctx);
        return;
    }
    ppg_audio_reply_status(ctx, "AUDIO_STARTED");
}

static void ppg_audio_active_clear_and_stop_timer(
    const struct canopus_context_v1 *ctx)
{
    ppg_audio_release_wake_lock(ctx);
    ppg_state.audio_active = 0u;
    ppg_state.audio_handle = -1;
    ppg_state.audio_head = 0u;
    ppg_state.audio_tail = 0u;
    ppg_state.audio_pcm_head = 0u;
    ppg_state.audio_pcm_tail = 0u;
    if (!ppg_state.capturing && !ppg_state.recording && !ppg_state.probing &&
        !ppg_state.replaying) {
        ppg_stop_timer();
    }
}

static void ppg_audio_stop(const struct canopus_context_v1 *ctx)
{
    int32_t handle = ppg_state.audio_handle;
    if (!ppg_state.audio_active && handle < 0) {
        ppg_send_error(ctx, "not_audio");
        return;
    }
    ppg_state.audio_active = 0u;
    if (handle >= 0) {
        ppg_audio_stop_fn stop_fn = (ppg_audio_stop_fn)(uintptr_t)ppg_audio_fw.stop;
        ppg_audio_close_fn close_fn = (ppg_audio_close_fn)(uintptr_t)ppg_audio_fw.close;
        (void)stop_fn(handle);
        (void)close_fn(handle);
    }
    ppg_audio_stock_teardown();
    ppg_audio_pm_release();
    ppg_audio_release_wake_lock(ctx);
    ppg_state.audio_handle = -1;
    ppg_state.audio_head = 0u;
    ppg_state.audio_tail = 0u;
    ppg_state.audio_pcm_head = 0u;
    ppg_state.audio_pcm_tail = 0u;
    ppg_audio_reply_status(ctx, "AUDIO_STOPPED");
    if (!ppg_state.capturing && !ppg_state.recording && !ppg_state.probing &&
        !ppg_state.replaying) {
        ppg_stop_timer();
    }
}

int ppg_audio_command(const struct canopus_context_v1 *ctx, const char *cmd)
{
    if (ppg_streq(cmd, "AUDIO_START")) {
        ppg_audio_start(ctx);
        return 1;
    }
    if (ppg_streq(cmd, "AUDIO_STOP")) {
        ppg_audio_stop(ctx);
        return 1;
    }
    if (ppg_streq(cmd, "AUDIO_STATUS")) {
        ppg_audio_reply_status(ctx, "AUDIO_STATUS");
        return 1;
    }
    return 0;
}
