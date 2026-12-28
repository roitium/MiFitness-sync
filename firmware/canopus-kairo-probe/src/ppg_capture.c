#include "ppg_internal.h"

/* Capture engine: frames, batching, dedup, timer, and start/stop. */

static void ppg_flush_all_batches(const struct canopus_context_v1 *ctx);

static void ppg_build_frame_with_flags(uint32_t seq, uint32_t device_ms,
                                       uint8_t topic_id, uint8_t flags,
                                       const uint8_t *payload,
                                       uint32_t payload_len)
{
    uint8_t *frame = ppg_state.pending_frame;
    uint32_t crc;
    uint32_t i;
    for (i = 0u; i < PPG_FRAME_HEADER_SIZE; i++) frame[i] = 0u;
    frame[0] = 'M';
    frame[1] = 'P';
    frame[2] = 'P';
    frame[3] = '1';
    frame[4] = 1u;
    frame[5] = topic_id;
    frame[6] = flags;
    frame[7] = PPG_FRAME_HEADER_SIZE;
    ppg_put_u32(frame + 8, ppg_state.capture_id);
    ppg_put_u32(frame + 12, seq);
    ppg_put_u64(frame + 16, (uint64_t)device_ms);
    ppg_put_u16(frame + 24, (uint16_t)payload_len);
    ppg_put_u16(frame + 26, 0u);
    if (payload && payload_len > 0u && payload != frame + PPG_FRAME_HEADER_SIZE) {
        ppg_copy_bytes(frame + PPG_FRAME_HEADER_SIZE, payload, payload_len);
    }
    crc = ppg_crc32_update(UINT32_C(0xffffffff), frame, 28u);
    crc = ppg_crc32_update(crc, frame + PPG_FRAME_HEADER_SIZE, payload_len);
    ppg_put_u32(frame + 28, crc ^ UINT32_C(0xffffffff));
    ppg_state.pending_payload_len = payload_len;
    ppg_state.pending_len = PPG_FRAME_HEADER_SIZE + payload_len;
    ppg_state.pending_valid = 1u;
}

void ppg_build_frame_from(uint32_t seq, uint32_t device_ms,
                                 uint8_t topic_id, const uint8_t *payload,
                                 uint32_t payload_len)
{
    ppg_build_frame_with_flags(seq, device_ms, topic_id, 0u,
                               payload, payload_len);
}

void ppg_build_virtual_frame_from(uint32_t seq, uint32_t device_ms,
                                  uint8_t topic_id, const uint8_t *payload,
                                  uint32_t payload_len)
{
    ppg_build_frame_with_flags(seq, device_ms, topic_id,
                               PPG_MPP1_FLAG_CANOPUS_VIRTUAL,
                               payload, payload_len);
}

static uint32_t ppg_drain_topic_tail(struct ppg_topic *topic)
{
    uint32_t total = 0u;
    uint32_t reads = 0u;
    if (!topic || topic->fd < 0) return 0u;
    while (reads < PPG_DRAIN_MAX_READS) {
        int32_t read_len = canopus_fw_read(
            topic->fd, ppg_state.pending_frame + PPG_FRAME_HEADER_SIZE, PPG_RAW_MAX);
        if (read_len <= 0) break;
        total += (uint32_t)read_len;
        reads++;
    }
    return total;
}

void ppg_release_wake_lock(void)
{
    const struct canopus_context_v1 *ctx = ppg_state.ctx;
    if (ctx && ppg_state.wake_lock >= 0 && ctx->display && ctx->display->release_wake_lock) {
        (void)ctx->display->release_wake_lock(ctx, ppg_state.wake_lock);
    }
    ppg_state.wake_lock = -1;
}

void ppg_acquire_wake_lock(void)
{
    const struct canopus_context_v1 *ctx = ppg_state.ctx;
    ppg_state.wake_lock = -1;
    if (!ppg_state.hold_screen) return;
    if (ctx && canopus_services_has(ctx, CANOPUS_SVC_DISPLAY, 1u) &&
        ctx->display && ctx->display->acquire_wake_lock) {
        int32_t lock = ctx->display->acquire_wake_lock(ctx, CANOPUS_WAKELOCK_SCREEN);
        if (lock >= 0) ppg_state.wake_lock = lock;
    }
}

void ppg_stop_timer(void)
{
    const struct canopus_context_v1 *ctx = ppg_state.ctx;
    if (ppg_state.audio_active) return;
    if (ctx && ctx->time && ctx->time->timer_stop && ppg_state.timer_running) {
        (void)ctx->time->timer_stop(ctx, ppg_state.timer_id);
    }
    ppg_state.timer_running = 0u;
}

void ppg_finish_plan(const struct canopus_context_v1 *ctx,
                            int stopped, const char *reason, int notify)
{
    uint32_t i;
    if (ppg_state.probing) {
        ppg_probe_finish_capture(ctx, stopped, reason, notify);
        return;
    }
    if (ppg_state.record_replaying) {
        ppg_record_stop_replay(ctx, notify ? (reason ? reason : "stopped") : 0);
        return;
    }
    if (ppg_state.recording) {
        const char *finish_reason = reason;
        if (notify) (void)ppg_flush_all_batches(ctx);
        ppg_close_topics();
        ppg_state.pending_valid = 0u;
        ppg_state.capturing = 0u;
        ppg_stop_timer();
        ppg_release_wake_lock();
        if (ppg_state.record_failure != PPG_RECORD_FAIL_NONE) {
            finish_reason = ppg_record_failure_reason();
            stopped = 1;
        }
        ppg_record_finish(ctx, stopped, finish_reason, notify);
        if (notify) ppg_record_list(ctx);
        ppg_state.continuous = 0u;
        ppg_state.hold_screen = 0u;
        return;
    }
    if (ppg_state.replaying) {
        ppg_probe_stop_replay(ctx, notify ? (reason ? reason : "stopped") : 0);
        return;
    }
    if (notify) ppg_flush_all_batches(ctx);
    ppg_close_topics();
    ppg_state.pending_valid = 0u;
    ppg_state.capturing = 0u;
    ppg_stop_timer();
    ppg_release_wake_lock();
    if (notify) {
        for (i = 0u; i < ppg_state.topic_count; i++) {
            if (ppg_state.topics[i].frames > 0u || ppg_state.topics[i].reads > 0u ||
                ppg_state.topics[i].errors > 0u) {
                ppg_send_topic_summary(ctx, &ppg_state.topics[i], stopped);
            }
        }
        ppg_send_plan_done(ctx, stopped, reason);
        ppg_tx_flush(ctx, 10u);
    }
    ppg_state.continuous = 0u;
    ppg_state.hold_screen = 0u;
}

static void ppg_abort_capture(const struct canopus_context_v1 *ctx)
{
    if (ppg_state.recording) {
        ppg_finish_plan(ctx, 1, ppg_record_failure_reason(), 1);
    } else {
        ppg_finish_plan(ctx, 0, "disconnected", 0);
    }
}

static int ppg_try_send_pending(const struct canopus_context_v1 *ctx)
{
    struct ppg_topic *topic;
    int32_t rc;
    if (!ppg_state.pending_valid) return 1;
    if (ppg_state.pending_topic >= ppg_state.topic_count) {
        ppg_state.pending_valid = 0u;
        return 1;
    }
    topic = &ppg_state.topics[ppg_state.pending_topic];
    if (ppg_state.recording) {
        uint32_t frame_ms = (uint32_t)ppg_get_u64(ppg_state.pending_frame + 16);
        int stored = ppg_record_store_frame(ctx, frame_ms);
        if (stored != 1) {
            return -1;
        }
        ppg_state.pending_valid = 0u;
        ppg_state.seq++;
        topic->frames++;
        topic->bytes += ppg_state.pending_payload_len;
        ppg_state.plan_frames++;
        ppg_state.plan_bytes += ppg_state.pending_payload_len;
        return 1;
    }
    rc = ctx->connect->send(ctx, CANOPUS_CONNECT_BINARY,
                            ppg_state.pending_frame, ppg_state.pending_len);
    if (rc == CANOPUS_SVC_OK) {
        ppg_state.pending_valid = 0u;
        ppg_state.seq++;
        topic->frames++;
        topic->bytes += ppg_state.pending_payload_len;
        ppg_state.plan_frames++;
        ppg_state.plan_bytes += ppg_state.pending_payload_len;
        return 1;
    }
    if (rc == CANOPUS_SVC_ERR_BUSY) {
        topic->busy++;
        ppg_state.plan_busy++;
        return 0;
    }
    if (rc == CANOPUS_CONNECT_NOT_LISTENING) {
        topic->lost++;
        ppg_state.plan_lost++;
        return -1;
    }
    topic->lost++;
    ppg_state.plan_lost++;
    return -1;
}

static int ppg_flush_topic_batch(const struct canopus_context_v1 *ctx, uint32_t index)
{
    struct ppg_topic *topic;
    int send_state;
    if (index >= ppg_state.topic_count) return 1;
    topic = &ppg_state.topics[index];
    if (topic->batch_len == 0u) return 1;
    if (ppg_state.pending_valid) {
        send_state = ppg_try_send_pending(ctx);
        if (send_state == 0) return 0;
        if (send_state < 0) return -1;
    }
    if (topic->virtual_kind != 0u) {
        ppg_build_virtual_frame_from(ppg_state.seq,
                                     ctx->time->monotonic_ms(ctx),
                                     topic->id, topic->batch,
                                     topic->batch_len);
    } else {
        ppg_build_frame_from(ppg_state.seq, ctx->time->monotonic_ms(ctx),
                             topic->id, topic->batch, topic->batch_len);
    }
    ppg_state.pending_topic = index;
    topic->batch_len = 0u;
    topic->batch_started_ms = 0u;
    return ppg_try_send_pending(ctx);
}

static int32_t ppg_read_topic(const struct canopus_context_v1 *ctx,
                              struct ppg_topic *topic,
                              uint8_t *out,
                              uint32_t capacity)
{
    if (topic->virtual_kind != 0u) {
        return ppg_sleep_read(ctx, topic->virtual_kind, out, capacity);
    }
    return canopus_fw_read(topic->fd, out, capacity);
}

static void ppg_build_topic_frame(const struct ppg_topic *topic,
                                  uint32_t seq,
                                  uint32_t device_ms,
                                  const uint8_t *payload,
                                  uint32_t payload_len)
{
    if (topic->virtual_kind != 0u) {
        ppg_build_virtual_frame_from(seq, device_ms, topic->id,
                                     payload, payload_len);
    } else {
        ppg_build_frame_from(seq, device_ms, topic->id,
                             payload, payload_len);
    }
}

static void ppg_flush_all_batches(const struct canopus_context_v1 *ctx)
{
    uint32_t i;
    for (i = 0u; i < ppg_state.topic_count; i++) {
        int send_state;
        uint32_t attempts = 0u;
        if (ppg_state.topics[i].batch_len == 0u) continue;
        send_state = ppg_flush_topic_batch(ctx, i);
        while (send_state == 0 && attempts < 10u) {
            if (ctx && ctx->time && ctx->time->sleep_ms) {
                ctx->time->sleep_ms(ctx, PPG_TX_RETRY_MS);
            }
            send_state = ppg_try_send_pending(ctx);
            attempts++;
        }
        if (send_state == 0) break;
        if (send_state < 0) return;
    }
}

static void ppg_note_read_result(struct ppg_topic *topic, int32_t read_len)
{
    topic->last_read_rc = read_len;
    if (read_len == 0 || read_len == PPG_ERR_AGAIN ||
        read_len == PPG_ERR_NODATA || read_len == PPG_ERR_EMPTY) {
        topic->empty++;
    } else {
        topic->errors++;
    }
}

static void ppg_payload_fingerprint(const uint8_t *payload, uint32_t len,
                                    uint32_t *hash_a, uint32_t *hash_b)
{
    uint32_t a = UINT32_C(0x811c9dc5);
    uint32_t b = 5381u;
    uint32_t i;
    for (i = 0u; i < len; i++) {
        a ^= payload[i];
        a *= UINT32_C(0x01000193);
        b = (b << 5u) + b + payload[i];
    }
    *hash_a = a ^ (len * UINT32_C(0x9e3779b1));
    *hash_b = b ^ (len * UINT32_C(40503));
}

static int ppg_should_emit_payload(struct ppg_topic *topic,
                                   const uint8_t *payload, uint32_t len)
{
    uint32_t hash_a;
    uint32_t hash_b;
    if (!topic || !payload || !topic->deduplicate ||
        len == 0u || len > 128u) {
        return 1;
    }
    ppg_payload_fingerprint(payload, len, &hash_a, &hash_b);
    if (topic->dedup_valid && topic->dedup_len == (uint16_t)len &&
        topic->dedup_hash_a == hash_a && topic->dedup_hash_b == hash_b) {
        topic->duplicates++;
        return 0;
    }
    topic->dedup_valid = 1u;
    topic->dedup_len = (uint16_t)len;
    topic->dedup_hash_a = hash_a;
    topic->dedup_hash_b = hash_b;
    return 1;
}

static void ppg_observe_power_payload(struct ppg_topic *topic,
                                      const uint8_t *payload,
                                      uint32_t payload_len,
                                      uint32_t observed_ms)
{
    uint32_t offset;
    int32_t state;
    int32_t online;
    int32_t level;
    int32_t temp;
    int32_t current;
    int32_t voltage;
    if (!topic || !payload || !ppg_streq(topic->name, "battery_state0") ||
        payload_len < 32u || (payload_len % 32u) != 0u) {
        return;
    }
    offset = payload_len - 32u;
    state = ppg_get_i32(payload + offset + 8u);
    online = ppg_get_i32(payload + offset + 12u);
    level = ppg_get_i32(payload + offset + 16u);
    temp = ppg_get_i32(payload + offset + 20u);
    current = ppg_get_i32(payload + offset + 24u);
    voltage = ppg_get_i32(payload + offset + 28u);
    if (state < 0 || state > 2 || online < 0 || online > 1 ||
        level < 0 || level > 100 || temp < -400 || temp > 1200 ||
        current < -20000000 || current > 20000000 ||
        voltage < 1500000 || voltage > 6000000) {
        return;
    }
    ppg_state.power_state = state;
    ppg_state.power_online = online;
    ppg_state.power_level = (uint32_t)level;
    ppg_state.power_temp_deci_c = temp;
    ppg_state.power_current_raw = current;
    ppg_state.power_voltage_uv = voltage;
    ppg_state.power_seen_ms = observed_ms;
    ppg_state.power_valid = 1u;
}

static void ppg_send_first_read(const struct canopus_context_v1 *ctx,
                                const struct ppg_topic *topic)
{
    struct ppg_text_buf buf;
    ppg_buf_init(&buf);
    ppg_buf_puts(&buf, "CAPTURE_READ topic=");
    ppg_buf_puts(&buf, topic->name);
    ppg_buf_puts(&buf, " id=");
    ppg_buf_u32(&buf, topic->id);
    ppg_buf_puts(&buf, " path=");
    ppg_buf_puts(&buf, topic->path);
    (void)ppg_send_text(ctx, &buf);
    ppg_tx_flush(ctx, 8u);
}

static void ppg_timer_cb(const struct canopus_context_v1 *ctx,
                         int32_t timer_id, void *user_data)
{
    uint32_t now;
    uint32_t i;
    uint32_t start;
    (void)user_data;
    if (timer_id != ppg_state.timer_id) return;
    ppg_device_tick(ctx);
    if (ppg_state.tx_count > 0u) (void)ppg_tx_drain(ctx);
    ppg_audio_tick(ctx);
    if (!ppg_state.capturing) return;
    now = ctx->time->monotonic_ms(ctx);
    if (ppg_state.replaying) {
        if (ppg_state.record_replaying) {
            ppg_record_replay_tick(ctx, now);
        } else {
            ppg_probe_replay_tick(ctx, now);
        }
        return;
    }
    if (ppg_state.probing) {
        ppg_probe_tick(ctx, now);
        return;
    }
    if (ppg_state.recording) {
        if (ppg_state.record_duration_ms != 0u &&
            (uint32_t)(now - ppg_state.record_started_ms) >=
            ppg_state.record_duration_ms) {
            ppg_finish_plan(ctx, 0, "duration", 1);
            return;
        }
        if (!ppg_record_sync_if_due(ctx, now)) {
            ppg_state.record_failure = ppg_state.record_failure == PPG_RECORD_FAIL_NONE
                                         ? PPG_RECORD_FAIL_IO
                                         : ppg_state.record_failure;
            ppg_finish_plan(ctx, 1, ppg_record_failure_reason(), 1);
            return;
        }
    }
    if (!ppg_state.continuous &&
        (uint32_t)(now - ppg_state.started_ms) >= ppg_state.duration_ms) {
        ppg_finish_plan(ctx, 0, "duration", 1);
        return;
    }
    if (ppg_state.continuous &&
        (uint32_t)(now - ppg_state.last_progress_ms) >= ppg_state.duration_ms) {
        ppg_send_progress(ctx);
        ppg_state.last_progress_ms = now;
    }
    start = ppg_state.next_topic;
    for (i = 0u; i < ppg_state.topic_count; i++) {
        uint32_t index;
        struct ppg_topic *topic;
        int32_t read_len;
        int send_state;
        if (ppg_state.pending_valid) {
            send_state = ppg_try_send_pending(ctx);
            if (send_state == 0) return;
            if (send_state < 0) {
                ppg_abort_capture(ctx);
                return;
            }
        }
        index = (start + i) % ppg_state.topic_count;
        ppg_state.next_topic = (index + 1u) % ppg_state.topic_count;
        topic = &ppg_state.topics[index];
        if (!topic->active ||
            (topic->fd < 0 && topic->virtual_kind == 0u)) {
            continue;
        }
        if (topic->poll_interval_ms > 0u && topic->last_poll_ms != 0u &&
            (uint32_t)(now - topic->last_poll_ms) <
                (uint32_t)topic->poll_interval_ms) {
            continue;
        }
        topic->last_poll_ms = now;
        if (!topic->read_announced) {
            topic->read_announced = 1u;
            ppg_send_first_read(ctx, topic);
        }
        if (topic->batch_target > 0u) {
            if (topic->batch_len > 0u && topic->batch_timeout_ms > 0u &&
                (uint32_t)(now - topic->batch_started_ms) >= topic->batch_timeout_ms) {
                send_state = ppg_flush_topic_batch(ctx, index);
                if (send_state == 0) return;
                if (send_state < 0) {
                    ppg_abort_capture(ctx);
                    return;
                }
            }
            if (topic->batch_len == 0u) {
                read_len = ppg_read_topic(
                    ctx, topic,
                    ppg_state.pending_frame + PPG_FRAME_HEADER_SIZE,
                    PPG_RAW_MAX);
                if (read_len > 0) {
                    uint32_t raw_len = (uint32_t)read_len;
                    if (raw_len > PPG_RAW_MAX) raw_len = PPG_RAW_MAX;
                    topic->reads++;
                    ppg_observe_power_payload(
                        topic,
                        ppg_state.pending_frame + PPG_FRAME_HEADER_SIZE,
                        raw_len, now);
                    if (raw_len >= topic->batch_target) {
                        ppg_build_topic_frame(
                            topic, ppg_state.seq, now,
                            ppg_state.pending_frame + PPG_FRAME_HEADER_SIZE,
                            raw_len);
                        ppg_state.pending_topic = index;
                        send_state = ppg_try_send_pending(ctx);
                        if (send_state == 0) return;
                        if (send_state < 0) {
                            ppg_abort_capture(ctx);
                            return;
                        }
                    } else {
                        ppg_copy_bytes(topic->batch,
                                       ppg_state.pending_frame + PPG_FRAME_HEADER_SIZE,
                                       raw_len);
                        topic->batch_len = (uint16_t)raw_len;
                        topic->batch_started_ms = now;
                    }
                } else {
                    ppg_note_read_result(topic, read_len);
                }
            } else {
                uint32_t space = (uint32_t)topic->batch_target - topic->batch_len;
                if (space < PPG_BATCH_MIN_SPACE) {
                    send_state = ppg_flush_topic_batch(ctx, index);
                    if (send_state == 0) return;
                    if (send_state < 0) {
                        ppg_abort_capture(ctx);
                        return;
                    }
                    space = topic->batch_target;
                }
                read_len = ppg_read_topic(
                    ctx, topic, topic->batch + topic->batch_len, space);
                if (read_len > 0) {
                    uint32_t raw_len = (uint32_t)read_len;
                    if (raw_len > space) raw_len = space;
                    if (topic->batch_len == 0u) topic->batch_started_ms = now;
                    ppg_observe_power_payload(
                        topic, topic->batch + topic->batch_len, raw_len, now);
                    topic->batch_len = (uint16_t)(topic->batch_len + raw_len);
                    topic->reads++;
                    if (topic->batch_len >= topic->batch_target) {
                        send_state = ppg_flush_topic_batch(ctx, index);
                        if (send_state == 0) return;
                        if (send_state < 0) {
                            ppg_abort_capture(ctx);
                            return;
                        }
                    }
                } else {
                    ppg_note_read_result(topic, read_len);
                }
            }
        } else {
            read_len = ppg_read_topic(
                ctx, topic,
                ppg_state.pending_frame + PPG_FRAME_HEADER_SIZE,
                PPG_RAW_MAX);
            if (read_len > 0) {
                uint32_t raw_len = (uint32_t)read_len;
                if (raw_len > PPG_RAW_MAX) raw_len = PPG_RAW_MAX;
                topic->reads++;
                ppg_observe_power_payload(
                    topic,
                    ppg_state.pending_frame + PPG_FRAME_HEADER_SIZE,
                    raw_len, now);
                if (!ppg_should_emit_payload(
                        topic,
                        ppg_state.pending_frame + PPG_FRAME_HEADER_SIZE,
                        raw_len)) {
                    continue;
                }
                ppg_build_topic_frame(
                    topic, ppg_state.seq, now,
                    ppg_state.pending_frame + PPG_FRAME_HEADER_SIZE, raw_len);
                ppg_state.pending_topic = index;
                send_state = ppg_try_send_pending(ctx);
                if (send_state == 0) return;
                if (send_state < 0) {
                    ppg_abort_capture(ctx);
                    return;
                }
            } else {
                ppg_note_read_result(topic, read_len);
            }
        }
    }
}

int ppg_ensure_timer(const struct canopus_context_v1 *ctx,
                            const char **stage, int32_t *background_rc)
{
    int32_t timer_id;
    int32_t start_rc = CANOPUS_SVC_ERR_UNSUPPORTED;
    uint32_t attempt;
    *stage = "timer_missing";
    *background_rc = CANOPUS_SVC_ERR_UNSUPPORTED;
    if (!ctx->time || !ctx->time->timer_create || !ctx->time->timer_start) {
        return CANOPUS_SVC_ERR_UNSUPPORTED;
    }
    if (ppg_state.timer_id < 0) {
        *stage = "timer_create";
        timer_id = ctx->time->timer_create(ctx, PPG_POLL_MS, 1, ppg_timer_cb, 0);
        if (timer_id < 0) return timer_id;
        ppg_state.timer_id = timer_id;
    }
    if (!ppg_state.timer_running) {
        for (attempt = 0u; attempt < 3u; attempt++) {
            *stage = "timer_start";
            start_rc = ctx->time->timer_start(ctx, ppg_state.timer_id);
            if (start_rc == CANOPUS_SVC_OK) break;
            if (start_rc != CANOPUS_SVC_ERR_ARGUMENT ||
                ppg_state.timer_id != 0) {
                break;
            }
            if (attempt + 1u >= 3u) break;
            if (ctx->time->timer_destroy) {
                (void)ctx->time->timer_destroy(ctx, ppg_state.timer_id);
            }
            ppg_state.timer_id = -1;
            if (ctx->time->sleep_ms) ctx->time->sleep_ms(ctx, 5u);
            timer_id = ctx->time->timer_create(ctx, PPG_POLL_MS, 1, ppg_timer_cb, 0);
            if (timer_id < 0) {
                start_rc = timer_id;
                break;
            }
            ppg_state.timer_id = timer_id;
        }
        if (start_rc < 0) return start_rc;
        ppg_state.timer_running = 1u;
    }
    if (canopus_services_has(ctx, CANOPUS_SVC_TIME, 2u) &&
        ctx->time->timer_set_background) {
        *background_rc = ctx->time->timer_set_background(ctx, ppg_state.timer_id, 1);
    }
    ppg_state.bg_rc = *background_rc;
    *stage = "";
    return CANOPUS_SVC_OK;
}

void ppg_start_capture(const struct canopus_context_v1 *ctx,
                              int open_all, uint32_t topic_index,
                              uint32_t duration_ms, uint32_t capture_id,
                              const uint32_t intervals_us[PPG_INTERVAL_TOPIC_COUNT],
                              int continuous, int hold_screen, int record_mode)
{
    const char *stage = "timer";
    int32_t rc;
    int32_t background_rc = CANOPUS_SVC_OK;
    uint32_t i;
    if (ppg_state.capturing) {
        if (continuous && ppg_state.continuous) {
            struct ppg_text_buf buf;
            ppg_buf_init(&buf);
            ppg_buf_puts(&buf, "CAPTURE_ALREADY_RUNNING capture_id=");
            ppg_buf_u32(&buf, ppg_state.capture_id);
            ppg_buf_puts(&buf, " continuous=1");
            (void)ppg_send_text(ctx, &buf);
        } else {
            ppg_send_error(ctx, "busy");
        }
        return;
    }
    if (duration_ms < PPG_MIN_DURATION_MS) duration_ms = PPG_MIN_DURATION_MS;
    if (duration_ms > PPG_MAX_DURATION_MS) duration_ms = PPG_MAX_DURATION_MS;
    rc = ppg_ensure_timer(ctx, &stage, &background_rc);
    if (rc < 0) {
        ppg_send_timer_error(ctx, stage, rc, ppg_state.timer_id, background_rc);
        ppg_tx_flush(ctx, 20u);
        return;
    }
    {
        struct ppg_text_buf buf;
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "CAPTURE_TIMER timer=");
        ppg_buf_i32(&buf, ppg_state.timer_id);
        ppg_buf_puts(&buf, " bg=");
        ppg_buf_i32(&buf, ppg_state.bg_rc);
        ppg_buf_puts(&buf, " time_v=");
        ppg_buf_u32(&buf, ppg_time_service_version(ctx));
        (void)ppg_send_text(ctx, &buf);
        ppg_tx_flush(ctx, 20u);
    }
    if (capture_id == 0u) {
        capture_id = ctx->time->monotonic_ms(ctx);
        if (capture_id == 0u) capture_id = 1u;
    }
    ppg_state.capture_id = capture_id;
    ppg_state.duration_ms = duration_ms;
    ppg_state.seq = 0u;
    ppg_state.plan_frames = 0u;
    ppg_state.plan_bytes = 0u;
    ppg_state.plan_busy = 0u;
    ppg_state.plan_lost = 0u;
    ppg_state.power_valid = 0u;
    ppg_state.pending_valid = 0u;
    ppg_state.pending_topic = 0u;
    ppg_state.opened_count = 0u;
    ppg_state.next_topic = 0u;
    ppg_state.capturing = 0u;
    ppg_state.continuous = continuous ? 1u : 0u;
    ppg_state.hold_screen = hold_screen ? 1u : 0u;
    if (!ppg_state.hold_screen && ppg_state.bg_rc != CANOPUS_SVC_OK) {
        ppg_state.hold_screen = 1u;
    }
    ppg_state.started_ms = ctx->time->monotonic_ms(ctx);
    ppg_state.last_progress_ms = ppg_state.started_ms;
    if (record_mode) {
        ppg_state.record_capture_id = capture_id;
        ppg_state.record_started_ms = ppg_state.started_ms;
        ppg_state.record_last_sync_ms = ppg_state.started_ms;
        ppg_state.record_total_bytes = 0u;
        ppg_state.record_raw_bytes = 0u;
        ppg_state.record_frames = 0u;
        ppg_state.record_segment_index = 0u;
        ppg_state.record_segment_bytes = 0u;
        ppg_state.record_segment_frames = 0u;
        ppg_state.record_segment_raw_bytes = 0u;
        ppg_state.record_write_len = 0u;
        ppg_state.record_fd = -1;
        ppg_state.record_failure = PPG_RECORD_FAIL_NONE;
        ppg_state.recording = 1u;
        ppg_state.continuous = 1u;
        if (ppg_record_open_segment(ctx, ppg_state.started_ms) < 0) {
            ppg_state.recording = 0u;
            ppg_state.capturing = 0u;
            ppg_stop_timer();
            ppg_send_error(ctx, "storage_open");
            return;
        }
    }
    ppg_acquire_wake_lock();
    {
        struct ppg_text_buf buf;
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "CAPTURE_OPENING topics=");
        ppg_buf_u32(&buf, ppg_state.topic_count);
        (void)ppg_send_text(ctx, &buf);
        ppg_tx_flush(ctx, 20u);
    }
    if (open_all) {
        for (i = 0u; i < ppg_state.topic_count; i++) {
            if (!ppg_state.selected_only || ppg_state.topics[i].selected) {
                (void)ppg_open_topic(ctx, &ppg_state.topics[i]);
            }
        }
    } else if (topic_index < ppg_state.topic_count) {
        (void)ppg_open_topic(ctx, &ppg_state.topics[topic_index]);
    }
    if (ppg_state.opened_count == 0u) {
        ppg_finish_plan(ctx, 0, "no_topics", 1);
        return;
    }
    {
        struct ppg_text_buf buf;
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "CAPTURE_OPENED opened=");
        ppg_buf_u32(&buf, ppg_state.opened_count);
        ppg_buf_puts(&buf, " topics=");
        ppg_buf_u32(&buf, ppg_state.topic_count);
        (void)ppg_send_text(ctx, &buf);
        ppg_tx_flush(ctx, 20u);
    }
    ppg_apply_intervals(ctx, intervals_us);
    for (i = 0u; i < ppg_state.topic_count; i++) {
        if (ppg_state.topics[i].active &&
            ppg_state.topics[i].id < PPG_DYNAMIC_TOPIC_ID_BASE) {
            ppg_state.topics[i].stale_bytes =
                ppg_drain_topic_tail(&ppg_state.topics[i]);
        }
    }
    ppg_send_capture_plan(ctx);
    for (i = 0u; i < ppg_state.topic_count; i++) {
        if (ppg_state.topics[i].active) {
            ppg_send_started(ctx, &ppg_state.topics[i]);
        }
    }
    ppg_tx_flush(ctx, 20u);
    ppg_state.started_ms = ctx->time->monotonic_ms(ctx);
    ppg_state.last_progress_ms = ppg_state.started_ms;
    ppg_state.capturing = 1u;
    if (record_mode) {
        struct ppg_text_buf buf;
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "RECORD_STARTED capture_id=");
        ppg_buf_u32(&buf, capture_id);
        ppg_buf_puts(&buf, " duration_ms=");
        ppg_buf_u32(&buf, ppg_state.record_duration_ms);
        ppg_buf_puts(&buf, " max_bytes=");
        ppg_buf_u32(&buf, ppg_state.record_max_bytes);
        ppg_buf_puts(&buf, " segment_bytes=");
        ppg_buf_u32(&buf, ppg_state.record_segment_bytes_limit);
        ppg_buf_puts(&buf, " file=");
        ppg_buf_puts(&buf, ppg_state.record_file);
        (void)ppg_send_text(ctx, &buf);
        ppg_tx_flush(ctx, 20u);
    }
}
