#include "ppg_internal.h"

/* Raw probe capture mode over /dev/uorb. */

static void ppg_probe_close_nodes(void)
{
    uint32_t i;
    for (i = 0u; i < ppg_state.probe_node_count; i++) {
        if (ppg_state.probe_nodes[i].fd >= 0) {
            (void)canopus_fw_close(ppg_state.probe_nodes[i].fd);
        }
        ppg_state.probe_nodes[i].fd = -1;
    }
}

void ppg_probe_reset_nodes(void)
{
    uint32_t i;
    ppg_probe_close_nodes();
    ppg_state.probe_node_count = 0u;
    for (i = 0u; i < PPG_PROBE_MAX_NODES; i++) {
        struct ppg_probe_node *node = &ppg_state.probe_nodes[i];
        node->name[0] = '\0';
        node->id = 0u;
        node->fd = -1;
        node->open_rc = PPG_PROBE_UNPROBED;
        node->reads = 0u;
        node->bytes = 0u;
        node->stale_bytes = 0u;
        node->errors = 0u;
        node->reported = 0u;
    }
}

static int ppg_probe_name_exists(const char *name)
{
    uint32_t i;
    for (i = 0u; i < ppg_state.probe_node_count; i++) {
        if (ppg_streq(ppg_state.probe_nodes[i].name, name)) return 1;
    }
    return 0;
}

static int ppg_probe_collect_nodes(const struct canopus_context_v1 *ctx)
{
    void *dir;
    if (!ctx || !canopus_services_has(ctx, CANOPUS_SVC_FS, 1u) ||
        !ctx->fs || !ctx->fs->opendir || !ctx->fs->readdir ||
        !ctx->fs->closedir) {
        return 0;
    }
    ppg_probe_reset_nodes();
    dir = ctx->fs->opendir(ctx, PPG_UORB_DIR);
    if (!dir) return 0;
    for (;;) {
        struct canopus_fs_dirent entry;
        char token[PPG_NAME_MAX];
        struct ppg_probe_node *node;
        int32_t rc = ctx->fs->readdir(ctx, dir, &entry);
        if (rc == 1) break;
        if (rc < 0) break;
        if (entry.name[0] == '\0' ||
            (entry.name[0] == '.' &&
             (entry.name[1] == '\0' ||
              (entry.name[1] == '.' && entry.name[2] == '\0')))) {
            continue;
        }
        ppg_copy_token(token, sizeof(token), entry.name);
        if (token[0] == '\0' || ppg_probe_name_exists(token)) continue;
        if (ppg_state.probe_node_count >= PPG_PROBE_MAX_NODES) break;
        node = &ppg_state.probe_nodes[ppg_state.probe_node_count];
        ppg_copy_string(node->name, sizeof(node->name), token);
        node->id = (uint8_t)(PPG_PROBE_TOPIC_ID_BASE + ppg_state.probe_node_count);
        node->fd = -1;
        ppg_state.probe_node_count++;
    }
    (void)ctx->fs->closedir(ctx, dir);
    return (int)ppg_state.probe_node_count;
}

static void ppg_probe_path(const char *name, char *path, uint32_t path_size)
{
    uint32_t base;
    ppg_copy_string(path, path_size, PPG_UORB_DIR "/");
    base = ppg_strlen(path);
    ppg_copy_string(path + base, path_size - base, name);
}

static int ppg_probe_fs_ready(const struct canopus_context_v1 *ctx)
{
    return ctx && canopus_services_has(ctx, CANOPUS_SVC_FS, 1u) &&
           ctx->fs && ctx->fs->open && ctx->fs->read && ctx->fs->write &&
           ctx->fs->close && ctx->fs->opendir && ctx->fs->readdir &&
           ctx->fs->closedir;
}

static int ppg_probe_fs_write_all(const struct canopus_context_v1 *ctx,
                                  int32_t fd, const uint8_t *data, uint32_t len)
{
    uint32_t offset = 0u;
    while (offset < len) {
        int32_t rc = ctx->fs->write(ctx, fd, data + offset, len - offset);
        if (rc <= 0) return 0;
        offset += (uint32_t)rc;
    }
    return 1;
}

int ppg_probe_fs_read_exact(const struct canopus_context_v1 *ctx,
                                   int32_t fd, uint8_t *data, uint32_t len,
                                   int allow_eof)
{
    uint32_t offset = 0u;
    while (offset < len) {
        int32_t rc = ctx->fs->read(ctx, fd, data + offset, len - offset);
        if (rc > 0) {
            offset += (uint32_t)rc;
            continue;
        }
        if (rc == 0) return (offset == 0u && allow_eof) ? 0 : -1;
        return -1;
    }
    return 1;
}

static int ppg_probe_flush_file(const struct canopus_context_v1 *ctx)
{
    if (ppg_state.probe_write_len == 0u) return 1;
    if (ppg_state.probe_file_fd < 0 ||
        !ppg_probe_fs_write_all(ctx, ppg_state.probe_file_fd,
                                ppg_state.probe_write_buf,
                                ppg_state.probe_write_len)) {
        return 0;
    }
    ppg_state.probe_file_bytes += ppg_state.probe_write_len;
    ppg_state.probe_write_len = 0u;
    return 1;
}

static int ppg_probe_store_frame(const struct canopus_context_v1 *ctx,
                                 const struct ppg_probe_node *node,
                                 const uint8_t *payload, uint32_t payload_len,
                                 uint32_t now_ms)
{
    uint32_t frame_len;
    uint32_t buffered;
    ppg_build_frame_from(ppg_state.seq, now_ms, node->id, payload, payload_len);
    frame_len = ppg_state.pending_len;
    buffered = ppg_state.probe_file_bytes + ppg_state.probe_write_len;
    if (buffered + frame_len > PPG_PROBE_FILE_MAX_BYTES) return 0;
    if (ppg_state.probe_write_len + frame_len > sizeof(ppg_state.probe_write_buf)) {
        if (!ppg_probe_flush_file(ctx)) return 0;
    }
    ppg_copy_bytes(ppg_state.probe_write_buf + ppg_state.probe_write_len,
                   ppg_state.pending_frame, frame_len);
    ppg_state.probe_write_len = (uint16_t)(ppg_state.probe_write_len + frame_len);
    ppg_state.seq++;
    ppg_state.probe_file_frames++;
    if (ppg_state.probe_write_len >= PPG_PROBE_WRITE_BUF_SIZE / 2u) {
        if (!ppg_probe_flush_file(ctx)) return 0;
    }
    return 1;
}

static void ppg_probe_send_progress(const struct canopus_context_v1 *ctx)
{
    struct ppg_text_buf buf;
    uint32_t opened = 0u;
    uint32_t data = 0u;
    uint32_t bytes = 0u;
    uint32_t i;
    for (i = 0u; i < ppg_state.probe_node_count; i++) {
        struct ppg_probe_node *node = &ppg_state.probe_nodes[i];
        uint32_t node_bytes = node->bytes + node->stale_bytes;
        if (node->open_rc >= 0) opened++;
        if (node_bytes > 0u) {
            data++;
            bytes += node_bytes;
        }
    }
    ppg_buf_init(&buf);
    ppg_buf_puts(&buf, "PROBE_PROGRESS capture_id=");
    ppg_buf_u32(&buf, ppg_state.capture_id);
    ppg_buf_puts(&buf, " completed=");
    ppg_buf_u32(&buf, ppg_state.probe_completed);
    ppg_buf_puts(&buf, " nodes=");
    ppg_buf_u32(&buf, ppg_state.probe_node_count);
    ppg_buf_puts(&buf, " opened=");
    ppg_buf_u32(&buf, opened);
    ppg_buf_puts(&buf, " data=");
    ppg_buf_u32(&buf, data);
    ppg_buf_puts(&buf, " bytes=");
    ppg_buf_u32(&buf, bytes);
    ppg_buf_puts(&buf, " file_bytes=");
    ppg_buf_u32(&buf, ppg_state.probe_file_bytes + ppg_state.probe_write_len);
    ppg_buf_puts(&buf, " frames=");
    ppg_buf_u32(&buf, ppg_state.probe_file_frames);
    (void)ppg_send_text(ctx, &buf);
}

static int ppg_probe_drain_node(const struct canopus_context_v1 *ctx,
                                struct ppg_probe_node *node, uint32_t now_ms)
{
    uint32_t reads = 0u;
    while (reads < PPG_PROBE_DRAIN_MAX_READS) {
        int32_t read_len = canopus_fw_read(
            node->fd, ppg_state.pending_frame + PPG_FRAME_HEADER_SIZE,
            PPG_RAW_MAX);
        if (read_len <= 0) break;
        node->stale_bytes += (uint32_t)read_len;
        if (!ppg_probe_store_frame(ctx, node,
                                   ppg_state.pending_frame + PPG_FRAME_HEADER_SIZE,
                                   (uint32_t)read_len, now_ms)) {
            return 0;
        }
        reads++;
    }
    return 1;
}

static int ppg_probe_open_batch(const struct canopus_context_v1 *ctx,
                                uint32_t now_ms)
{
    uint32_t start = ppg_state.probe_batch_index * PPG_PROBE_OPEN_SLOTS;
    uint32_t end = start + PPG_PROBE_OPEN_SLOTS;
    uint32_t remaining_batches;
    uint32_t elapsed;
    uint32_t remaining_ms;
    uint32_t batch_ms;
    uint32_t i;
    if (end > ppg_state.probe_node_count) end = ppg_state.probe_node_count;
    ppg_probe_close_nodes();
    for (i = start; i < end; i++) {
        struct ppg_probe_node *node = &ppg_state.probe_nodes[i];
        char path[PPG_PATH_MAX];
        node->reads = 0u;
        node->bytes = 0u;
        node->stale_bytes = 0u;
        node->errors = 0u;
        node->reported = 0u;
        ppg_probe_path(node->name, path, sizeof(path));
        node->fd = ppg_uorb_open(path);
        node->open_rc = node->fd;
        if (node->fd < 0) continue;
        if (!ppg_probe_drain_node(ctx, node, now_ms)) return 0;
    }
    remaining_batches = ppg_state.probe_total_batches - ppg_state.probe_batch_index;
    elapsed = now_ms - ppg_state.probe_started_ms;
    remaining_ms = elapsed < ppg_state.probe_duration_ms
                       ? ppg_state.probe_duration_ms - elapsed
                       : 0u;
    batch_ms = remaining_batches > 0u ? remaining_ms / remaining_batches : 0u;
    if (batch_ms == 0u) batch_ms = 1u;
    ppg_state.probe_batch_ms = batch_ms;
    ppg_state.probe_batch_deadline_ms = now_ms + batch_ms;
    return 1;
}

static void ppg_probe_mark_batch_reported(void)
{
    uint32_t start = ppg_state.probe_batch_index * PPG_PROBE_OPEN_SLOTS;
    uint32_t end = start + PPG_PROBE_OPEN_SLOTS;
    uint32_t completed = 0u;
    uint32_t opened = 0u;
    uint32_t data = 0u;
    uint32_t bytes = 0u;
    uint32_t i;
    if (end > ppg_state.probe_node_count) end = ppg_state.probe_node_count;
    for (i = start; i < end; i++) {
        ppg_state.probe_nodes[i].reported = 1u;
    }
    for (i = 0u; i < ppg_state.probe_node_count; i++) {
        struct ppg_probe_node *node = &ppg_state.probe_nodes[i];
        uint32_t node_bytes = node->bytes + node->stale_bytes;
        if (node->reported) completed++;
        if (node->open_rc >= 0) opened++;
        if (node_bytes > 0u) {
            data++;
            bytes += node_bytes;
        }
    }
    ppg_state.probe_completed = completed;
    ppg_state.probe_opened_total = opened;
    ppg_state.probe_data_total = data;
    ppg_state.probe_bytes_total = bytes;
}

static int ppg_probe_poll_current(const struct canopus_context_v1 *ctx,
                                  uint32_t now_ms)
{
    uint32_t start = ppg_state.probe_batch_index * PPG_PROBE_OPEN_SLOTS;
    uint32_t end = start + PPG_PROBE_OPEN_SLOTS;
    uint32_t i;
    if (end > ppg_state.probe_node_count) end = ppg_state.probe_node_count;
    for (i = start; i < end; i++) {
        struct ppg_probe_node *node = &ppg_state.probe_nodes[i];
        int32_t read_len;
        if (node->fd < 0) continue;
        read_len = canopus_fw_read(node->fd,
                                   ppg_state.pending_frame + PPG_FRAME_HEADER_SIZE,
                                   PPG_RAW_MAX);
        if (read_len > 0) {
            if (!ppg_probe_store_frame(
                    ctx, node,
                    ppg_state.pending_frame + PPG_FRAME_HEADER_SIZE,
                    (uint32_t)read_len, now_ms)) {
                return 0;
            }
            node->reads++;
            node->bytes += (uint32_t)read_len;
        } else if (read_len != 0 && read_len != PPG_ERR_AGAIN &&
                   read_len != PPG_ERR_NODATA && read_len != PPG_ERR_EMPTY) {
            node->errors++;
        }
    }
    return 1;
}

static void ppg_probe_send_catalog(const struct canopus_context_v1 *ctx)
{
    struct ppg_text_buf buf;
    uint32_t i;
    ppg_buf_init(&buf);
    ppg_buf_puts(&buf, "PROBE_NODES count=");
    ppg_buf_u32(&buf, ppg_state.probe_node_count);
    ppg_buf_puts(&buf, " entries=");
    for (i = 0u; i < ppg_state.probe_node_count; i++) {
        struct ppg_probe_node *node = &ppg_state.probe_nodes[i];
        uint32_t need = 16u + ppg_strlen(node->name);
        if (buf.len + need >= sizeof(buf.data)) {
            (void)ppg_send_text(ctx, &buf);
            ppg_tx_flush(ctx, 8u);
            ppg_buf_init(&buf);
            ppg_buf_puts(&buf, "PROBE_NODES count=");
            ppg_buf_u32(&buf, ppg_state.probe_node_count);
            ppg_buf_puts(&buf, " entries=");
        }
        ppg_buf_u32(&buf, node->id);
        ppg_buf_char(&buf, ':');
        ppg_buf_puts(&buf, node->name);
        ppg_buf_char(&buf, ',');
    }
    (void)ppg_send_text(ctx, &buf);
    ppg_tx_flush(ctx, 20u);
}

static void ppg_probe_send_results(const struct canopus_context_v1 *ctx)
{
    struct ppg_text_buf buf;
    uint32_t i;
    for (i = 0u; i < ppg_state.probe_node_count; i++) {
        struct ppg_probe_node *node = &ppg_state.probe_nodes[i];
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "PROBE_RESULT capture_id=");
        ppg_buf_u32(&buf, ppg_state.capture_id);
        ppg_buf_puts(&buf, " id=");
        ppg_buf_u32(&buf, node->id);
        ppg_buf_puts(&buf, " name=");
        ppg_buf_puts(&buf, node->name);
        ppg_buf_puts(&buf, " open_rc=");
        ppg_buf_i32(&buf, node->open_rc);
        ppg_buf_puts(&buf, " reads=");
        ppg_buf_u32(&buf, node->reads);
        ppg_buf_puts(&buf, " bytes=");
        ppg_buf_u32(&buf, node->bytes);
        ppg_buf_puts(&buf, " stale=");
        ppg_buf_u32(&buf, node->stale_bytes);
        ppg_buf_puts(&buf, " errors=");
        ppg_buf_u32(&buf, node->errors);
        (void)ppg_send_text(ctx, &buf);
        if ((i % 8u) == 7u) ppg_tx_flush(ctx, 12u);
    }
    ppg_tx_flush(ctx, 20u);
}

void ppg_probe_finish_capture(const struct canopus_context_v1 *ctx,
                                     int stopped, const char *reason,
                                     int notify)
{
    uint32_t i;
    uint32_t completed = 0u;
    uint32_t opened = 0u;
    uint32_t data = 0u;
    uint32_t bytes = 0u;
    (void)ppg_probe_flush_file(ctx);
    if (ctx && ctx->fs && ctx->fs->sync && ppg_state.probe_file_fd >= 0) {
        (void)ctx->fs->sync(ctx, ppg_state.probe_file_fd);
    }
    if (ctx && ctx->fs && ctx->fs->close && ppg_state.probe_file_fd >= 0) {
        (void)ctx->fs->close(ctx, ppg_state.probe_file_fd);
    }
    ppg_state.probe_file_fd = -1;
    ppg_probe_close_nodes();
    for (i = 0u; i < ppg_state.probe_node_count; i++) {
        struct ppg_probe_node *node = &ppg_state.probe_nodes[i];
        uint32_t node_bytes = node->bytes + node->stale_bytes;
        if (node->open_rc != PPG_PROBE_UNPROBED) completed++;
        if (node->open_rc >= 0) opened++;
        if (node_bytes > 0u) {
            data++;
            bytes += node_bytes;
        }
    }
    ppg_state.probe_completed = completed;
    ppg_state.probe_opened_total = opened;
    ppg_state.probe_data_total = data;
    ppg_state.probe_bytes_total = bytes;
    ppg_state.probing = 0u;
    ppg_state.hold_screen = 0u;
    ppg_release_wake_lock();
    if (notify) {
        struct ppg_text_buf buf;
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "PROBE_CAPTURE_DONE capture_id=");
        ppg_buf_u32(&buf, ppg_state.capture_id);
        ppg_buf_puts(&buf, " nodes=");
        ppg_buf_u32(&buf, ppg_state.probe_node_count);
        ppg_buf_puts(&buf, " opened=");
        ppg_buf_u32(&buf, opened);
        ppg_buf_puts(&buf, " data=");
        ppg_buf_u32(&buf, data);
        ppg_buf_puts(&buf, " bytes=");
        ppg_buf_u32(&buf, bytes);
        ppg_buf_puts(&buf, " file_bytes=");
        ppg_buf_u32(&buf, ppg_state.probe_file_bytes);
        ppg_buf_puts(&buf, " frames=");
        ppg_buf_u32(&buf, ppg_state.probe_file_frames);
        ppg_buf_puts(&buf, " stopped=");
        ppg_buf_u32(&buf, stopped ? 1u : 0u);
        ppg_buf_puts(&buf, " reason=");
        ppg_buf_puts(&buf, reason ? reason : "unknown");
        (void)ppg_send_text(ctx, &buf);
        ppg_tx_flush(ctx, 10u);
        ppg_probe_send_catalog(ctx);
        ppg_probe_send_results(ctx);
        (void)ppg_probe_start_replay(ctx);
    } else {
        ppg_state.capturing = 0u;
        ppg_stop_timer();
    }
}

void ppg_probe_tick(const struct canopus_context_v1 *ctx, uint32_t now)
{
    if ((uint32_t)(now - ppg_state.probe_started_ms) >=
        ppg_state.probe_duration_ms) {
        ppg_probe_finish_capture(ctx, 0, "duration", 1);
        return;
    }
    if (!ppg_probe_poll_current(ctx, now) || !ppg_probe_flush_file(ctx)) {
        ppg_probe_finish_capture(ctx, 1, "storage", 1);
        return;
    }
    if ((uint32_t)(now - ppg_state.probe_last_progress_ms) >= 5000u) {
        ppg_probe_send_progress(ctx);
        ppg_state.probe_last_progress_ms = now;
    }
    if ((int32_t)(now - ppg_state.probe_batch_deadline_ms) < 0) return;
    ppg_probe_mark_batch_reported();
    ppg_state.probe_batch_index++;
    if (ppg_state.probe_batch_index >= ppg_state.probe_total_batches) {
        ppg_probe_finish_capture(ctx, 0, "duration", 1);
        return;
    }
    if (!ppg_probe_open_batch(ctx, now)) {
        ppg_probe_finish_capture(ctx, 1, "storage", 1);
        return;
    }
    ppg_probe_send_progress(ctx);
    ppg_state.probe_last_progress_ms = now;
}

void ppg_start_probe(const struct canopus_context_v1 *ctx,
                            uint32_t duration_ms, uint32_t capture_id,
                            int hold_screen)
{
    const char *stage = "timer";
    int32_t rc;
    int32_t background_rc = CANOPUS_SVC_OK;
    int32_t file_fd;
    uint32_t now;
    if (ppg_state.capturing) {
        ppg_send_error(ctx, "busy");
        return;
    }
    if (!ppg_probe_fs_ready(ctx)) {
        ppg_send_error(ctx, "fs_unavailable");
        return;
    }
    if (duration_ms < PPG_PROBE_MIN_MS) duration_ms = PPG_PROBE_MIN_MS;
    if (duration_ms > PPG_PROBE_MAX_MS) duration_ms = PPG_PROBE_MAX_MS;
    rc = ppg_ensure_timer(ctx, &stage, &background_rc);
    if (rc < 0) {
        ppg_send_timer_error(ctx, stage, rc, ppg_state.timer_id, background_rc);
        ppg_tx_flush(ctx, 20u);
        return;
    }
    if (ppg_probe_collect_nodes(ctx) <= 0) {
        ppg_stop_timer();
        ppg_send_error(ctx, "no_uorb_nodes");
        return;
    }
    file_fd = ctx->fs->open(
        ctx, PPG_PROBE_FILE_NAME,
        CANOPUS_FS_WRITE | CANOPUS_FS_CREATE | CANOPUS_FS_TRUNC);
    if (file_fd < 0 && ctx->fs->remove) {
        (void)ctx->fs->remove(ctx, PPG_PROBE_FILE_NAME);
        file_fd = ctx->fs->open(
            ctx, PPG_PROBE_FILE_NAME,
            CANOPUS_FS_WRITE | CANOPUS_FS_CREATE | CANOPUS_FS_TRUNC);
    }
    if (file_fd < 0) {
        ppg_stop_timer();
        ppg_send_error(ctx, "storage_open");
        return;
    }
    if (capture_id == 0u) {
        capture_id = ctx->time->monotonic_ms(ctx);
        if (capture_id == 0u) capture_id = 1u;
    }
    now = ctx->time->monotonic_ms(ctx);
    ppg_state.capture_id = capture_id;
    ppg_state.seq = 0u;
    ppg_state.plan_frames = 0u;
    ppg_state.plan_bytes = 0u;
    ppg_state.plan_busy = 0u;
    ppg_state.plan_lost = 0u;
    ppg_state.pending_valid = 0u;
    ppg_state.probe_file_fd = file_fd;
    ppg_state.probe_replay_fd = -1;
    ppg_state.probe_file_bytes = 0u;
    ppg_state.probe_file_frames = 0u;
    ppg_state.probe_replay_bytes = 0u;
    ppg_state.probe_replay_frames = 0u;
    ppg_state.probe_write_len = 0u;
    ppg_state.probe_replay_pending_len = 0u;
    ppg_state.probe_duration_ms = duration_ms;
    ppg_state.probe_started_ms = now;
    ppg_state.probe_batch_index = 0u;
    ppg_state.probe_total_batches =
        (ppg_state.probe_node_count + PPG_PROBE_OPEN_SLOTS - 1u) /
        PPG_PROBE_OPEN_SLOTS;
    ppg_state.probe_batch_ms =
        duration_ms / (ppg_state.probe_total_batches > 0u
                           ? ppg_state.probe_total_batches
                           : 1u);
    ppg_state.probe_completed = 0u;
    ppg_state.probe_opened_total = 0u;
    ppg_state.probe_data_total = 0u;
    ppg_state.probe_bytes_total = 0u;
    ppg_state.probe_last_progress_ms = now;
    ppg_state.capturing = 1u;
    ppg_state.probing = 1u;
    ppg_state.replaying = 0u;
    ppg_state.continuous = 0u;
    ppg_state.hold_screen = hold_screen ? 1u : 0u;
    if (!ppg_state.hold_screen && ppg_state.bg_rc != CANOPUS_SVC_OK) {
        ppg_state.hold_screen = 1u;
    }
    ppg_acquire_wake_lock();
    {
        struct ppg_text_buf buf;
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "PROBE_STARTED capture_id=");
        ppg_buf_u32(&buf, capture_id);
        ppg_buf_puts(&buf, " nodes=");
        ppg_buf_u32(&buf, ppg_state.probe_node_count);
        ppg_buf_puts(&buf, " slots=");
        ppg_buf_u32(&buf, PPG_PROBE_OPEN_SLOTS);
        ppg_buf_puts(&buf, " batches=");
        ppg_buf_u32(&buf, ppg_state.probe_total_batches);
        ppg_buf_puts(&buf, " batch_ms=");
        ppg_buf_u32(&buf, ppg_state.probe_batch_ms);
        ppg_buf_puts(&buf, " duration_ms=");
        ppg_buf_u32(&buf, duration_ms);
        ppg_buf_puts(&buf, " wake=");
        ppg_buf_u32(&buf, ppg_state.hold_screen ? 1u : 0u);
        ppg_buf_puts(&buf, " bg=");
        ppg_buf_i32(&buf, ppg_state.bg_rc);
        (void)ppg_send_text(ctx, &buf);
        ppg_tx_flush(ctx, 20u);
    }
    if (!ppg_probe_open_batch(ctx, now)) {
        ppg_probe_finish_capture(ctx, 1, "storage", 1);
    }
}
