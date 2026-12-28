#include "ppg_internal.h"

/* Segmented compressed recording writer. */

int ppg_record_fs_ready(const struct canopus_context_v1 *ctx)
{
    return ctx && canopus_services_has(ctx, CANOPUS_SVC_FS, 1u) &&
           ctx->fs && ctx->fs->open && ctx->fs->read && ctx->fs->write &&
           ctx->fs->seek && ctx->fs->size && ctx->fs->sync &&
           ctx->fs->close && ctx->fs->remove && ctx->fs->exists &&
           ctx->fs->stat && ctx->fs->opendir && ctx->fs->readdir &&
           ctx->fs->closedir;
}

static int32_t ppg_record_write_all(const struct canopus_context_v1 *ctx,
                                    int32_t fd, const uint8_t *data,
                                    uint32_t len)
{
    uint32_t offset = 0u;
    while (offset < len) {
        int32_t rc = ctx->fs->write(ctx, fd, data + offset, len - offset);
        if (rc < 0) return rc;
        if (rc == 0) return CANOPUS_SVC_ERR_IO;
        offset += (uint32_t)rc;
    }
    return CANOPUS_SVC_OK;
}

static uint8_t ppg_record_failure_for_rc(int32_t rc)
{
    return rc == CANOPUS_SVC_ERR_NOSPACE ? PPG_RECORD_FAIL_NOSPACE
                                         : PPG_RECORD_FAIL_IO;
}

const char *ppg_record_failure_reason(void)
{
    if (ppg_state.record_failure == PPG_RECORD_FAIL_CAPACITY) return "capacity";
    if (ppg_state.record_failure == PPG_RECORD_FAIL_NOSPACE) return "nospace";
    if (ppg_state.record_failure == PPG_RECORD_FAIL_IO) return "storage";
    return "stopped";
}

void ppg_record_reset_history(void)
{
    uint32_t i;
    for (i = 0u; i < PPG_RECORD_HISTORY_SLOTS; i++) {
        ppg_state.record_history[i].valid = 0u;
        ppg_state.record_history[i].len = 0u;
        ppg_state.record_history[i].topic_id = 0u;
        ppg_state.record_history[i].frame_flags = 0u;
    }
}

static int32_t ppg_record_direct_write(const struct canopus_context_v1 *ctx,
                                       const uint8_t *data, uint32_t len)
{
    int32_t rc;
    if (ppg_state.record_fd < 0) return CANOPUS_SVC_ERR_IO;
    rc = ppg_record_write_all(ctx, ppg_state.record_fd, data, len);
    if (rc < 0) return rc;
    ppg_state.record_total_bytes += len;
    ppg_state.record_segment_bytes += len;
    return CANOPUS_SVC_OK;
}

static int32_t ppg_record_flush_buffer(const struct canopus_context_v1 *ctx)
{
    int32_t rc;
    if (ppg_state.record_write_len == 0u) return CANOPUS_SVC_OK;
    rc = ppg_record_direct_write(ctx, ppg_state.record_write_buf,
                                 ppg_state.record_write_len);
    if (rc < 0) return rc;
    ppg_state.record_write_len = 0u;
    return CANOPUS_SVC_OK;
}

static void ppg_record_build_header(uint8_t *header, uint32_t capture_id,
                                    uint32_t segment, uint64_t start_ms,
                                    uint32_t segment_limit)
{
    uint32_t i;
    for (i = 0u; i < PPG_RECORD_HEADER_SIZE; i++) header[i] = 0u;
    header[0] = 'M';
    header[1] = 'P';
    header[2] = 'R';
    header[3] = '1';
    header[4] = PPG_RECORD_VERSION;
    header[5] = 0u;
    ppg_put_u16(header + 6, PPG_RECORD_HEADER_SIZE);
    ppg_put_u32(header + 8, capture_id);
    ppg_put_u16(header + 12, (uint16_t)segment);
    ppg_put_u16(header + 14, 0u);
    ppg_put_u64(header + 16, start_ms);
    ppg_put_u32(header + 24, segment_limit);
    ppg_put_u32(header + 28, ppg_crc32_bytes(header, 28u));
}

int ppg_record_header_valid(const uint8_t *header)
{
    return header[0] == 'M' && header[1] == 'P' &&
           header[2] == 'R' && header[3] == '1' &&
           header[4] == PPG_RECORD_VERSION &&
           ppg_get_u16(header + 6) == PPG_RECORD_HEADER_SIZE &&
           ppg_get_u32(header + 28) == ppg_crc32_bytes(header, 28u);
}

static void ppg_record_build_footer(uint8_t *footer, uint32_t records,
                                    uint32_t raw_bytes)
{
    uint32_t i;
    for (i = 0u; i < PPG_RECORD_FOOTER_SIZE; i++) footer[i] = 0u;
    footer[0] = 'M';
    footer[1] = 'P';
    footer[2] = 'E';
    footer[3] = '1';
    ppg_put_u32(footer + 4, records);
    ppg_put_u32(footer + 8, raw_bytes);
    ppg_put_u32(footer + 12, ppg_crc32_bytes(footer, 12u));
}

int ppg_record_footer_valid(const uint8_t *footer)
{
    return footer[0] == 'M' && footer[1] == 'P' &&
           footer[2] == 'E' && footer[3] == '1' &&
           ppg_get_u32(footer + 12) == ppg_crc32_bytes(footer, 12u);
}

int32_t ppg_record_open_segment(const struct canopus_context_v1 *ctx,
                                       uint32_t start_ms)
{
    uint32_t tries = 0u;
    int32_t fd;
    uint8_t header[PPG_RECORD_HEADER_SIZE];
    int32_t rc;
    while (tries < 10000u) {
        ppg_record_file_name(ppg_state.record_capture_id,
                             ppg_state.record_segment_index,
                             ppg_state.record_file,
                             sizeof(ppg_state.record_file));
        {
            int32_t exists_rc = ctx->fs->exists
                                    ? ctx->fs->exists(ctx, ppg_state.record_file)
                                    : 0;
            if (exists_rc < 0) return exists_rc;
            if (exists_rc == 0) break;
        }
        ppg_state.record_segment_index++;
        tries++;
    }
    if (ppg_state.record_segment_index > 9999u) {
        return CANOPUS_SVC_ERR_NOSPACE;
    }
    fd = ctx->fs->open(ctx, ppg_state.record_file,
                       CANOPUS_FS_WRITE | CANOPUS_FS_CREATE | CANOPUS_FS_TRUNC);
    if (fd < 0) return fd;
    ppg_state.record_fd = fd;
    ppg_state.record_segment_bytes = 0u;
    ppg_state.record_segment_frames = 0u;
    ppg_state.record_segment_raw_bytes = 0u;
    ppg_state.record_segment_start_ms = start_ms;
    ppg_state.record_write_len = 0u;
    ppg_record_reset_history();
    ppg_record_build_header(header, ppg_state.record_capture_id,
                            ppg_state.record_segment_index,
                            (uint64_t)start_ms,
                            ppg_state.record_segment_bytes_limit);
    rc = ppg_record_direct_write(ctx, header, PPG_RECORD_HEADER_SIZE);
    if (rc < 0) {
        (void)ctx->fs->close(ctx, fd);
        ppg_state.record_fd = -1;
        return rc;
    }
    return CANOPUS_SVC_OK;
}

static int32_t ppg_record_finish_segment(const struct canopus_context_v1 *ctx,
                                         int remove_if_empty)
{
    uint8_t footer[PPG_RECORD_FOOTER_SIZE];
    int32_t rc;
    int32_t sync_rc = CANOPUS_SVC_OK;
    if (ppg_state.record_fd < 0) return CANOPUS_SVC_OK;
    rc = ppg_record_flush_buffer(ctx);
    if (rc < 0) {
        if (ppg_state.record_fd >= 0 && ctx->fs && ctx->fs->close) {
            (void)ctx->fs->close(ctx, ppg_state.record_fd);
        }
        ppg_state.record_fd = -1;
        ppg_state.record_write_len = 0u;
        return rc;
    }
    if (remove_if_empty && ppg_state.record_segment_frames == 0u) {
        uint32_t bytes = ppg_state.record_segment_bytes;
        (void)ctx->fs->close(ctx, ppg_state.record_fd);
        ppg_state.record_fd = -1;
        if (ctx->fs->remove) (void)ctx->fs->remove(ctx, ppg_state.record_file);
        ppg_state.record_total_bytes =
            bytes <= ppg_state.record_total_bytes
                ? ppg_state.record_total_bytes - bytes
                : 0u;
        ppg_state.record_segment_bytes = 0u;
        return CANOPUS_SVC_OK;
    }
    ppg_record_build_footer(footer, ppg_state.record_segment_frames,
                            ppg_state.record_segment_raw_bytes);
    rc = ppg_record_direct_write(ctx, footer, PPG_RECORD_FOOTER_SIZE);
    if (rc < 0) {
        (void)ctx->fs->close(ctx, ppg_state.record_fd);
        ppg_state.record_fd = -1;
        ppg_state.record_write_len = 0u;
        return rc;
    }
    if (ctx->fs->sync) sync_rc = ctx->fs->sync(ctx, ppg_state.record_fd);
    (void)ctx->fs->close(ctx, ppg_state.record_fd);
    ppg_state.record_fd = -1;
    ppg_state.record_segment_bytes = 0u;
    ppg_state.record_segment_frames = 0u;
    ppg_state.record_segment_raw_bytes = 0u;
    return sync_rc < 0 ? sync_rc : CANOPUS_SVC_OK;
}

static uint32_t ppg_record_rle_encode(const uint8_t *payload,
                                      const uint8_t *history,
                                      uint32_t len, uint8_t *out)
{
    uint32_t offset = 0u;
    uint32_t out_len = 0u;
    while (offset < len) {
        uint32_t run = 0u;
        uint32_t start;
        uint32_t literal = 0u;
        while (offset + run < len && run < 128u &&
               (uint8_t)(payload[offset + run] ^ history[offset + run]) == 0u) {
            run++;
        }
        if (run >= 3u) {
            out[out_len++] = (uint8_t)(run - 1u);
            offset += run;
            continue;
        }
        start = offset;
        while (offset < len && literal < 128u) {
            uint32_t zero_run = 0u;
            while (offset + zero_run < len && zero_run < 3u &&
                   (uint8_t)(payload[offset + zero_run] ^
                             history[offset + zero_run]) == 0u) {
                zero_run++;
            }
            if (zero_run >= 3u) break;
            offset++;
            literal++;
        }
        if (literal == 0u) break;
        out[out_len++] = (uint8_t)(128u + literal - 1u);
        while (start < offset) {
            out[out_len++] = (uint8_t)(payload[start] ^ history[start]);
            start++;
        }
    }
    return out_len;
}

int ppg_record_store_frame(const struct canopus_context_v1 *ctx,
                                  uint32_t frame_ms)
{
    const uint8_t *payload = ppg_state.pending_frame + PPG_FRAME_HEADER_SIZE;
    uint32_t raw_len = ppg_state.pending_payload_len;
    uint8_t topic_id = ppg_state.pending_frame[5];
    uint8_t frame_flags = ppg_state.pending_frame[6] &
                          PPG_MPP1_FLAG_CANOPUS_VIRTUAL;
    uint32_t seq = ppg_get_u32(ppg_state.pending_frame + 12);
    uint32_t delta_ms;
    uint32_t stored_len = raw_len;
    uint32_t record_len;
    uint8_t codec = PPG_RECORD_CODEC_RAW;
    struct ppg_record_history *history =
        &ppg_state.record_history[topic_id % PPG_RECORD_HISTORY_SLOTS];
    uint32_t crc;
    uint16_t write_len;
    int32_t rc;
    if (raw_len > PPG_RAW_MAX) return -1;
    if (history->valid && history->topic_id == topic_id &&
        history->frame_flags == frame_flags &&
        history->len == raw_len && raw_len > 0u) {
        uint32_t compressed = ppg_record_rle_encode(
            payload, history->data, raw_len,
            ppg_state.record_scratch + PPG_RECORD_REC_HEADER_SIZE);
        if (compressed > 0u && compressed < raw_len) {
            codec = PPG_RECORD_CODEC_XOR_RLE;
            stored_len = compressed;
        }
    }
    record_len = PPG_RECORD_REC_HEADER_SIZE + stored_len;
    if (ppg_state.record_total_bytes + ppg_state.record_write_len + record_len +
            PPG_RECORD_FOOTER_SIZE >
        ppg_state.record_max_bytes) {
        ppg_state.record_failure = PPG_RECORD_FAIL_CAPACITY;
        return 0;
    }
    if (ppg_state.record_fd >= 0 &&
        ppg_state.record_segment_bytes + ppg_state.record_write_len + record_len +
                PPG_RECORD_FOOTER_SIZE >
            ppg_state.record_segment_bytes_limit) {
        rc = ppg_record_finish_segment(ctx, 1);
        if (rc < 0) {
            ppg_state.record_failure = ppg_record_failure_for_rc(rc);
            return -1;
        }
        ppg_state.record_segment_index++;
    }
    if (ppg_state.record_fd < 0) {
        /* A new segment resets XOR history, so its first frame must be raw. */
        codec = PPG_RECORD_CODEC_RAW;
        stored_len = raw_len;
        record_len = PPG_RECORD_REC_HEADER_SIZE + stored_len;
        if (ppg_state.record_total_bytes + PPG_RECORD_HEADER_SIZE + record_len +
                PPG_RECORD_FOOTER_SIZE >
            ppg_state.record_max_bytes) {
            ppg_state.record_failure = PPG_RECORD_FAIL_CAPACITY;
            return 0;
        }
        rc = ppg_record_open_segment(ctx, frame_ms);
        if (rc < 0) {
            ppg_state.record_failure = ppg_record_failure_for_rc(rc);
            return -1;
        }
    }
    if (ppg_state.record_segment_frames == 0u) {
        delta_ms = frame_ms - ppg_state.record_segment_start_ms;
    } else {
        delta_ms = frame_ms - ppg_state.record_last_frame_ms;
    }
    ppg_state.record_scratch[0] = topic_id;
    ppg_state.record_scratch[1] = codec | frame_flags;
    ppg_put_u16(ppg_state.record_scratch + 2, (uint16_t)raw_len);
    ppg_put_u16(ppg_state.record_scratch + 4, (uint16_t)stored_len);
    ppg_put_u32(ppg_state.record_scratch + 6, seq);
    ppg_put_u32(ppg_state.record_scratch + 10, delta_ms);
    if (codec == PPG_RECORD_CODEC_RAW) {
        ppg_copy_bytes(ppg_state.record_scratch + PPG_RECORD_REC_HEADER_SIZE,
                       payload, raw_len);
    }
    crc = ppg_crc32_update(UINT32_C(0xffffffff), ppg_state.record_scratch, 14u);
    crc = ppg_crc32_update(
        crc, ppg_state.record_scratch + PPG_RECORD_REC_HEADER_SIZE, stored_len);
    ppg_put_u32(ppg_state.record_scratch + 14, crc ^ UINT32_C(0xffffffff));
    if (ppg_state.record_write_len + record_len > PPG_RECORD_WRITE_BUF_SIZE) {
        rc = ppg_record_flush_buffer(ctx);
        if (rc < 0) {
            ppg_state.record_failure = ppg_record_failure_for_rc(rc);
            return -1;
        }
    }
    write_len = ppg_state.record_write_len;
    ppg_copy_bytes(ppg_state.record_write_buf + write_len,
                   ppg_state.record_scratch, record_len);
    ppg_state.record_write_len = (uint16_t)(write_len + record_len);
    ppg_state.record_frames++;
    ppg_state.record_raw_bytes += raw_len;
    ppg_state.record_segment_frames++;
    ppg_state.record_segment_raw_bytes += raw_len;
    ppg_state.record_last_frame_ms = frame_ms;
    history->valid = 1u;
    history->topic_id = topic_id;
    history->frame_flags = frame_flags;
    history->len = (uint8_t)raw_len;
    ppg_copy_bytes(history->data, payload, raw_len);
    if (ppg_state.record_write_len >= PPG_RECORD_WRITE_BUF_SIZE / 2u) {
        rc = ppg_record_flush_buffer(ctx);
        if (rc < 0) {
            ppg_state.record_failure = ppg_record_failure_for_rc(rc);
            return -1;
        }
    }
    return 1;
}

int ppg_record_sync_if_due(const struct canopus_context_v1 *ctx,
                                  uint32_t now)
{
    int32_t rc;
    if (ppg_state.record_fd < 0) return 1;
    if ((uint32_t)(now - ppg_state.record_last_sync_ms) <
        PPG_RECORD_SYNC_INTERVAL_MS) {
        return 1;
    }
    rc = ppg_record_flush_buffer(ctx);
    if (rc >= 0 && ctx->fs->sync) rc = ctx->fs->sync(ctx, ppg_state.record_fd);
    if (rc < 0) {
        ppg_state.record_failure = ppg_record_failure_for_rc(rc);
        return 0;
    }
    ppg_state.record_last_sync_ms = now;
    return 1;
}

void ppg_record_send_progress(const struct canopus_context_v1 *ctx)
{
    struct ppg_text_buf buf;
    uint32_t now = ctx->time->monotonic_ms(ctx);
    ppg_buf_init(&buf);
    ppg_buf_puts(&buf, "RECORD_PROGRESS capture_id=");
    ppg_buf_u32(&buf, ppg_state.record_capture_id);
    ppg_buf_puts(&buf, " frames=");
    ppg_buf_u32(&buf, ppg_state.record_frames);
    ppg_buf_puts(&buf, " raw_bytes=");
    ppg_buf_u32(&buf, ppg_state.record_raw_bytes);
    ppg_buf_puts(&buf, " stored_bytes=");
    ppg_buf_u32(&buf, ppg_state.record_total_bytes + ppg_state.record_write_len);
    ppg_buf_puts(&buf, " segments=");
    ppg_buf_u32(&buf, ppg_state.record_segment_index + 1u);
    ppg_buf_puts(&buf, " elapsed_ms=");
    ppg_buf_u32(&buf, now - ppg_state.record_started_ms);
    ppg_buf_puts(&buf, " duration_ms=");
    ppg_buf_u32(&buf, ppg_state.record_duration_ms);
    ppg_buf_puts(&buf, " file=");
    ppg_buf_puts(&buf, ppg_state.record_file);
    (void)ppg_send_text(ctx, &buf);
}

void ppg_record_finish(const struct canopus_context_v1 *ctx,
                              int stopped, const char *reason, int notify)
{
    int32_t rc = ppg_record_finish_segment(ctx, 1);
    if (rc < 0 && (reason == 0 || ppg_streq(reason, "duration") ||
                   ppg_streq(reason, "stopped"))) {
        ppg_state.record_failure = ppg_record_failure_for_rc(rc);
        reason = ppg_record_failure_reason();
    }
    ppg_state.record_fd = -1;
    ppg_state.record_write_len = 0u;
    ppg_state.recording = 0u;
    if (notify) {
        struct ppg_text_buf buf;
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "RECORD_DONE capture_id=");
        ppg_buf_u32(&buf, ppg_state.record_capture_id);
        ppg_buf_puts(&buf, " frames=");
        ppg_buf_u32(&buf, ppg_state.record_frames);
        ppg_buf_puts(&buf, " raw_bytes=");
        ppg_buf_u32(&buf, ppg_state.record_raw_bytes);
        ppg_buf_puts(&buf, " stored_bytes=");
        ppg_buf_u32(&buf, ppg_state.record_total_bytes);
        ppg_buf_puts(&buf, " segments=");
        ppg_buf_u32(&buf, ppg_state.record_segment_index + 1u);
        ppg_buf_puts(&buf, " stopped=");
        ppg_buf_u32(&buf, stopped ? 1u : 0u);
        ppg_buf_puts(&buf, " reason=");
        ppg_buf_puts(&buf, reason ? reason : "unknown");
        (void)ppg_send_text(ctx, &buf);
        ppg_tx_flush(ctx, 20u);
    }
}

void ppg_start_record(
    const struct canopus_context_v1 *ctx, uint32_t duration_ms,
    uint32_t max_bytes, uint32_t segment_bytes, uint32_t capture_id,
    const uint32_t intervals_us[PPG_INTERVAL_TOPIC_COUNT], int hold_screen)
{
    if (ppg_state.capturing) {
        ppg_send_error(ctx, "busy");
        return;
    }
    if (!ppg_record_fs_ready(ctx)) {
        ppg_send_error(ctx, "fs_unavailable");
        return;
    }
    if (duration_ms != 0u) {
        if (duration_ms < PPG_RECORD_MIN_MS) duration_ms = PPG_RECORD_MIN_MS;
        if (duration_ms > PPG_RECORD_MAX_MS) duration_ms = PPG_RECORD_MAX_MS;
    }
    if (max_bytes < PPG_RECORD_MIN_MAX_BYTES) {
        max_bytes = PPG_RECORD_MIN_MAX_BYTES;
    }
    if (max_bytes > PPG_RECORD_MAX_MAX_BYTES) {
        max_bytes = PPG_RECORD_MAX_MAX_BYTES;
    }
    if (segment_bytes < PPG_RECORD_MIN_SEGMENT_BYTES) {
        segment_bytes = PPG_RECORD_MIN_SEGMENT_BYTES;
    }
    if (segment_bytes > PPG_RECORD_MAX_SEGMENT_BYTES) {
        segment_bytes = PPG_RECORD_MAX_SEGMENT_BYTES;
    }
    if (segment_bytes > max_bytes) segment_bytes = max_bytes;
    ppg_state.record_duration_ms = duration_ms;
    ppg_state.record_max_bytes = max_bytes;
    ppg_state.record_segment_bytes_limit = segment_bytes;
    ppg_start_capture(ctx, 1, 0u, 10000u, capture_id, intervals_us, 1,
                      hold_screen, 1);
}
