#include "ppg_internal.h"

/* uORB directory discovery, fallback probing, and topic announcement. */

static const char *const s_candidate_probe_names[] = {
    "mag0", "mag",
    "light0", "als0", "ambient_light0",
    "prox0", "proximity0",
    "offbody", "offbody0", "hall", "hall0",
    "temp", "temp0", "temp1", "temp2", "temp3",
};

static const char *const s_aux_topic_names[] = {
    "battery_state0",
    "board_temp0",
    "screen_status0",
    "work_mode0",
    "algo_blood_oxygen0",
    "algo_blood_oxygen1",
    "topic_data_spo20",
    "algo_all_day_event0",
    "algo_heartrate0",
    "algo_heartrate1",
    "algo_heartrate2",
    "algo_heartrate3",
    "algo_heartrate4",
    "algo_heartrate5",
    "algo_heartrate6",
    "algo_off_body0",
    "algo_pedometer0",
    "algo_wrist_tilt0",
    "topic_data_hr0",
    "topic_data_stress0",
    "topic_data_vigor0",
};


int ppg_is_aux_topic(const char *name)
{
    uint32_t i;
    if (!name) return 0;
    for (i = 0u;
         i < (uint32_t)(sizeof(s_aux_topic_names) /
                        sizeof(s_aux_topic_names[0]));
         i++) {
        if (ppg_streq(name, s_aux_topic_names[i])) return 1;
    }
    return 0;
}

static void ppg_add_discovered_topic(const char *entry_name,
                                     const char *topic_name)
{
    char path[PPG_PATH_MAX];
    uint32_t base;
    int found = 0;
    uint8_t id;
    if (!entry_name || !entry_name[0] || !topic_name || !topic_name[0] ||
        ppg_topic_exists(topic_name) ||
        ppg_state.topic_count >= PPG_MAX_TOPICS) {
        return;
    }
    ppg_copy_string(path, sizeof(path), PPG_UORB_DIR "/");
    base = ppg_strlen(path);
    ppg_copy_string(path + base, sizeof(path) - base, entry_name);
    id = ppg_known_id(topic_name, &found);
    if (!found) id = (uint8_t)(PPG_DYNAMIC_TOPIC_ID_BASE + ppg_state.topic_count);
    ppg_add_topic(topic_name, path, id);
}

static int ppg_probe_candidate_topic(const char *name)
{
    char path[PPG_PATH_MAX];
    uint32_t base;
    int fd;
    int found = 0;
    uint8_t id;
    if (!name || !name[0] || ppg_topic_exists(name) ||
        ppg_state.topic_count >= PPG_MAX_TOPICS) {
        return 0;
    }
    ppg_topic_path_for(name, path, sizeof(path));
    fd = ppg_uorb_open(path);
    if (fd < 0 && !ppg_is_aux_topic(name)) {
        ppg_copy_string(path, sizeof(path), PPG_UORB_DIR "/");
        base = ppg_strlen(path);
        ppg_copy_string(path + base, sizeof(path) - base, name);
        fd = ppg_uorb_open(path);
    }
    if (fd < 0) {
        return 0;
    }
    (void)canopus_fw_close(fd);
    id = ppg_known_id(name, &found);
    if (!found) id = (uint8_t)(PPG_DYNAMIC_TOPIC_ID_BASE + ppg_state.topic_count);
    ppg_add_topic(name, path, id);
    return 1;
}

static void ppg_buf_start_nodes(struct ppg_text_buf *buf)
{
    ppg_buf_init(buf);
    ppg_buf_puts(buf, "UORB_NODES count=");
    ppg_buf_u32(buf, ppg_state.topic_count);
    ppg_buf_puts(buf, " entries=");
}

void ppg_announce_topics(const struct canopus_context_v1 *ctx)
{
    struct ppg_text_buf buf;
    uint32_t i;
    int has_entry = 0;
    ppg_buf_start_nodes(&buf);
    for (i = 0u; i < ppg_state.topic_count; i++) {
        struct ppg_topic *topic = &ppg_state.topics[i];
        uint32_t need = 16u + ppg_strlen(topic->name);
        if (has_entry && buf.len + need > 448u) {
            (void)ppg_send_text(ctx, &buf);
            ppg_buf_start_nodes(&buf);
            has_entry = 0;
        }
        ppg_buf_u32(&buf, topic->id);
        ppg_buf_char(&buf, ':');
        ppg_buf_puts(&buf, topic->name);
        ppg_buf_char(&buf, ',');
        has_entry = 1;
    }
    (void)ppg_send_text(ctx, &buf);
    ppg_buf_init(&buf);
    ppg_buf_puts(&buf, "UORB_LIST source=");
    ppg_buf_puts(&buf, ppg_state.discovery_fallback ? "fallback" : "fs");
    ppg_buf_puts(&buf, " count=");
    ppg_buf_u32(&buf, ppg_state.topic_count);
    (void)ppg_send_text(ctx, &buf);
    ppg_tx_flush(ctx, 20u);
}

static void ppg_send_discovery_diag(
    const struct canopus_context_v1 *ctx,
    uint32_t fs_version,
    int fs_available,
    int fs_ops,
    int uorb_open_ok,
    uint32_t uorb_entries,
    uint32_t sensor_entries,
    int32_t last_readdir_rc,
    int dev_open_ok,
    uint32_t dev_entries,
    const char *first_name,
    uint32_t probed,
    uint32_t probe_found,
    int fallback)
{
    struct ppg_text_buf buf;
    ppg_buf_init(&buf);
    ppg_buf_puts(&buf, "UORB_DISCOVERY fs_v=");
    ppg_buf_u32(&buf, fs_version);
    ppg_buf_puts(&buf, " fs=");
    ppg_buf_u32(&buf, fs_available ? 1u : 0u);
    ppg_buf_puts(&buf, " ops=");
    ppg_buf_u32(&buf, fs_ops ? 1u : 0u);
    ppg_buf_puts(&buf, " uorb_open=");
    ppg_buf_u32(&buf, uorb_open_ok ? 1u : 0u);
    ppg_buf_puts(&buf, " entries=");
    ppg_buf_u32(&buf, uorb_entries);
    ppg_buf_puts(&buf, " sensor=");
    ppg_buf_u32(&buf, sensor_entries);
    ppg_buf_puts(&buf, " rrc=");
    ppg_buf_i32(&buf, last_readdir_rc);
    ppg_buf_puts(&buf, " dev_open=");
    ppg_buf_u32(&buf, dev_open_ok ? 1u : 0u);
    ppg_buf_puts(&buf, " dev_entries=");
    ppg_buf_u32(&buf, dev_entries);
    ppg_buf_puts(&buf, " first=");
    ppg_buf_puts(&buf, first_name && first_name[0] ? first_name : "-");
    ppg_buf_puts(&buf, " probed=");
    ppg_buf_u32(&buf, probed);
    ppg_buf_puts(&buf, " found=");
    ppg_buf_u32(&buf, probe_found);
    ppg_buf_puts(&buf, " fallback=");
    ppg_buf_u32(&buf, fallback ? 1u : 0u);
    (void)ppg_send_text(ctx, &buf);
}

int ppg_discover_topics(const struct canopus_context_v1 *ctx,
                               int announce, int *used_fallback)
{
    int fallback = 1;
    int enumeration_ok = 0;
    int fs_available = canopus_services_has(ctx, CANOPUS_SVC_FS, 1u);
    int fs_ops = fs_available && ctx->fs && ctx->fs->opendir &&
                 ctx->fs->readdir && ctx->fs->closedir;
    uint32_t fs_version = ppg_service_version(ctx, CANOPUS_SVC_FS);
    int uorb_open_ok = 0;
    uint32_t uorb_entries = 0u;
    uint32_t sensor_entries = 0u;
    int32_t last_readdir_rc = 0;
    int dev_open_ok = 0;
    uint32_t dev_entries = 0u;
    uint32_t probed = 0u;
    uint32_t probe_found = 0u;
    char first_name[20];
    struct ppg_text_buf dir_buf;
    int dir_has_entry = 0;
    uint32_t i;
    first_name[0] = '\0';
    if (ppg_state.topic_count > 0u && ppg_state.discovery_fallback == 0u) {
        if (used_fallback) *used_fallback = 0;
        if (announce) ppg_announce_topics(ctx);
        return (int)ppg_state.topic_count;
    }
    ppg_buf_init(&dir_buf);
    ppg_buf_puts(&dir_buf, "UORB_DIR names=");
    ppg_reset_topics();
    ppg_state.discovery_fallback = 1u;
    if (used_fallback) *used_fallback = 0;
    if (fs_available && fs_ops) {
        void *dir = ctx->fs->opendir(ctx, PPG_UORB_DIR);
        if (dir) {
            uorb_open_ok = 1;
            for (;;) {
                struct canopus_fs_dirent entry;
                int32_t rc = ctx->fs->readdir(ctx, dir, &entry);
                if (rc == 1) {
                    enumeration_ok = 1;
                    break;
                }
                if (rc < 0) {
                    last_readdir_rc = rc;
                    break;
                }
                uorb_entries++;
                if (entry.name[0] != '\0' &&
                    !(entry.name[0] == '.' &&
                      (entry.name[1] == '\0' ||
                       (entry.name[1] == '.' && entry.name[2] == '\0')))) {
                    char token[PPG_NAME_MAX];
                    uint32_t token_len;
                    if (!first_name[0]) {
                        ppg_copy_printable(first_name, sizeof(first_name),
                                           entry.name);
                    }
                    ppg_copy_token(token, sizeof(token), entry.name);
                    token_len = ppg_strlen(token);
                    if (token_len > 0u) {
                        if (dir_buf.len + token_len + 2u >=
                            sizeof(dir_buf.data)) {
                            (void)ppg_send_text(ctx, &dir_buf);
                            ppg_buf_init(&dir_buf);
                            ppg_buf_puts(&dir_buf, "UORB_DIR names=");
                            dir_has_entry = 0;
                        }
                        if (dir_has_entry) ppg_buf_char(&dir_buf, ',');
                        ppg_buf_puts(&dir_buf, token);
                        dir_has_entry = 1;
                    }
                }
                {
                    char entry_name[PPG_NAME_MAX];
                    const char *topic_name;
                    ppg_copy_token(entry_name, sizeof(entry_name), entry.name);
                    if (!entry_name[0]) continue;
                    if (ppg_starts_with(entry_name, PPG_UORB_PREFIX)) {
                        topic_name = entry_name + PPG_UORB_PREFIX_LEN;
                        if (!topic_name[0]) continue;
                        sensor_entries++;
                    } else {
                        topic_name = entry_name;
                    }
                    if (!ppg_topic_exists(topic_name) &&
                        ppg_state.topic_count >= PPG_MAX_TOPICS) {
                        enumeration_ok = 0;
                        break;
                    }
                    ppg_add_discovered_topic(entry_name, topic_name);
                }
            }
            if (dir_has_entry) {
                (void)ppg_send_text(ctx, &dir_buf);
            } else {
                ppg_buf_init(&dir_buf);
                ppg_buf_puts(&dir_buf, "UORB_DIR names=");
                (void)ppg_send_text(ctx, &dir_buf);
            }
            ppg_buf_init(&dir_buf);
            ppg_buf_puts(&dir_buf, "UORB_DIR_DONE count=");
            ppg_buf_u32(&dir_buf, uorb_entries);
            (void)ppg_send_text(ctx, &dir_buf);
            (void)ctx->fs->closedir(ctx, dir);
            ppg_tx_flush(ctx, 20u);
        }
    }
    if (!enumeration_ok && fs_available && fs_ops) {
        void *devdir = ctx->fs->opendir(ctx, "/dev");
        if (devdir) {
            dev_open_ok = 1;
            for (i = 0u; i < 8u; i++) {
                struct canopus_fs_dirent entry;
                int32_t rc = ctx->fs->readdir(ctx, devdir, &entry);
                if (rc != 0) break;
                dev_entries++;
            }
            (void)ctx->fs->closedir(ctx, devdir);
        }
    }
    if (!enumeration_ok || ppg_state.topic_count == 0u) {
        ppg_add_known_fallback();
        for (i = 0u;
             i < (uint32_t)(sizeof(s_candidate_probe_names) /
                            sizeof(s_candidate_probe_names[0]));
             i++) {
            if (ppg_state.topic_count >= PPG_MAX_TOPICS) break;
            if (ppg_topic_exists(s_candidate_probe_names[i])) continue;
            probed++;
            if (ppg_probe_candidate_topic(s_candidate_probe_names[i])) {
                probe_found++;
            }
        }
        for (i = 0u;
             i < (uint32_t)(sizeof(s_aux_topic_names) /
                            sizeof(s_aux_topic_names[0]));
             i++) {
            if (ppg_state.topic_count >= PPG_MAX_TOPICS) break;
            if (ppg_topic_exists(s_aux_topic_names[i])) continue;
            probed++;
            if (ppg_probe_candidate_topic(s_aux_topic_names[i])) {
                probe_found++;
            }
        }
        fallback = 1;
    } else {
        fallback = 0;
    }
    ppg_sleep_add_topics();
    ppg_state.discovery_fallback = fallback ? 1u : 0u;
    if (used_fallback) *used_fallback = fallback;
    if (announce) {
        ppg_send_discovery_diag(ctx, fs_version, fs_available, fs_ops,
                                uorb_open_ok, uorb_entries, sensor_entries,
                                last_readdir_rc, dev_open_ok, dev_entries,
                                first_name, probed, probe_found, fallback);
        ppg_announce_topics(ctx);
    }
    return (int)ppg_state.topic_count;
}
