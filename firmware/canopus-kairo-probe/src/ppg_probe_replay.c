#include "ppg_internal.h"

/* Raw probe capture replay. */

void ppg_probe_stop_replay(const struct canopus_context_v1 *ctx,
                                  const char *reason)
{
    if (ctx && ctx->fs && ctx->fs->close && ppg_state.probe_replay_fd >= 0) {
        (void)ctx->fs->close(ctx, ppg_state.probe_replay_fd);
    }
    ppg_state.probe_replay_fd = -1;
    ppg_state.probe_replay_pending_len = 0u;
    ppg_state.replaying = 0u;
    ppg_state.capturing = 0u;
    ppg_state.continuous = 0u;
    ppg_state.hold_screen = 0u;
    ppg_stop_timer();
    ppg_release_wake_lock();
    if (reason) {
        struct ppg_text_buf buf;
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "PROBE_REPLAY_DONE capture_id=");
        ppg_buf_u32(&buf, ppg_state.capture_id);
        ppg_buf_puts(&buf, " bytes=");
        ppg_buf_u32(&buf, ppg_state.probe_replay_bytes);
        ppg_buf_puts(&buf, " frames=");
        ppg_buf_u32(&buf, ppg_state.probe_replay_frames);
        ppg_buf_puts(&buf, " file_bytes=");
        ppg_buf_u32(&buf, ppg_state.probe_file_bytes);
        ppg_buf_puts(&buf, " reason=");
        ppg_buf_puts(&buf, reason);
        (void)ppg_send_text(ctx, &buf);
        ppg_tx_flush(ctx, 10u);
    }
}

int ppg_probe_start_replay(const struct canopus_context_v1 *ctx)
{
    int32_t fd = ctx->fs->open(ctx, PPG_PROBE_FILE_NAME, CANOPUS_FS_READ);
    if (fd < 0 || ppg_state.probe_file_frames == 0u) {
        if (fd >= 0) (void)ctx->fs->close(ctx, fd);
        ppg_state.capturing = 0u;
        ppg_state.hold_screen = 0u;
        ppg_stop_timer();
        ppg_release_wake_lock();
        {
            struct ppg_text_buf buf;
            ppg_buf_init(&buf);
            ppg_buf_puts(&buf, "PROBE_REPLAY_DONE capture_id=");
            ppg_buf_u32(&buf, ppg_state.capture_id);
            ppg_buf_puts(&buf, " bytes=0 frames=0 file_bytes=");
            ppg_buf_u32(&buf, ppg_state.probe_file_bytes);
            ppg_buf_puts(&buf, fd < 0 ? " reason=open_failed" : " reason=empty");
            (void)ppg_send_text(ctx, &buf);
            ppg_tx_flush(ctx, 10u);
        }
        return 0;
    }
    ppg_state.probe_replay_fd = fd;
    ppg_state.probe_replay_bytes = 0u;
    ppg_state.probe_replay_frames = 0u;
    ppg_state.probe_replay_pending_len = 0u;
    ppg_state.probe_replay_last_progress_ms = ctx->time->monotonic_ms(ctx);
    ppg_state.replaying = 1u;
    ppg_state.capturing = 1u;
    {
        struct ppg_text_buf buf;
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "PROBE_REPLAY_START capture_id=");
        ppg_buf_u32(&buf, ppg_state.capture_id);
        ppg_buf_puts(&buf, " file_bytes=");
        ppg_buf_u32(&buf, ppg_state.probe_file_bytes);
        ppg_buf_puts(&buf, " frames=");
        ppg_buf_u32(&buf, ppg_state.probe_file_frames);
        (void)ppg_send_text(ctx, &buf);
        ppg_tx_flush(ctx, 10u);
    }
    return 1;
}

void ppg_probe_replay_tick(const struct canopus_context_v1 *ctx,
                                  uint32_t now)
{
    uint32_t sent = 0u;
    while (sent < PPG_PROBE_REPLAY_PER_TICK) {
        int32_t rc;
        uint16_t payload_len;
        uint32_t frame_len;
        if (ppg_state.probe_replay_pending_len > 0u) {
            frame_len = ppg_state.probe_replay_pending_len;
        } else {
            int header_rc = ppg_probe_fs_read_exact(
                ctx, ppg_state.probe_replay_fd, ppg_state.pending_frame,
                PPG_FRAME_HEADER_SIZE, 1);
            if (header_rc == 0) {
                ppg_probe_stop_replay(ctx, "done");
                return;
            }
            if (header_rc < 0 || ppg_state.pending_frame[0] != 'M' ||
                ppg_state.pending_frame[1] != 'P' ||
                ppg_state.pending_frame[2] != 'P' ||
                ppg_state.pending_frame[3] != '1') {
                ppg_probe_stop_replay(ctx, "bad_file");
                return;
            }
            payload_len = (uint16_t)((uint16_t)ppg_state.pending_frame[24] |
                                     ((uint16_t)ppg_state.pending_frame[25] << 8u));
            if (payload_len > PPG_RAW_MAX) {
                ppg_probe_stop_replay(ctx, "bad_frame");
                return;
            }
            frame_len = PPG_FRAME_HEADER_SIZE + payload_len;
            if (payload_len > 0u &&
                ppg_probe_fs_read_exact(
                    ctx, ppg_state.probe_replay_fd,
                    ppg_state.pending_frame + PPG_FRAME_HEADER_SIZE,
                    payload_len, 0) != 1) {
                ppg_probe_stop_replay(ctx, "short_file");
                return;
            }
        }
        rc = ctx->connect->send(ctx, CANOPUS_CONNECT_BINARY,
                                ppg_state.pending_frame, frame_len);
        if (rc == CANOPUS_SVC_ERR_BUSY) {
            ppg_state.probe_replay_pending_len = (uint16_t)frame_len;
            ppg_state.probe_replay_last_progress_ms = now;
            return;
        }
        if (rc != CANOPUS_SVC_OK) {
            ppg_probe_stop_replay(ctx, "send_error");
            return;
        }
        ppg_state.probe_replay_bytes += frame_len;
        ppg_state.probe_replay_frames++;
        ppg_state.probe_replay_pending_len = 0u;
        sent++;
    }
    if ((uint32_t)(now - ppg_state.probe_replay_last_progress_ms) >= 5000u) {
        struct ppg_text_buf buf;
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "PROBE_REPLAY_PROGRESS capture_id=");
        ppg_buf_u32(&buf, ppg_state.capture_id);
        ppg_buf_puts(&buf, " bytes=");
        ppg_buf_u32(&buf, ppg_state.probe_replay_bytes);
        ppg_buf_puts(&buf, " frames=");
        ppg_buf_u32(&buf, ppg_state.probe_replay_frames);
        ppg_buf_puts(&buf, " file_bytes=");
        ppg_buf_u32(&buf, ppg_state.probe_file_bytes);
        (void)ppg_send_text(ctx, &buf);
        ppg_state.probe_replay_last_progress_ms = now;
    }
}
