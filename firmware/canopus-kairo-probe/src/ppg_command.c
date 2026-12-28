#include "ppg_internal.h"

/* Command dispatch and connection handling. */

static void ppg_handle_command(const struct canopus_context_v1 *ctx,
                               const char *data, uint32_t len)
{
    char cmd[PPG_CMD_MAX];
    uint32_t i;
    uint32_t duration_ms = PPG_DEFAULT_DURATION_MS;
    uint32_t capture_id = 0u;
    uint32_t continuous = 0u;
    uint32_t wake = 0u;
    uint32_t intervals_us[PPG_INTERVAL_TOPIC_COUNT] = { 0u, 0u, 0u, 0u };
    struct ppg_text_buf buf;
    if (!data || len == 0u || len >= sizeof(cmd)) {
        ppg_send_error(ctx, "bad_command");
        return;
    }
    for (i = 0u; i < len; i++) cmd[i] = data[i];
    cmd[len] = '\0';
    if (ppg_audio_command(ctx, cmd)) return;
    if (ppg_handle_device_command(ctx, cmd)) return;
    if (ppg_streq(cmd, "PING")) {
        uint32_t active = 0u;
        for (i = 0u; i < ppg_state.topic_count; i++) {
            if (ppg_state.topics[i].active) active++;
        }
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "PONG state=");
        ppg_buf_puts(&buf, ppg_state.capturing ? "capturing" : "idle");
        ppg_buf_puts(&buf, " mode=");
        if (ppg_state.probing) {
            ppg_buf_puts(&buf, "probe");
        } else if (ppg_state.record_replaying) {
            ppg_buf_puts(&buf, "record_replay");
        } else if (ppg_state.recording) {
            ppg_buf_puts(&buf, "record");
        } else if (ppg_state.replaying) {
            ppg_buf_puts(&buf, "replay");
        } else if (ppg_state.capturing) {
            ppg_buf_puts(&buf, "capture");
        } else {
            ppg_buf_puts(&buf, "idle");
        }
        ppg_buf_puts(&buf, " capture_id=");
        ppg_buf_u32(&buf, ppg_state.capturing ? ppg_state.capture_id : 0u);
        ppg_buf_puts(&buf, " continuous=");
        ppg_buf_u32(&buf, ppg_state.continuous ? 1u : 0u);
        ppg_buf_puts(&buf, " active=");
        ppg_buf_u32(&buf, active);
        ppg_buf_puts(&buf, " topics=");
        ppg_buf_u32(&buf, ppg_state.topic_count);
        ppg_buf_puts(&buf, " selected=");
        ppg_buf_u32(&buf, ppg_selected_count());
        ppg_buf_puts(&buf, " wake=");
        ppg_buf_u32(&buf, ppg_state.hold_screen ? 1u : 0u);
        ppg_buf_puts(&buf, " bg=");
        ppg_buf_i32(&buf, ppg_state.bg_rc);
        ppg_audio_status_fields(&buf);
        (void)ppg_send_text(ctx, &buf);
        ppg_tx_flush(ctx, 5u);
        return;
    }
    if (ppg_streq(cmd, "LIST")) {
        int fallback = 0;
        int count;
        if (ppg_state.capturing) {
            /* 采集/录制期间不重新扫描 uORB 目录，但可以把启动时已经发现的缓存目录发给手机。 */
            count = (int)ppg_state.topic_count;
            fallback = ppg_state.discovery_fallback ? 1 : 0;
            if (count > 0) ppg_announce_topics(ctx);
        } else {
            count = ppg_discover_topics(ctx, 1, &fallback);
        }
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "UORB_LIST_DONE count=");
        ppg_buf_u32(&buf, (uint32_t)count);
        ppg_buf_puts(&buf, " fallback=");
        ppg_buf_u32(&buf, fallback ? 1u : 0u);
        (void)ppg_send_text(ctx, &buf);
        ppg_tx_flush(ctx, 20u);
        return;
    }
    if (ppg_streq(cmd, "STOP")) {
        if (!ppg_state.capturing) {
            ppg_send_error(ctx, "not_capturing");
            return;
        }
        ppg_finish_plan(ctx, 1, "stopped", 1);
        return;
    }
    if (ppg_streq(cmd, "RECORD_LIST")) {
        ppg_record_list(ctx);
        return;
    }
    if (ppg_starts_with(cmd, "RECORD_DELETE")) {
        ppg_record_delete(ctx, cmd);
        return;
    }
    if (ppg_starts_with(cmd, "RECORD_REPLAY")) {
        char file_name[PPG_RECORD_NAME_MAX];
        int has_file = 0;
        file_name[0] = '\0';
        (void)ppg_parse_u32(cmd, "capture_id=", &capture_id);
        {
            uint32_t start = 0u;
            uint32_t length = 0u;
            if (ppg_token_slice(cmd, "file=", &start, &length)) {
                uint32_t copy_len = length;
                if (copy_len + 1u > sizeof(file_name)) {
                    copy_len = (uint32_t)sizeof(file_name) - 1u;
                }
                for (i = 0u; i < copy_len; i++) {
                    file_name[i] = cmd[start + i];
                }
                file_name[copy_len] = '\0';
                if (!ppg_record_parse_name(file_name, 0, 0)) {
                    ppg_send_error(ctx, "bad_file");
                    return;
                }
                has_file = 1;
            }
        }
        if (!has_file && capture_id == 0u) {
            ppg_send_error(ctx, "bad_command");
            return;
        }
        ppg_record_start_replay(ctx, capture_id, has_file ? file_name : 0);
        return;
    }
    if (ppg_starts_with(cmd, "RECORD_START")) {
        uint32_t max_bytes = PPG_RECORD_DEFAULT_MAX_BYTES;
        uint32_t segment_bytes = PPG_RECORD_DEFAULT_SEGMENT_BYTES;
        uint32_t selection_start = 0u;
        uint32_t selection_length = 0u;
        uint32_t selected_count = 0u;
        duration_ms = PPG_RECORD_DEFAULT_MS;
        wake = 0u;
        (void)ppg_parse_u32(cmd, "duration_ms=", &duration_ms);
        (void)ppg_parse_u32(cmd, "capture_id=", &capture_id);
        (void)ppg_parse_u32(cmd, "max_bytes=", &max_bytes);
        (void)ppg_parse_u32(cmd, "segment_bytes=", &segment_bytes);
        (void)ppg_parse_u32(cmd, "wake=", &wake);
        for (i = 0u; i < PPG_INTERVAL_TOPIC_COUNT; i++) {
            if (ppg_parse_u32(cmd, ppg_interval_keys[i], &intervals_us[i]) &&
                (intervals_us[i] < PPG_INTERVAL_MIN_US ||
                 intervals_us[i] > PPG_INTERVAL_MAX_US)) {
                ppg_send_error(ctx, "bad_interval");
                return;
            }
        }
        if (!ppg_state.capturing) {
            int mask_result;
            if (ppg_state.topic_count == 0u) ppg_discover_topics(ctx, 0, 0);
            mask_result = ppg_parse_topic_mask(cmd, &selected_count);
            if (mask_result != 0) {
                ppg_state.selected_only = 1u;
                if (mask_result < 0) {
                    ppg_send_error(ctx, "bad_topics");
                    return;
                }
            } else if (ppg_token_slice(cmd, "topics=", &selection_start,
                                       &selection_length)) {
                (void)selection_start;
                (void)selection_length;
                ppg_state.selected_only = 1u;
                if (!ppg_parse_topic_selection(cmd, &selected_count)) {
                    ppg_send_error(ctx, "bad_topics");
                    return;
                }
            } else {
                ppg_state.selected_only = 0u;
                ppg_select_all_topics();
            }
        }
        ppg_start_record(ctx, duration_ms, max_bytes, segment_bytes,
                         capture_id, intervals_us, wake != 0u);
        return;
    }
    if (ppg_starts_with(cmd, "PROBE_ALL")) {
        duration_ms = PPG_PROBE_DEFAULT_MS;
        wake = 0u;
        (void)ppg_parse_u32(cmd, "duration_ms=", &duration_ms);
        (void)ppg_parse_u32(cmd, "capture_id=", &capture_id);
        (void)ppg_parse_u32(cmd, "wake=", &wake);
        ppg_start_probe(ctx, duration_ms, capture_id, wake != 0u);
        return;
    }
    if (ppg_starts_with(cmd, "START_STREAM")) {
        uint32_t selection_start = 0u;
        uint32_t selection_length = 0u;
        uint32_t selected_count = 0u;
        (void)ppg_parse_u32(cmd, "duration_ms=", &duration_ms);
        (void)ppg_parse_u32(cmd, "capture_id=", &capture_id);
        (void)ppg_parse_u32(cmd, "wake=", &wake);
        for (i = 0u; i < PPG_INTERVAL_TOPIC_COUNT; i++) {
            if (ppg_parse_u32(cmd, ppg_interval_keys[i], &intervals_us[i]) &&
                (intervals_us[i] < PPG_INTERVAL_MIN_US ||
                 intervals_us[i] > PPG_INTERVAL_MAX_US)) {
                ppg_send_error(ctx, "bad_interval");
                return;
            }
        }
        if (!ppg_state.capturing) {
            int mask_result;
            if (ppg_state.topic_count == 0u) ppg_discover_topics(ctx, 0, 0);
            mask_result = ppg_parse_topic_mask(cmd, &selected_count);
            if (mask_result != 0) {
                ppg_state.selected_only = 1u;
                if (mask_result < 0) {
                    ppg_send_error(ctx, "bad_topics");
                    return;
                }
            } else if (ppg_token_slice(cmd, "topics=", &selection_start,
                                &selection_length)) {
                (void)selection_start;
                (void)selection_length;
                ppg_state.selected_only = 1u;
                if (!ppg_parse_topic_selection(cmd, &selected_count)) {
                    ppg_send_error(ctx, "bad_topics");
                    return;
                }
            } else {
                ppg_state.selected_only = 0u;
                ppg_select_all_topics();
            }
        }
        ppg_start_capture(ctx, 1, 0u, duration_ms, capture_id,
                          intervals_us, 1, wake != 0u, 0);
        return;
    }
    if (ppg_starts_with(cmd, "START_ALL")) {
        uint32_t intervals_us[PPG_INTERVAL_TOPIC_COUNT] = { 0u, 0u, 0u, 0u };
        wake = 1u;
        (void)ppg_parse_u32(cmd, "duration_ms=", &duration_ms);
        (void)ppg_parse_u32(cmd, "capture_id=", &capture_id);
        (void)ppg_parse_u32(cmd, "continuous=", &continuous);
        (void)ppg_parse_u32(cmd, "wake=", &wake);
        if (!ppg_state.capturing) ppg_discover_topics(ctx, 1, 0);
        ppg_state.selected_only = 0u;
        ppg_select_all_topics();
        ppg_start_capture(ctx, 1, 0u, duration_ms, capture_id, intervals_us,
                          continuous != 0u, wake != 0u, 0);
        return;
    }
    if (ppg_starts_with(cmd, "START ")) {
        char topic_name[PPG_NAME_MAX];
        uint32_t intervals_us[PPG_INTERVAL_TOPIC_COUNT] = { 0u, 0u, 0u, 0u };
        int topic_index;
        wake = 1u;
        if (!ppg_parse_topic_token(cmd, topic_name, sizeof(topic_name))) {
            ppg_send_error(ctx, "bad_topic");
            return;
        }
        (void)ppg_parse_u32(cmd, "duration_ms=", &duration_ms);
        (void)ppg_parse_u32(cmd, "capture_id=", &capture_id);
        (void)ppg_parse_u32(cmd, "continuous=", &continuous);
        (void)ppg_parse_u32(cmd, "wake=", &wake);
        if (!ppg_state.capturing) ppg_discover_topics(ctx, 1, 0);
        ppg_state.selected_only = 0u;
        ppg_select_all_topics();
        topic_index = ppg_find_topic(topic_name);
        if (topic_index < 0) {
            ppg_send_error(ctx, "bad_topic");
            return;
        }
        ppg_start_capture(ctx, 0, (uint32_t)topic_index, duration_ms,
                          capture_id, intervals_us, continuous != 0u,
                          wake != 0u, 0);
        return;
    }
    ppg_send_error(ctx, "bad_command");
}

void ppg_on_connect(const struct canopus_context_v1 *ctx, uint32_t kind,
                           const void *data, uint32_t len, void *user_data)
{
    (void)user_data;
    if (!data) return;
    if (kind == CANOPUS_CONNECT_BINARY) {
        (void)ppg_notify_page_on_connect(ctx, kind, data, len);
        return;
    }
    if (kind != CANOPUS_CONNECT_TEXT) return;
    ppg_handle_command(ctx, (const char *)data, len);
}
