#include "ppg_internal.h"

/* Recorded segment replay. */

static uint32_t ppg_record_replay_capture_size(
    const struct canopus_context_v1 *ctx, uint32_t capture_id)
{
    uint32_t total = 0u;
    uint32_t segment;
    for (segment = 0u; segment < 10000u; segment++) {
        char path[PPG_RECORD_NAME_MAX];
        struct canopus_fs_stat stat;
        int32_t rc;
        ppg_record_file_name(capture_id, segment, path, sizeof(path));
        if (!ctx->fs->stat) break;
        rc = ctx->fs->stat(ctx, path, &stat);
        if (rc < 0) break;
        total += stat.size;
    }
    return total;
}

static int ppg_record_replay_open_next(const struct canopus_context_v1 *ctx)
{
    char path[PPG_RECORD_NAME_MAX];
    uint8_t header[PPG_RECORD_HEADER_SIZE];
    struct canopus_fs_stat stat;
    int32_t fd;
    uint32_t capture_id;
    uint32_t segment;
    if (ppg_state.record_replay_by_capture) {
        uint32_t tries = 0u;
        for (;;) {
            ppg_record_file_name(ppg_state.record_replay_capture_id,
                                 ppg_state.record_replay_segment,
                                 path, sizeof(path));
            fd = ctx->fs->open(ctx, path, CANOPUS_FS_READ);
            if (fd >= 0) break;
            if (fd == CANOPUS_SVC_ERR_NOTFOUND || tries > 0u) return 0;
            return -1;
        }
        ppg_copy_string(ppg_state.record_replay_file,
                        sizeof(ppg_state.record_replay_file), path);
    } else {
        ppg_copy_string(path, sizeof(path), ppg_state.record_replay_file);
        fd = ctx->fs->open(ctx, path, CANOPUS_FS_READ);
        if (fd < 0) return -1;
    }
    if (ppg_probe_fs_read_exact(ctx, fd, header, PPG_RECORD_HEADER_SIZE, 0) != 1 ||
        !ppg_record_header_valid(header) ||
        ppg_get_u16(header + 12) > 9999u) {
        (void)ctx->fs->close(ctx, fd);
        return -1;
    }
    capture_id = ppg_get_u32(header + 8);
    segment = ppg_get_u16(header + 12);
    if (ppg_state.record_replay_by_capture &&
        capture_id != ppg_state.record_replay_capture_id) {
        (void)ctx->fs->close(ctx, fd);
        return -1;
    }
    if (ctx->fs->stat && ctx->fs->stat(ctx, path, &stat) < 0) {
        (void)ctx->fs->close(ctx, fd);
        return -1;
    }
    if (ctx->fs->seek(ctx, fd, 0, CANOPUS_FS_SEEK_SET) != 0) {
        (void)ctx->fs->close(ctx, fd);
        return -1;
    }
    ppg_state.record_replay_fd = fd;
    ppg_state.record_replay_capture_id = capture_id;
    ppg_state.record_replay_segment = (uint16_t)segment;
    ppg_state.record_replay_file_bytes = stat.size;
    ppg_state.record_replay_offset = 0u;
    ppg_state.record_replay_pending_len = 0u;
    return 1;
}

static void ppg_record_replay_announce_file(
    const struct canopus_context_v1 *ctx)
{
    struct ppg_text_buf buf;
    ppg_buf_init(&buf);
    ppg_buf_puts(&buf, "RECORD_REPLAY_FILE capture_id=");
    ppg_buf_u32(&buf, ppg_state.record_replay_capture_id);
    ppg_buf_puts(&buf, " segment=");
    ppg_buf_u32(&buf, ppg_state.record_replay_segment);
    ppg_buf_puts(&buf, " file=");
    ppg_buf_puts(&buf, ppg_state.record_replay_file);
    ppg_buf_puts(&buf, " bytes=");
    ppg_buf_u32(&buf, ppg_state.record_replay_file_bytes);
    (void)ppg_send_text(ctx, &buf);
}

void ppg_record_stop_replay(const struct canopus_context_v1 *ctx,
                                   const char *reason)
{
    if (ctx && ctx->fs && ctx->fs->close && ppg_state.record_replay_fd >= 0) {
        (void)ctx->fs->close(ctx, ppg_state.record_replay_fd);
    }
    ppg_state.record_replay_fd = -1;
    ppg_state.record_replay_pending_len = 0u;
    ppg_state.record_replaying = 0u;
    ppg_state.replaying = 0u;
    ppg_state.capturing = 0u;
    ppg_state.continuous = 0u;
    ppg_state.hold_screen = 0u;
    ppg_stop_timer();
    ppg_release_wake_lock();
    if (reason) {
        struct ppg_text_buf buf;
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "RECORD_REPLAY_DONE capture_id=");
        ppg_buf_u32(&buf, ppg_state.record_replay_capture_id);
        ppg_buf_puts(&buf, " files=");
        ppg_buf_u32(&buf, ppg_state.record_replay_files);
        ppg_buf_puts(&buf, " bytes=");
        ppg_buf_u32(&buf, ppg_state.record_replay_bytes);
        ppg_buf_puts(&buf, " total_bytes=");
        ppg_buf_u32(&buf, ppg_state.record_replay_total_bytes);
        ppg_buf_puts(&buf, " reason=");
        ppg_buf_puts(&buf, reason);
        (void)ppg_send_text(ctx, &buf);
        ppg_tx_flush(ctx, 20u);
    }
}

void ppg_record_start_replay(const struct canopus_context_v1 *ctx,
                                    uint32_t capture_id, const char *file_name)
{
    const char *stage = "timer";
    int32_t rc;
    int32_t background_rc = CANOPUS_SVC_OK;
    int opened;
    if (ppg_state.capturing) {
        ppg_send_error(ctx, "busy");
        return;
    }
    if (!ppg_record_fs_ready(ctx)) {
        ppg_send_error(ctx, "fs_unavailable");
        return;
    }
    rc = ppg_ensure_timer(ctx, &stage, &background_rc);
    if (rc < 0) {
        ppg_send_timer_error(ctx, stage, rc, ppg_state.timer_id, background_rc);
        ppg_tx_flush(ctx, 20u);
        return;
    }
    ppg_state.record_replay_capture_id = capture_id;
    ppg_state.record_replay_segment = 0u;
    ppg_state.record_replay_file[0] = '\0';
    ppg_state.record_replay_fd = -1;
    ppg_state.record_replay_bytes = 0u;
    ppg_state.record_replay_total_bytes = 0u;
    ppg_state.record_replay_file_bytes = 0u;
    ppg_state.record_replay_offset = 0u;
    ppg_state.record_replay_files = 0u;
    ppg_state.record_replay_pending_len = 0u;
    ppg_state.record_replay_by_capture = file_name ? 0u : 1u;
    if (file_name) {
        ppg_copy_string(ppg_state.record_replay_file,
                        sizeof(ppg_state.record_replay_file), file_name);
    }
    opened = ppg_record_replay_open_next(ctx);
    if (opened <= 0) {
        struct ppg_text_buf buf;
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "RECORD_REPLAY_DONE capture_id=");
        ppg_buf_u32(&buf, capture_id);
        ppg_buf_puts(&buf, " files=0 bytes=0 total_bytes=0 reason=");
        ppg_buf_puts(&buf, opened < 0 ? "open_failed" : "empty");
        (void)ppg_send_text(ctx, &buf);
        ppg_tx_flush(ctx, 20u);
        return;
    }
    ppg_state.record_replay_total_bytes =
        file_name ? ppg_state.record_replay_file_bytes
                  : ppg_record_replay_capture_size(ctx, capture_id);
    ppg_state.record_replay_last_progress_ms = ctx->time->monotonic_ms(ctx);
    ppg_state.replaying = 1u;
    ppg_state.record_replaying = 1u;
    ppg_state.capturing = 1u;
    ppg_state.continuous = 1u;
    ppg_state.hold_screen = 0u;
    {
        struct ppg_text_buf buf;
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "RECORD_REPLAY_START capture_id=");
        ppg_buf_u32(&buf, ppg_state.record_replay_capture_id);
        ppg_buf_puts(&buf, " bytes=");
        ppg_buf_u32(&buf, ppg_state.record_replay_total_bytes);
        (void)ppg_send_text(ctx, &buf);
        ppg_tx_flush(ctx, 20u);
    }
    ppg_record_replay_announce_file(ctx);
}

void ppg_record_replay_tick(const struct canopus_context_v1 *ctx,
                                   uint32_t now)
{
    uint32_t sent = 0u;
    while (sent < PPG_RECORD_REPLAY_PER_TICK) {
        int32_t rc;
        uint32_t remaining;
        uint16_t chunk_len;
        uint32_t transfer_len;
        int last_chunk;
        if (ppg_state.record_replay_fd < 0) {
            int opened = ppg_record_replay_open_next(ctx);
            if (opened <= 0) {
                ppg_record_stop_replay(
                    ctx, opened < 0 ? "open_failed" : "done");
                return;
            }
            ppg_record_replay_announce_file(ctx);
        }
        if (ppg_state.record_replay_pending_len == 0u) {
            remaining = ppg_state.record_replay_file_bytes -
                        ppg_state.record_replay_offset;
            if (remaining == 0u) {
                (void)ctx->fs->close(ctx, ppg_state.record_replay_fd);
                ppg_state.record_replay_fd = -1;
                ppg_state.record_replay_files++;
                if (!ppg_state.record_replay_by_capture) {
                    ppg_record_stop_replay(ctx, "done");
                    return;
                }
                ppg_state.record_replay_segment++;
                continue;
            }
            chunk_len = remaining > PPG_RECORD_TRANSFER_CHUNK
                            ? PPG_RECORD_TRANSFER_CHUNK
                            : (uint16_t)remaining;
            if (ppg_probe_fs_read_exact(
                    ctx, ppg_state.record_replay_fd,
                    ppg_state.pending_frame + PPG_RECORD_TRANSFER_HEADER_SIZE,
                    chunk_len, 0) != 1) {
                ppg_record_stop_replay(ctx, "read_error");
                return;
            }
            last_chunk = chunk_len == remaining;
            ppg_state.pending_frame[0] = 'M';
            ppg_state.pending_frame[1] = 'R';
            ppg_state.pending_frame[2] = 'T';
            ppg_state.pending_frame[3] = '1';
            ppg_state.pending_frame[4] = 1u;
            ppg_state.pending_frame[5] = last_chunk ? 1u : 0u;
            ppg_put_u16(ppg_state.pending_frame + 6,
                        PPG_RECORD_TRANSFER_HEADER_SIZE);
            ppg_put_u32(ppg_state.pending_frame + 8,
                        ppg_state.record_replay_capture_id);
            ppg_put_u16(ppg_state.pending_frame + 12,
                        ppg_state.record_replay_segment);
            ppg_put_u16(ppg_state.pending_frame + 14, 0u);
            ppg_put_u32(ppg_state.pending_frame + 16,
                        ppg_state.record_replay_offset);
            ppg_put_u32(ppg_state.pending_frame + 20,
                        ppg_state.record_replay_file_bytes);
            ppg_put_u16(ppg_state.pending_frame + 24, chunk_len);
            ppg_put_u16(ppg_state.pending_frame + 26, 0u);
            ppg_put_u32(
                ppg_state.pending_frame + 28,
                ppg_crc32_bytes(
                    ppg_state.pending_frame + PPG_RECORD_TRANSFER_HEADER_SIZE,
                    chunk_len));
            ppg_state.record_replay_pending_len =
                (uint16_t)(PPG_RECORD_TRANSFER_HEADER_SIZE + chunk_len);
        }
        transfer_len = ppg_state.record_replay_pending_len;
        chunk_len = ppg_get_u16(ppg_state.pending_frame + 24);
        rc = ctx->connect->send(ctx, CANOPUS_CONNECT_BINARY,
                                ppg_state.pending_frame, transfer_len);
        if (rc == CANOPUS_SVC_ERR_BUSY) {
            ppg_state.record_replay_last_progress_ms = now;
            return;
        }
        if (rc != CANOPUS_SVC_OK) {
            ppg_record_stop_replay(ctx, "send_error");
            return;
        }
        ppg_state.record_replay_offset += chunk_len;
        ppg_state.record_replay_bytes += chunk_len;
        ppg_state.record_replay_pending_len = 0u;
        sent++;
        if (ppg_state.record_replay_offset >=
            ppg_state.record_replay_file_bytes) {
            (void)ctx->fs->close(ctx, ppg_state.record_replay_fd);
            ppg_state.record_replay_fd = -1;
            ppg_state.record_replay_files++;
            if (!ppg_state.record_replay_by_capture) {
                ppg_record_stop_replay(ctx, "done");
                return;
            }
            ppg_state.record_replay_segment++;
        }
    }
    if ((uint32_t)(now - ppg_state.record_replay_last_progress_ms) >= 5000u) {
        struct ppg_text_buf buf;
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "RECORD_REPLAY_PROGRESS capture_id=");
        ppg_buf_u32(&buf, ppg_state.record_replay_capture_id);
        ppg_buf_puts(&buf, " bytes=");
        ppg_buf_u32(&buf, ppg_state.record_replay_bytes);
        ppg_buf_puts(&buf, " total_bytes=");
        ppg_buf_u32(&buf, ppg_state.record_replay_total_bytes);
        ppg_buf_puts(&buf, " files=");
        ppg_buf_u32(&buf, ppg_state.record_replay_files);
        ppg_buf_puts(&buf, " file=");
        ppg_buf_puts(&buf, ppg_state.record_replay_file);
        (void)ppg_send_text(ctx, &buf);
        ppg_state.record_replay_last_progress_ms = now;
    }
}
