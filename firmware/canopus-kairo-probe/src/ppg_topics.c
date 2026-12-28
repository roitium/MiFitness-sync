#include "ppg_internal.h"

/* Topic table, selection parsing, interval control, and opening. */

static const char *const s_interval_topics[PPG_INTERVAL_TOPIC_COUNT] = {
    "ppgq0",
    "ppgq1",
    "ppgq2",
    "ppgq3",
};

const char *const ppg_interval_keys[PPG_INTERVAL_TOPIC_COUNT] = {
    "ppgq0_interval_us=",
    "ppgq1_interval_us=",
    "ppgq2_interval_us=",
    "ppgq3_interval_us=",
};

struct ppg_known_topic {
    const char *name;
    const char *path;
    uint8_t id;
};

static const struct ppg_known_topic s_known_topics[] = {
    { "ppgd0", "/dev/uorb/sensor_ppgd0", 1u },
    { "ppgd", "/dev/uorb/sensor_ppgd", 2u },
    { "ppgq0", "/dev/uorb/sensor_ppgq0", 3u },
    { "ppgq", "/dev/uorb/sensor_ppgq", 4u },
    { "accel0", "/dev/uorb/sensor_accel0", 7u },
    { "gyro0", "/dev/uorb/sensor_gyro0", 8u },
};


static void ppg_configure_topic(struct ppg_topic *topic)
{
    if (!topic) return;
    topic->last_poll_ms = 0u;
    topic->dedup_hash_a = 0u;
    topic->dedup_hash_b = 0u;
    topic->duplicates = 0u;
    topic->poll_interval_ms = 0u;
    topic->dedup_len = 0u;
    topic->dedup_valid = 0u;
    topic->deduplicate = 0u;
    if (topic->virtual_kind != 0u) {
        topic->batch_target = PPG_BATCH_TARGET;
        topic->batch_timeout_ms = PPG_BATCH_TIMEOUT_MS;
        return;
    }
    if (!ppg_starts_with(topic->path, PPG_UORB_DIR "/" PPG_UORB_PREFIX)) {
        topic->batch_target = 0u;
        topic->batch_timeout_ms = 0u;
        topic->deduplicate = 1u;
        topic->poll_interval_ms = PPG_STATE_POLL_MS;
    } else if (ppg_streq(topic->name, "ppgq0") ||
               ppg_streq(topic->name, "accel0")) {
        topic->batch_target = 0u;
        topic->batch_timeout_ms = 0u;
    } else {
        topic->batch_target = PPG_BATCH_TARGET;
        topic->batch_timeout_ms = PPG_BATCH_TIMEOUT_MS;
    }
}

void ppg_topic_path_for(const char *name, char *path, uint32_t path_size)
{
    uint32_t base;
    if (!path || path_size == 0u) return;
    if (!name) {
        path[0] = '\0';
        return;
    }
    ppg_copy_string(path, path_size, PPG_UORB_DIR "/");
    base = ppg_strlen(path);
    if (!ppg_is_aux_topic(name)) {
        ppg_copy_string(path + base, path_size - base, PPG_UORB_PREFIX);
        base = ppg_strlen(path);
    }
    ppg_copy_string(path + base, path_size - base, name);
}

static uint32_t ppg_known_topic_count(void)
{
    return (uint32_t)(sizeof(s_known_topics) / sizeof(s_known_topics[0]));
}

int ppg_parse_topic_token(const char *cmd, char *out, uint32_t out_size)
{
    uint32_t start = 0u;
    uint32_t length = 0u;
    uint32_t copy_len;
    if (!ppg_token_slice(cmd, "topic=", &start, &length)) return 0;
    if (out_size == 0u) return 0;
    copy_len = length;
    if (copy_len + 1u > out_size) copy_len = out_size - 1u;
    for (uint32_t i = 0u; i < copy_len; i++) out[i] = cmd[start + i];
    out[copy_len] = '\0';
    return 1;
}

uint32_t ppg_selected_count(void)
{
    uint32_t i;
    uint32_t count = 0u;
    for (i = 0u; i < ppg_state.topic_count; i++) {
        if (ppg_state.topics[i].selected) count++;
    }
    return count;
}

void ppg_select_all_topics(void)
{
    uint32_t i;
    for (i = 0u; i < ppg_state.topic_count; i++) {
        ppg_state.topics[i].selected = 1u;
    }
}

int ppg_parse_topic_selection(const char *cmd, uint32_t *selected_count)
{
    uint32_t start = 0u;
    uint32_t length = 0u;
    uint32_t pos = 0u;
    uint32_t i;
    if (!ppg_token_slice(cmd, "topics=", &start, &length)) {
        ppg_select_all_topics();
        if (selected_count) *selected_count = ppg_state.topic_count;
        return 1;
    }
    for (i = 0u; i < ppg_state.topic_count; i++) {
        ppg_state.topics[i].selected = 0u;
    }
    while (pos < length) {
        uint32_t token_start = start + pos;
        uint32_t token_len = 0u;
        while (token_start + token_len < start + length &&
               cmd[token_start + token_len] != ',') {
            token_len++;
        }
        if (token_len > 0u) {
            for (i = 0u; i < ppg_state.topic_count; i++) {
                uint32_t name_len = ppg_strlen(ppg_state.topics[i].name);
                if (name_len == token_len &&
                    ppg_strneq(&cmd[token_start],
                               ppg_state.topics[i].name, token_len)) {
                    ppg_state.topics[i].selected = 1u;
                    break;
                }
            }
        }
        pos += token_len + 1u;
    }
    if (selected_count) *selected_count = ppg_selected_count();
    return ppg_selected_count() > 0u;
}

static int ppg_hex_nibble(char ch)
{
    if (ch >= '0' && ch <= '9') return ch - '0';
    if (ch >= 'a' && ch <= 'f') return ch - 'a' + 10;
    if (ch >= 'A' && ch <= 'F') return ch - 'A' + 10;
    return -1;
}

int ppg_parse_topic_mask(const char *cmd, uint32_t *selected_count)
{
    uint32_t start = 0u;
    uint32_t length = 0u;
    uint8_t mask[32];
    uint32_t i;
    if (!ppg_token_slice(cmd, "select_mask=", &start, &length)) return 0;
    if (length != 64u) return -1;
    for (i = 0u; i < 32u; i++) {
        int hi = ppg_hex_nibble(cmd[start + i * 2u]);
        int lo = ppg_hex_nibble(cmd[start + i * 2u + 1u]);
        if (hi < 0 || lo < 0) return -1;
        mask[i] = (uint8_t)((hi << 4) | lo);
    }
    for (i = 0u; i < ppg_state.topic_count; i++) {
        uint8_t id = ppg_state.topics[i].id;
        ppg_state.topics[i].selected =
            (mask[id >> 3u] >> (id & 7u)) & 1u;
    }
    if (selected_count) *selected_count = ppg_selected_count();
    return ppg_selected_count() > 0u ? 1 : -1;
}

void ppg_close_topics(void)
{
    uint32_t i;
    for (i = 0u; i < ppg_state.topic_count; i++) {
        if (ppg_state.topics[i].fd >= 0) {
            (void)canopus_fw_close(ppg_state.topics[i].fd);
        }
        ppg_state.topics[i].fd = -1;
        ppg_state.topics[i].active = 0u;
    }
}

void ppg_reset_topics(void)
{
    uint32_t i;
    ppg_close_topics();
    ppg_state.topic_count = 0u;
    for (i = 0u; i < PPG_MAX_SELECTABLE_TOPICS; i++) {
        struct ppg_topic *topic = &ppg_state.topics[i];
        topic->name[0] = '\0';
        topic->path[0] = '\0';
        topic->id = 0u;
        topic->virtual_kind = 0u;
        topic->active = 0u;
        topic->selected = 0u;
        topic->fd = -1;
        topic->last_read_rc = 0;
        topic->frames = 0u;
        topic->bytes = 0u;
        topic->reads = 0u;
        topic->empty = 0u;
        topic->errors = 0u;
        topic->busy = 0u;
        topic->lost = 0u;
        topic->stale_bytes = 0u;
        topic->batch_len = 0u;
        topic->batch_started_ms = 0u;
        topic->read_announced = 0u;
        ppg_configure_topic(topic);
    }
}

uint8_t ppg_known_id(const char *name, int *found)
{
    uint32_t i;
    for (i = 0u; i < ppg_known_topic_count(); i++) {
        if (ppg_streq(s_known_topics[i].name, name)) {
            *found = 1;
            return s_known_topics[i].id;
        }
    }
    *found = 0;
    return 0u;
}

void ppg_add_topic(const char *name, const char *path, uint8_t id)
{
    struct ppg_topic *topic;
    uint32_t i;
    if (!name || !path ||
        ppg_state.topic_count >= PPG_MAX_SELECTABLE_TOPICS) {
        return;
    }
    for (i = 0u; i < ppg_state.topic_count; i++) {
        if (ppg_streq(ppg_state.topics[i].name, name)) return;
    }
    topic = &ppg_state.topics[ppg_state.topic_count];
    ppg_copy_string(topic->name, sizeof(topic->name), name);
    ppg_copy_string(topic->path, sizeof(topic->path), path);
    topic->id = id;
    topic->virtual_kind = ppg_sleep_topic_kind(name);
    topic->active = 0u;
    topic->selected = 0u;
    topic->fd = -1;
    topic->last_read_rc = 0;
    topic->frames = 0u;
    topic->bytes = 0u;
    topic->reads = 0u;
    topic->empty = 0u;
    topic->errors = 0u;
    topic->busy = 0u;
    topic->lost = 0u;
    topic->stale_bytes = 0u;
    topic->batch_len = 0u;
    topic->batch_started_ms = 0u;
    topic->read_announced = 0u;
    ppg_configure_topic(topic);
    ppg_state.topic_count++;
}

int ppg_topic_exists(const char *name)
{
    uint32_t i;
    for (i = 0u; i < ppg_state.topic_count; i++) {
        if (ppg_streq(ppg_state.topics[i].name, name)) return 1;
    }
    return 0;
}

void ppg_add_known_fallback(void)
{
    uint32_t i;
    for (i = 0u; i < ppg_known_topic_count(); i++) {
        ppg_add_topic(s_known_topics[i].name, s_known_topics[i].path,
                      s_known_topics[i].id);
    }
}

uint32_t ppg_service_version(const struct canopus_context_v1 *ctx,
                                    uint32_t group)
{
    uint32_t required;
    if (!canopus_services_has(ctx, group, 1u)) return 0u;
    required = (uint32_t)(offsetof(struct canopus_services_v1, group_version) +
                          group + 1u);
    if (ctx->services->struct_size < required) return 0u;
    return ctx->services->group_version[group];
}

uint32_t ppg_system_battery_level(const struct canopus_context_v1 *ctx)
{
    if (!ctx || !canopus_services_has(ctx, CANOPUS_SVC_SYSTEM, 1u) ||
        !ctx->system || !ctx->system->battery_level) {
        return CANOPUS_SYSTEM_BATTERY_UNKNOWN;
    }
    return ctx->system->battery_level(ctx);
}

int32_t ppg_system_charging(const struct canopus_context_v1 *ctx)
{
    if (!ctx || !canopus_services_has(ctx, CANOPUS_SVC_SYSTEM, 1u) ||
        !ctx->system || !ctx->system->is_charging) {
        return CANOPUS_SVC_ERR_UNSUPPORTED;
    }
    return (int32_t)ctx->system->is_charging(ctx);
}

int ppg_open_topic(const struct canopus_context_v1 *ctx,
                          struct ppg_topic *topic)
{
    topic->fd = -1;
    topic->active = 0u;
    topic->last_read_rc = 0;
    topic->frames = 0u;
    topic->bytes = 0u;
    topic->reads = 0u;
    topic->empty = 0u;
    topic->errors = 0u;
    topic->busy = 0u;
    topic->lost = 0u;
    topic->stale_bytes = 0u;
    topic->batch_len = 0u;
    topic->batch_started_ms = 0u;
    topic->read_announced = 0u;
    ppg_configure_topic(topic);
    if (topic->virtual_kind != 0u) {
        topic->active = 1u;
        ppg_sleep_open(ctx, topic->virtual_kind);
        ppg_state.opened_count++;
        return 1;
    }
    topic->fd = ppg_uorb_open(topic->path);
    if (topic->fd < 0) {
        ppg_send_topic_error(ctx, topic, topic->fd);
        return 0;
    }
    topic->active = 1u;
    ppg_state.opened_count++;
    return 1;
}

static void ppg_apply_interval(const struct canopus_context_v1 *ctx,
                               const char *topic_name,
                               uint32_t interval_us)
{
    uint32_t i;
    int applied = 0;
    if (interval_us == 0u) return;
    for (i = 0u; i < ppg_state.topic_count; i++) {
        struct ppg_topic *topic = &ppg_state.topics[i];
        struct ppg_text_buf buf;
        int32_t rc;
        if (!topic->active || topic->fd < 0 ||
            !ppg_streq(topic->name, topic_name)) {
            continue;
        }
        rc = ppg_uorb_set_interval(topic->fd, interval_us);
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "PPG_INTERVAL topic=");
        ppg_buf_puts(&buf, topic_name);
        ppg_buf_puts(&buf, " requested_us=");
        ppg_buf_u32(&buf, interval_us);
        ppg_buf_puts(&buf, " rc=");
        ppg_buf_i32(&buf, rc);
        (void)ppg_send_text(ctx, &buf);
        applied = 1;
    }
    if (!applied) {
        struct ppg_text_buf buf;
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "PPG_INTERVAL topic=");
        ppg_buf_puts(&buf, topic_name);
        ppg_buf_puts(&buf, " requested_us=");
        ppg_buf_u32(&buf, interval_us);
        ppg_buf_puts(&buf, " rc=not_open");
        (void)ppg_send_text(ctx, &buf);
    }
}

void ppg_apply_intervals(const struct canopus_context_v1 *ctx,
                                const uint32_t intervals_us[PPG_INTERVAL_TOPIC_COUNT])
{
    uint32_t i;
    for (i = 0u; i < PPG_INTERVAL_TOPIC_COUNT; i++) {
        ppg_apply_interval(ctx, s_interval_topics[i], intervals_us[i]);
    }
}

int ppg_find_topic(const char *name)
{
    uint32_t i;
    for (i = 0u; i < ppg_state.topic_count; i++) {
        if (ppg_streq(ppg_state.topics[i].name, name)) return (int)i;
    }
    return -1;
}
