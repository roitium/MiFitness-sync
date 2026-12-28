#include "ppg_internal.h"

/* Canopus module entry point and lifecycle. */

struct ppg_state ppg_state;

static void ppg_reset_state(void)
{
    ppg_state.ctx = 0;
    ppg_state.timer_id = -1;
    ppg_state.wake_lock = -1;
    ppg_state.device_wake_lock = -1;
    ppg_state.audio_wake_lock = -1;
    ppg_state.bg_rc = CANOPUS_SVC_ERR_UNSUPPORTED;
    ppg_state.tx_head = 0u;
    ppg_state.tx_tail = 0u;
    ppg_state.tx_count = 0u;
    ppg_state.seq = 0u;
    ppg_state.capture_id = 0u;
    ppg_state.duration_ms = PPG_DEFAULT_DURATION_MS;
    ppg_state.started_ms = 0u;
    ppg_state.last_progress_ms = 0u;
    ppg_state.next_topic = 0u;
    ppg_state.pending_topic = 0u;
    ppg_state.pending_payload_len = 0u;
    ppg_state.pending_len = 0u;
    ppg_state.plan_frames = 0u;
    ppg_state.plan_bytes = 0u;
    ppg_state.plan_busy = 0u;
    ppg_state.plan_lost = 0u;
    ppg_state.power_valid = 0u;
    ppg_state.opened_count = 0u;
    ppg_state.capturing = 0u;
    ppg_state.continuous = 0u;
    ppg_state.hold_screen = 0u;
    ppg_state.selected_only = 0u;
    ppg_state.discovery_fallback = 1u;
    ppg_state.pending_valid = 0u;
    ppg_state.timer_running = 0u;
    ppg_state.probing = 0u;
    ppg_state.replaying = 0u;
    ppg_state.probe_node_count = 0u;
    ppg_state.probe_started_ms = 0u;
    ppg_state.probe_duration_ms = PPG_PROBE_DEFAULT_MS;
    ppg_state.probe_batch_ms = 0u;
    ppg_state.probe_batch_deadline_ms = 0u;
    ppg_state.probe_batch_index = 0u;
    ppg_state.probe_total_batches = 0u;
    ppg_state.probe_completed = 0u;
    ppg_state.probe_opened_total = 0u;
    ppg_state.probe_data_total = 0u;
    ppg_state.probe_bytes_total = 0u;
    ppg_state.probe_last_progress_ms = 0u;
    ppg_state.probe_file_bytes = 0u;
    ppg_state.probe_file_frames = 0u;
    ppg_state.probe_replay_bytes = 0u;
    ppg_state.probe_replay_frames = 0u;
    ppg_state.probe_replay_last_progress_ms = 0u;
    ppg_state.probe_file_fd = -1;
    ppg_state.probe_replay_fd = -1;
    ppg_state.probe_write_len = 0u;
    ppg_state.probe_replay_pending_len = 0u;
    ppg_state.record_capture_id = 0u;
    ppg_state.record_duration_ms = PPG_RECORD_DEFAULT_MS;
    ppg_state.record_max_bytes = PPG_RECORD_DEFAULT_MAX_BYTES;
    ppg_state.record_segment_bytes_limit = PPG_RECORD_DEFAULT_SEGMENT_BYTES;
    ppg_state.record_started_ms = 0u;
    ppg_state.record_total_bytes = 0u;
    ppg_state.record_raw_bytes = 0u;
    ppg_state.record_frames = 0u;
    ppg_state.record_segment_index = 0u;
    ppg_state.record_segment_bytes = 0u;
    ppg_state.record_segment_frames = 0u;
    ppg_state.record_segment_raw_bytes = 0u;
    ppg_state.record_segment_start_ms = 0u;
    ppg_state.record_last_frame_ms = 0u;
    ppg_state.record_last_sync_ms = 0u;
    ppg_state.record_replay_bytes = 0u;
    ppg_state.record_replay_total_bytes = 0u;
    ppg_state.record_replay_file_bytes = 0u;
    ppg_state.record_replay_offset = 0u;
    ppg_state.record_replay_files = 0u;
    ppg_state.record_replay_last_progress_ms = 0u;
    ppg_state.record_replay_capture_id = 0u;
    ppg_state.record_replay_segment = 0u;
    ppg_state.record_write_len = 0u;
    ppg_state.record_replay_pending_len = 0u;
    ppg_state.record_fd = -1;
    ppg_state.record_replay_fd = -1;
    ppg_state.record_file[0] = '\0';
    ppg_state.record_replay_file[0] = '\0';
    ppg_state.recording = 0u;
    ppg_state.record_replaying = 0u;
    ppg_state.record_replay_by_capture = 0u;
    ppg_state.record_failure = PPG_RECORD_FAIL_NONE;
    ppg_record_reset_history();
    ppg_probe_reset_nodes();
    ppg_reset_topics();
    ppg_sleep_reset();
    ppg_audio_reset();
}

static void ppg_cleanup(void)
{
    const struct canopus_context_v1 *ctx = ppg_state.ctx;
    ppg_audio_cleanup(ctx);
    ppg_device_cleanup(ctx);
    ppg_finish_plan(ctx, 0, "cleanup", 0);
    if (ctx && ctx->fs && ctx->fs->close) {
        if (ppg_state.probe_file_fd >= 0) {
            (void)ctx->fs->close(ctx, ppg_state.probe_file_fd);
        }
        if (ppg_state.probe_replay_fd >= 0) {
            (void)ctx->fs->close(ctx, ppg_state.probe_replay_fd);
        }
        if (ppg_state.record_fd >= 0) {
            (void)ctx->fs->close(ctx, ppg_state.record_fd);
        }
        if (ppg_state.record_replay_fd >= 0) {
            (void)ctx->fs->close(ctx, ppg_state.record_replay_fd);
        }
    }
    ppg_state.probe_file_fd = -1;
    ppg_state.probe_replay_fd = -1;
    ppg_state.record_fd = -1;
    ppg_state.record_replay_fd = -1;
    ppg_state.tx_head = 0u;
    ppg_state.tx_tail = 0u;
    ppg_state.tx_count = 0u;
    if (ctx && ctx->connect && ctx->connect->listen) {
        (void)ctx->connect->listen(ctx, 0, 0);
    }
    if (ctx && ctx->time && ctx->time->timer_destroy && ppg_state.timer_id >= 0) {
        (void)ctx->time->timer_destroy(ctx, ppg_state.timer_id);
    }
    ppg_state.timer_id = -1;
    ppg_state.ctx = 0;
}

static int32_t ppg_prepare(const struct canopus_context_v1 *ctx)
{
    (void)ctx;
    ppg_reset_state();
    return 0;
}

static int32_t ppg_activate(const struct canopus_context_v1 *ctx)
{
    if (!ctx || !canopus_services_has(ctx, CANOPUS_SVC_CONNECT, 1u) ||
        !ctx->connect || !ctx->connect->listen || !ctx->connect->send) {
        return CANOPUS_SVC_ERR_UNSUPPORTED;
    }
    if (!canopus_services_has(ctx, CANOPUS_SVC_TIME, 1u) ||
        !ctx->time || !ctx->time->timer_create || !ctx->time->timer_start) {
        return CANOPUS_SVC_ERR_UNSUPPORTED;
    }
    ppg_state.ctx = ctx;
    if (ctx->connect->listen(ctx, ppg_on_connect, 0) != CANOPUS_SVC_OK) {
        ppg_state.ctx = 0;
        return CANOPUS_SVC_ERR_IO;
    }
    /* Keep the background timer running while idle so multi-step haptics can
     * be scheduled even when the screen is off. */
    {
        const char *stage = "";
        int32_t background_rc = CANOPUS_SVC_OK;
        (void)ppg_ensure_timer(ctx, &stage, &background_rc);
    }
    ppg_device_activate(ctx);
    ppg_send_ready(ctx);
    return 0;
}

static int32_t ppg_deactivate(const struct canopus_context_v1 *ctx)
{
    (void)ctx;
    ppg_cleanup();
    return 0;
}

static int32_t ppg_stop(const struct canopus_context_v1 *ctx)
{
    (void)ctx;
    ppg_cleanup();
    return 0;
}

static int32_t ppg_query(struct canopus_status_writer_v1 *writer)
{
    (void)writer;
    return 0;
}

static const struct canopus_module_descriptor_v1 s_descriptor = {
    sizeof(struct canopus_module_descriptor_v1),
    CANOPUS_ABI_MAJOR,
    CANOPUS_ABI_MINOR,
    CANOPUS_FLAG_HAS_NATIVE_APP | CANOPUS_FLAG_REGISTERS_LAUNCHER_ENTRY |
        CANOPUS_FLAG_APP_UNREGISTER_REBOOT_REQUIRED,
    PPG_MODULE_ID,
    PPG_MODULE_VERSION,
    "",
    "xiaomi-band-10-pro-3.101.043",
    ppg_prepare,
    ppg_activate,
    ppg_deactivate,
    ppg_stop,
    ppg_query,
    0,
    ppg_notify_page_publish_stage,
};

CANOPUS_MODULE_ENTRY(s_descriptor)

