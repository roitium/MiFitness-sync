#include "ppg_internal.h"
#include "canopus_ui.h"

/* Custom Kairo UI pages:
 *  - binary KUI packets upload/list/delete/notify templates (see ppg_ui_doc.c)
 *  - the page is registered as a managed launcher app and rendered on demand
 *  - templates persist in the module private FS or stay in RAM when persist=false
 *  - notification action events open the notification's bound template */

#define PPG_UI_PERSIST_SLOTS 8u
#define PPG_UI_VOLATILE_SLOTS 4u
#define PPG_UI_FILL_SLOTS 8u
#define PPG_UI_KV_INDEX "kui_ids"
#define PPG_UI_KV_LAST "kui_last"
#define PPG_KUI_HEADER 16u
#define PPG_KUI_DATA_MAX (CANOPUS_CONNECT_DATA_MAX - PPG_KUI_HEADER)

#define PPG_KUI_TYPE_STORE 1u
#define PPG_KUI_TYPE_DELETE 2u
#define PPG_KUI_TYPE_NOTIFY 3u
#define PPG_KUI_TYPE_REPLY 4u
#define PPG_KUI_TYPE_FILL 5u

#define PPG_KUI_OK 0u
#define PPG_KUI_ERR_MAGIC 1u
#define PPG_KUI_ERR_TYPE 2u
#define PPG_KUI_ERR_PACKET 3u
#define PPG_KUI_ERR_ID 4u
#define PPG_KUI_ERR_SIZE 5u
#define PPG_KUI_ERR_OFFSET 6u
#define PPG_KUI_ERR_FULL 7u
#define PPG_KUI_ERR_HASH 8u
#define PPG_KUI_ERR_JSON 9u
#define PPG_KUI_ERR_NOTFOUND 10u
#define PPG_KUI_ERR_NOMEM 11u
#define PPG_KUI_ERR_FS 12u
#define PPG_KUI_ERR_UNSUPPORTED 13u

static const char s_page_title[] = "Kairo";
static const char s_status_label[] = "状态";
static const char s_close_label[] = "返回";
static const char s_close_detail[] = "回到通知详情";
static const char s_missing_body[] = "页面不存在或已删除";
static const char s_missing_value[] = "请从手机重新发送模板";
static const char s_welcome_label[] = "欢迎使用 Kairo 喵";
static const char s_gallery_label[] = "组件 Gallery";
static const char s_gallery_back_label[] = "返回欢迎页";
static const char s_gallery_back_detail[] = "回到欢迎页";
static const char s_kairo_icon[] = "/data/canopus/kairo_icon.bin";

enum {
    PPG_BUILTIN_WELCOME = 0u,
    PPG_BUILTIN_GALLERY = 1u,
    PPG_BUILTIN_MISSING = 2u,
};

struct ppg_ui_persist_slot {
    uint8_t used;
    uint8_t id;
};

struct ppg_ui_volatile_slot {
    uint8_t used;
    uint8_t id;
    uint16_t len;
    uint8_t *doc;
};

struct ppg_ui_fill_slot {
    uint8_t used;
    uint8_t id;
    uint16_t len;
    uint8_t *doc;
    uint32_t used_at;
};

static struct ppg_ui_persist_slot s_persist[PPG_UI_PERSIST_SLOTS];
static struct ppg_ui_volatile_slot s_volatile[PPG_UI_VOLATILE_SLOTS];
static struct ppg_ui_fill_slot s_fills[PPG_UI_FILL_SLOTS];
static uint32_t s_fill_clock;
#define PPG_UI_STATE_SLOTS 32u
struct ppg_ui_state_slot {
    uint8_t used;
    uint8_t id;
    uint8_t value;
    uint32_t used_at;
    char key[25];
};
static struct ppg_ui_state_slot s_state[PPG_UI_STATE_SLOTS];
static uint32_t s_state_clock;
static uint8_t s_persist_count;

static uint8_t *s_rx;
static uint16_t s_rx_len;
static uint16_t s_rx_total;
static uint16_t s_rx_id;
static uint32_t s_rx_hash;
static uint8_t s_rx_active;
static uint8_t s_rx_type;

static int32_t s_app_id;
static uint8_t s_entry_registered;
static uint8_t s_open_pending;
static uint8_t s_requested_id;

static uint8_t s_active_id;
static uint8_t s_last_id;
static uint8_t s_current_page;
static uint8_t s_page_count;
static uint8_t s_node_count;
static uint8_t s_using_doc;
static uint8_t s_builtin_view;
static uint8_t s_back_stack[PPG_UI_MAX_PAGES];
static uint8_t s_back_depth;
static struct ppg_ui_action_meta s_actions[PPG_UI_MAX_TOTAL_NODES];
static struct canopus_ui_context_v1 *s_active_ui;
static uint8_t s_page_live;
static uint8_t s_refresh_pending;

static int32_t ppg_notify_page_on_open(const struct canopus_context_v1 *ctx,
                                       struct canopus_ui_context_v1 *ui,
                                       void *user_data);

static uint32_t ppg_ui_fnv1a(const uint8_t *data, uint32_t len)
{
    uint32_t h = 2166136261u;
    uint32_t i;
    for (i = 0u; i < len; i++) {
        h ^= (uint32_t)data[i];
        h *= 16777619u;
    }
    return h;
}

static void ppg_ui_file_name(uint8_t id, char *out)
{
    char digits[4];
    uint32_t n = 0u;
    uint32_t v = id;
    uint32_t pos = 0u;
    uint32_t i;
    out[pos++] = 'u';
    out[pos++] = 'i';
    out[pos++] = '_';
    while (v > 0u && n < sizeof(digits)) {
        digits[n++] = (char)('0' + (v % 10u));
        v /= 10u;
    }
    while (n > 0u) out[pos++] = digits[--n];
    out[pos++] = '.';
    out[pos++] = 'j';
    out[pos++] = 'o';
    out[pos++] = 'n';
    out[pos] = '\0';
    (void)i;
}

static void ppg_ui_index_save(const struct canopus_context_v1 *ctx)
{
    char index[PPG_UI_PERSIST_SLOTS * 4u + 1u];
    uint32_t pos = 0u;
    uint32_t i;
    if (!ctx || !ctx->kv || !ctx->kv->set_string) return;
    index[0] = '\0';
    for (i = 0u; i < s_persist_count && i < PPG_UI_PERSIST_SLOTS; i++) {
        uint8_t v = s_persist[i].id;
        char digits[3];
        uint32_t n = 0u;
        if (i > 0u) index[pos++] = ',';
        while (v > 0u && n < sizeof(digits)) {
            digits[n++] = (char)('0' + (v % 10u));
            v /= 10u;
        }
        while (n > 0u) index[pos++] = digits[--n];
    }
    index[pos] = '\0';
    if (pos == 0u) (void)ctx->kv->remove(ctx, PPG_UI_KV_INDEX);
    else (void)ctx->kv->set_string(ctx, PPG_UI_KV_INDEX, index);
}

static void ppg_ui_index_load(const struct canopus_context_v1 *ctx)
{
    char index[PPG_UI_PERSIST_SLOTS * 4u + 8u];
    int32_t n;
    int32_t i;
    s_persist_count = 0u;
    if (!ctx || !ctx->kv || !ctx->kv->get_string || !ctx->fs || !ctx->fs->exists)
        return;
    n = ctx->kv->get_string(ctx, PPG_UI_KV_INDEX, index, sizeof(index));
    if (n <= 0) return;
    i = 0;
    while (i < n && s_persist_count < PPG_UI_PERSIST_SLOTS) {
        uint32_t id = 0u;
        uint32_t digits = 0u;
        char name[16];
        while (i < n && (index[i] < '0' || index[i] > '9')) i++;
        while (i < n && index[i] >= '0' && index[i] <= '9') {
            id = id * 10u + (uint32_t)(index[i] - '0');
            digits++;
            i++;
        }
        if (digits == 0u || id == 0u || id > 255u) continue;
        {
            uint32_t k;
            int duplicate = 0;
            for (k = 0u; k < s_persist_count; k++) {
                if (s_persist[k].id == (uint8_t)id) duplicate = 1;
            }
            if (duplicate) continue;
        }
        ppg_ui_file_name((uint8_t)id, name);
        if (ctx->fs->exists(ctx, name) <= 0) continue;
        s_persist[s_persist_count].used = 1u;
        s_persist[s_persist_count].id = (uint8_t)id;
        s_persist_count++;
    }
}

static uint8_t ppg_ui_last_load(const struct canopus_context_v1 *ctx)
{
    char buf[8];
    int32_t n;
    int32_t i;
    uint32_t id = 0u;
    uint32_t digits = 0u;
    if (!ctx || !ctx->kv || !ctx->kv->get_string) return 0u;
    n = ctx->kv->get_string(ctx, PPG_UI_KV_LAST, buf, sizeof(buf));
    if (n <= 0) return 0u;
    for (i = 0; i < n; i++) {
        if (buf[i] >= '0' && buf[i] <= '9') {
            id = id * 10u + (uint32_t)(buf[i] - '0');
            digits++;
            if (id > 255u) return 0u;
        } else if (digits > 0u) {
            break;
        }
    }
    return (digits > 0u && id > 0u) ? (uint8_t)id : 0u;
}

static void ppg_ui_last_save(const struct canopus_context_v1 *ctx, uint8_t id)
{
    char digits[3];
    char out[4];
    uint32_t n = 0u;
    uint32_t pos = 0u;
    uint32_t v = id;
    if (!ctx || !ctx->kv) return;
    if (id == 0u) {
        if (ctx->kv->remove) (void)ctx->kv->remove(ctx, PPG_UI_KV_LAST);
        return;
    }
    while (v > 0u && n < sizeof(digits)) {
        digits[n++] = (char)('0' + (v % 10u));
        v /= 10u;
    }
    while (n > 0u) out[pos++] = digits[--n];
    out[pos] = '\0';
    if (ctx->kv->set_string) (void)ctx->kv->set_string(ctx, PPG_UI_KV_LAST, out);
}

static int ppg_ui_persist_find(uint8_t id)
{
    uint32_t i;
    for (i = 0u; i < s_persist_count; i++) {
        if (s_persist[i].used && s_persist[i].id == id) return (int)i;
    }
    return -1;
}

static void ppg_ui_remove_persist_file(const struct canopus_context_v1 *ctx,
                                       uint8_t id)
{
    char name[16];
    if (!ctx || !ctx->fs || !ctx->fs->remove) return;
    ppg_ui_file_name(id, name);
    (void)ctx->fs->remove(ctx, name);
}

static void ppg_ui_persist_remove_entry(const struct canopus_context_v1 *ctx,
                                        uint8_t id, int remove_file)
{
    int idx = ppg_ui_persist_find(id);
    uint32_t i;
    if (idx < 0) return;
    if (remove_file) ppg_ui_remove_persist_file(ctx, id);
    for (i = (uint32_t)idx; i + 1u < s_persist_count; i++)
        s_persist[i] = s_persist[i + 1u];
    s_persist_count--;
    s_persist[s_persist_count].used = 0u;
    s_persist[s_persist_count].id = 0u;
}

static void ppg_ui_touch_persist(const struct canopus_context_v1 *ctx, uint8_t id)
{
    int idx = ppg_ui_persist_find(id);
    uint32_t i;
    struct ppg_ui_persist_slot slot;
    if (idx <= 0) return;
    slot = s_persist[idx];
    for (i = (uint32_t)idx; i > 0u; i--) s_persist[i] = s_persist[i - 1u];
    s_persist[0] = slot;
    ppg_ui_index_save(ctx);
}

static int ppg_ui_volatile_find(uint8_t id)
{
    uint32_t i;
    for (i = 0u; i < PPG_UI_VOLATILE_SLOTS; i++) {
        if (s_volatile[i].used && s_volatile[i].id == id) return (int)i;
    }
    return -1;
}

static void ppg_ui_volatile_remove(const struct canopus_context_v1 *ctx,
                                   uint8_t id, int compact)
{
    int idx = ppg_ui_volatile_find(id);
    if (idx < 0) return;
    if (s_volatile[idx].doc && ctx && ctx->mem && ctx->mem->free)
        ctx->mem->free(ctx, s_volatile[idx].doc);
    s_volatile[idx].doc = 0;
    s_volatile[idx].used = 0u;
    s_volatile[idx].id = 0u;
    s_volatile[idx].len = 0u;
    if (compact) {
        uint32_t i;
        for (i = (uint32_t)idx; i + 1u < PPG_UI_VOLATILE_SLOTS; i++) {
            if (!s_volatile[i + 1u].used) break;
            s_volatile[i] = s_volatile[i + 1u];
            s_volatile[i + 1u].used = 0u;
            s_volatile[i + 1u].doc = 0;
            s_volatile[i + 1u].id = 0u;
            s_volatile[i + 1u].len = 0u;
        }
    }
}

static int ppg_ui_volatile_store(const struct canopus_context_v1 *ctx,
                                 uint8_t id, const uint8_t *doc, uint16_t len)
{
    int idx = ppg_ui_volatile_find(id);
    uint8_t *copy;
    uint32_t slot;
    if (!ctx || !ctx->mem || !ctx->mem->alloc) return 0;
    copy = (uint8_t *)ctx->mem->alloc(ctx, len);
    if (!copy) return 0;
    ppg_copy_bytes(copy, doc, len);
    if (idx >= 0) {
        if (s_volatile[idx].doc) ctx->mem->free(ctx, s_volatile[idx].doc);
        s_volatile[idx].doc = copy;
        s_volatile[idx].len = len;
        return 1;
    }
    /* If this id was persistent, a temporary replacement supersedes it. */
    if (ppg_ui_persist_find(id) >= 0) {
        ppg_ui_persist_remove_entry(ctx, id, 1);
        ppg_ui_index_save(ctx);
    }
    slot = PPG_UI_VOLATILE_SLOTS;
    for (uint32_t i = 0u; i < PPG_UI_VOLATILE_SLOTS; i++) {
        if (!s_volatile[i].used) {
            slot = i;
            break;
        }
    }
    if (slot == PPG_UI_VOLATILE_SLOTS) {
        /* Bounded LRU: reuse the oldest slot. */
        if (s_volatile[0].doc) ctx->mem->free(ctx, s_volatile[0].doc);
        for (uint32_t i = 1u; i < PPG_UI_VOLATILE_SLOTS; i++)
            s_volatile[i - 1u] = s_volatile[i];
        slot = PPG_UI_VOLATILE_SLOTS - 1u;
        s_volatile[slot].doc = 0;
    }
    s_volatile[slot].used = 1u;
    s_volatile[slot].id = id;
    s_volatile[slot].len = len;
    s_volatile[slot].doc = copy;
    return 1;
}

static int ppg_ui_fill_find(uint8_t id)
{
    uint32_t i;
    for (i = 0u; i < PPG_UI_FILL_SLOTS; i++) {
        if (s_fills[i].used && s_fills[i].id == id) return (int)i;
    }
    return -1;
}

static void ppg_ui_fill_get(uint8_t id, const uint8_t **out,
                            uint16_t *out_len);

static void ppg_ui_state_clear_id(uint8_t id)
{
    uint32_t i;
    for (i = 0u; i < PPG_UI_STATE_SLOTS; i++) {
        if (s_state[i].used && s_state[i].id == id) {
            s_state[i].used = 0u;
            s_state[i].id = 0u;
            s_state[i].value = 0u;
            s_state[i].key[0] = '\0';
        }
    }
}

static void ppg_ui_state_clear_all(void)
{
    uint32_t i;
    for (i = 0u; i < PPG_UI_STATE_SLOTS; i++) {
        s_state[i].used = 0u;
        s_state[i].id = 0u;
        s_state[i].value = 0u;
        s_state[i].used_at = 0u;
        s_state[i].key[0] = '\0';
    }
    s_state_clock = 0u;
}

static void ppg_ui_state_copy(uint8_t id, struct ppg_ui_state_entry *out,
                              uint8_t *out_count)
{
    uint32_t i;
    uint8_t n = 0u;
    if (!out || !out_count) return;
    for (i = 0u; i < PPG_UI_STATE_SLOTS && n < PPG_UI_STATE_MAX; i++) {
        if (!s_state[i].used || s_state[i].id != id) continue;
        out[n].used = 1u;
        out[n].id = s_state[i].id;
        out[n].value = s_state[i].value ? 1u : 0u;
        out[n].used_at = s_state[i].used_at;
        ppg_copy_string(out[n].key, sizeof(out[n].key), s_state[i].key);
        n++;
    }
    *out_count = n;
}

static void ppg_ui_state_toggle(uint8_t id, const char *key)
{
    uint32_t i;
    uint32_t slot = PPG_UI_STATE_SLOTS;
    const uint8_t *fill = 0;
    uint16_t fill_len = 0u;
    uint8_t value = 0u;
    if (!key || key[0] == '\0') return;
    for (i = 0u; i < PPG_UI_STATE_SLOTS; i++) {
        if (s_state[i].used && s_state[i].id == id &&
            ppg_streq(s_state[i].key, key)) {
            s_state[i].value = s_state[i].value ? 0u : 1u;
            s_state[i].used_at = ++s_state_clock;
            return;
        }
    }
    ppg_ui_fill_get(id, &fill, &fill_len);
    if (!ppg_ui_fill_bool_value(fill, fill_len, key, &value)) value = 0u;
    value = value ? 0u : 1u;
    for (i = 0u; i < PPG_UI_STATE_SLOTS; i++) {
        if (!s_state[i].used) {
            slot = i;
            break;
        }
    }
    if (slot == PPG_UI_STATE_SLOTS) {
        slot = 0u;
        for (i = 1u; i < PPG_UI_STATE_SLOTS; i++) {
            if (s_state[i].used_at < s_state[slot].used_at) slot = i;
        }
    }
    s_state[slot].used = 1u;
    s_state[slot].id = id;
    s_state[slot].value = value;
    s_state[slot].used_at = ++s_state_clock;
    ppg_copy_string(s_state[slot].key, sizeof(s_state[slot].key), key);
}

static void ppg_ui_fill_remove(const struct canopus_context_v1 *ctx, uint8_t id)
{
    int idx = ppg_ui_fill_find(id);
    if (idx < 0) return;
    if (s_fills[idx].doc && ctx && ctx->mem && ctx->mem->free)
        ctx->mem->free(ctx, s_fills[idx].doc);
    s_fills[idx].doc = 0;
    s_fills[idx].used = 0u;
    s_fills[idx].id = 0u;
    s_fills[idx].len = 0u;
    s_fills[idx].used_at = 0u;
    ppg_ui_state_clear_id(id);
}

static int ppg_ui_fill_store(const struct canopus_context_v1 *ctx, uint8_t id,
                             const uint8_t *doc, uint16_t len)
{
    uint8_t *copy;
    int idx;
    uint32_t slot;
    if (!ctx || !ctx->mem || !ctx->mem->alloc || !doc || len == 0u ||
        len > PPG_UI_FILL_MAX)
        return 0;
    copy = (uint8_t *)ctx->mem->alloc(ctx, len);
    if (!copy) return 0;
    ppg_copy_bytes(copy, doc, len);
    idx = ppg_ui_fill_find(id);
    if (idx >= 0) {
        if (s_fills[idx].doc) ctx->mem->free(ctx, s_fills[idx].doc);
        s_fills[idx].doc = copy;
        s_fills[idx].len = len;
        s_fills[idx].used_at = ++s_fill_clock;
        ppg_ui_state_clear_id(id);
        return 1;
    }
    slot = PPG_UI_FILL_SLOTS;
    for (uint32_t i = 0u; i < PPG_UI_FILL_SLOTS; i++) {
        if (!s_fills[i].used) {
            slot = i;
            break;
        }
    }
    if (slot == PPG_UI_FILL_SLOTS) {
        slot = 0u;
        for (uint32_t i = 1u; i < PPG_UI_FILL_SLOTS; i++) {
            if (s_fills[i].used_at < s_fills[slot].used_at) slot = i;
        }
        if (s_fills[slot].doc) ctx->mem->free(ctx, s_fills[slot].doc);
        s_fills[slot].doc = 0;
    }
    s_fills[slot].used = 1u;
    s_fills[slot].id = id;
    s_fills[slot].len = len;
    s_fills[slot].doc = copy;
    s_fills[slot].used_at = ++s_fill_clock;
    ppg_ui_state_clear_id(id);
    return 1;
}

static void ppg_ui_fill_get(uint8_t id, const uint8_t **out, uint16_t *out_len)
{
    int idx = ppg_ui_fill_find(id);
    *out = 0;
    *out_len = 0u;
    if (idx < 0 || !s_fills[idx].doc) return;
    s_fills[idx].used_at = ++s_fill_clock;
    *out = s_fills[idx].doc;
    *out_len = s_fills[idx].len;
}

static void ppg_ui_fill_clear_all(const struct canopus_context_v1 *ctx)
{
    uint32_t i;
    for (i = 0u; i < PPG_UI_FILL_SLOTS; i++) {
        if (s_fills[i].doc && ctx && ctx->mem && ctx->mem->free)
            ctx->mem->free(ctx, s_fills[i].doc);
        s_fills[i].doc = 0;
        s_fills[i].used = 0u;
        s_fills[i].id = 0u;
        s_fills[i].len = 0u;
        s_fills[i].used_at = 0u;
    }
    s_fill_clock = 0u;
    ppg_ui_state_clear_all();
}

static int ppg_ui_resolve(const struct canopus_context_v1 *ctx, uint8_t id,
                          const uint8_t **out, uint16_t *out_len,
                          uint8_t *out_temp)
{
    int vidx;
    int pidx;
    if (!ctx || id == 0u || !out || !out_len || !out_temp) return 0;
    vidx = ppg_ui_volatile_find(id);
    if (vidx >= 0 && s_volatile[vidx].doc) {
        *out = s_volatile[vidx].doc;
        *out_len = s_volatile[vidx].len;
        *out_temp = 0u;
        return 1;
    }
    pidx = ppg_ui_persist_find(id);
    if (pidx >= 0 && ctx->fs && ctx->fs->read_all && ctx->mem && ctx->mem->alloc &&
        ctx->mem->free) {
        char name[16];
        uint8_t *buf;
        int32_t n;
        ppg_ui_file_name(id, name);
        buf = (uint8_t *)ctx->mem->alloc(ctx, PPG_UI_DOC_MAX);
        if (!buf) return 0;
        n = ctx->fs->read_all(ctx, name, buf, PPG_UI_DOC_MAX);
        if (n <= 0 || n > (int32_t)PPG_UI_DOC_MAX) {
            ctx->mem->free(ctx, buf);
            return 0;
        }
        *out = buf;
        *out_len = (uint16_t)n;
        *out_temp = 1u;
        return 1;
    }
    return 0;
}

int ppg_notify_page_has_template(const struct canopus_context_v1 *ctx,
                                 uint32_t template_id)
{
    uint8_t id = (uint8_t)template_id;
    if (!ctx || template_id == 0u || template_id > 255u) return 0;
    if (ppg_ui_volatile_find(id) >= 0) return 1;
    if (ppg_ui_persist_find(id) >= 0) return 1;
    return 0;
}

static uint16_t ppg_ui_store_persist(const struct canopus_context_v1 *ctx,
                                     uint8_t id, const uint8_t *doc, uint16_t len)
{
    char name[16];
    int pidx;
    int32_t rc;
    if (!ctx->fs || !ctx->fs->write_all) return PPG_KUI_ERR_FS;
    ppg_ui_volatile_remove(ctx, id, 1);
    pidx = ppg_ui_persist_find(id);
    if (pidx >= 0) {
        if (pidx > 0) ppg_ui_touch_persist(ctx, id);
    } else {
        if (s_persist_count >= PPG_UI_PERSIST_SLOTS) {
            uint8_t old_id = s_persist[s_persist_count - 1u].id;
            ppg_ui_remove_persist_file(ctx, old_id);
            s_persist_count--;
        }
        for (uint32_t i = s_persist_count; i > 0u; i--)
            s_persist[i] = s_persist[i - 1u];
        s_persist[0].used = 1u;
        s_persist[0].id = id;
        s_persist_count++;
    }
    ppg_ui_file_name(id, name);
    rc = ctx->fs->write_all(ctx, name, doc, len);
    if (rc < 0) return PPG_KUI_ERR_FS;
    ppg_ui_index_save(ctx);
    return PPG_KUI_OK;
}

static uint16_t ppg_ui_store_finalize(const struct canopus_context_v1 *ctx,
                                      uint8_t id, uint32_t hash, uint16_t total)
{
    uint8_t persist = 1u;
    uint8_t pages = 0u;
    if (!s_rx || s_rx_len != total || total == 0u) return PPG_KUI_ERR_PACKET;
    if (ppg_ui_fnv1a(s_rx, total) != hash) return PPG_KUI_ERR_HASH;
    if (!ppg_ui_validate_document(s_rx, total, id, &persist, &pages))
        return PPG_KUI_ERR_JSON;
    ppg_ui_state_clear_id(id);
    if (persist) return ppg_ui_store_persist(ctx, id, s_rx, total);
    if (ppg_ui_persist_find(id) >= 0) {
        ppg_ui_persist_remove_entry(ctx, id, 1);
        ppg_ui_index_save(ctx);
    }
    if (!ppg_ui_volatile_store(ctx, id, s_rx, total)) return PPG_KUI_ERR_NOMEM;
    return PPG_KUI_OK;
}

static uint16_t ppg_ui_fill_finalize(const struct canopus_context_v1 *ctx,
                                     uint8_t id, uint32_t hash, uint16_t total)
{
    if (!s_rx || s_rx_len != total || total == 0u) return PPG_KUI_ERR_PACKET;
    if (ppg_ui_fnv1a(s_rx, total) != hash) return PPG_KUI_ERR_HASH;
    if (!ppg_ui_validate_fill(s_rx, total)) return PPG_KUI_ERR_JSON;
    if (!ppg_ui_fill_store(ctx, id, s_rx, total)) return PPG_KUI_ERR_NOMEM;
    ppg_ui_state_clear_id(id);
    if (s_page_live && s_active_id == id && s_active_ui) s_refresh_pending = 1u;
    return PPG_KUI_OK;
}

static void ppg_ui_rx_reset(const struct canopus_context_v1 *ctx)
{
    if (s_rx && ctx && ctx->mem && ctx->mem->free) ctx->mem->free(ctx, s_rx);
    s_rx = 0;
    s_rx_len = 0u;
    s_rx_total = 0u;
    s_rx_id = 0u;
    s_rx_hash = 0u;
    s_rx_active = 0u;
    s_rx_type = 0u;
}

static void ppg_ui_reply(const struct canopus_context_v1 *ctx, uint8_t seq,
                         uint8_t id, uint16_t code, uint32_t hash)
{
    uint8_t pkt[PPG_KUI_HEADER];
    int32_t rc;
    if (!ctx || !ctx->connect || !ctx->connect->send) return;
    ppg_copy_bytes(pkt, "KUI", 3u);
    pkt[3] = PPG_KUI_TYPE_REPLY;
    pkt[4] = seq;
    pkt[5] = id;
    ppg_put_u16(pkt + 6, 0u);
    ppg_put_u16(pkt + 8, 0u);
    ppg_put_u16(pkt + 10, code);
    ppg_put_u32(pkt + 12, hash);
    rc = ctx->connect->send(ctx, CANOPUS_CONNECT_BINARY, pkt, sizeof(pkt));
    if (rc == CANOPUS_SVC_ERR_BUSY) {
        ppg_tx_flush(ctx, 3u);
        (void)ctx->connect->send(ctx, CANOPUS_CONNECT_BINARY, pkt, sizeof(pkt));
    }
}

int ppg_notify_page_on_connect(const struct canopus_context_v1 *ctx,
                               uint32_t kind, const void *data, uint32_t len)
{
    const uint8_t *pkt = (const uint8_t *)data;
    uint8_t type;
    uint8_t seq = 0u;
    uint8_t id;
    uint16_t offset;
    uint16_t total;
    uint32_t hash;
    uint32_t chunk_len;
    uint16_t code = PPG_KUI_OK;
    uint32_t reply_hash = 0u;

    if (kind != CANOPUS_CONNECT_BINARY) return 0;
    if (!ctx || !pkt) return 1;
    if (len < 3u) return 1;
    if (pkt[0] != 'K' || pkt[1] != 'U' || pkt[2] != 'I') return 0;
    if (len >= 5u) seq = pkt[4];
    if (len < PPG_KUI_HEADER) {
        ppg_ui_reply(ctx, seq, 0u, PPG_KUI_ERR_PACKET, 0u);
        return 1;
    }
    /* Header (16 bytes): "KUI", type, seq, id, u16 chunk_len, u16 offset,
     * u16 total/code, u32 hash, payload. */
    type = pkt[3];
    seq = pkt[4];
    id = pkt[5];
    chunk_len = ppg_get_u16(pkt + 6);
    offset = ppg_get_u16(pkt + 8);
    total = ppg_get_u16(pkt + 10);
    hash = ppg_get_u32(pkt + 12);
    if (chunk_len != len - PPG_KUI_HEADER || chunk_len > PPG_KUI_DATA_MAX) {
        ppg_ui_reply(ctx, seq, id, PPG_KUI_ERR_PACKET, 0u);
        return 1;
    }
    if (type == PPG_KUI_TYPE_STORE || type == PPG_KUI_TYPE_FILL) {
        uint16_t max_total = type == PPG_KUI_TYPE_STORE ? PPG_UI_DOC_MAX
                                                        : PPG_UI_FILL_MAX;
        if (id == 0u) code = PPG_KUI_ERR_ID;
        else if (total == 0u || total > max_total || chunk_len == 0u ||
                 (uint32_t)offset + chunk_len > (uint32_t)total)
            code = PPG_KUI_ERR_PACKET;
        else if (offset == 0u) {
            ppg_ui_rx_reset(ctx);
            if (!ctx->mem || !ctx->mem->alloc) code = PPG_KUI_ERR_NOMEM;
            else {
                s_rx = (uint8_t *)ctx->mem->alloc(ctx, max_total);
                if (!s_rx) code = PPG_KUI_ERR_NOMEM;
                else {
                    s_rx_active = 1u;
                    s_rx_type = type;
                    s_rx_id = (uint16_t)id;
                    s_rx_total = total;
                    s_rx_hash = hash;
                    s_rx_len = 0u;
                }
            }
        } else if (!s_rx_active) code = PPG_KUI_ERR_OFFSET;
        else if (s_rx_type != type || s_rx_id != id || s_rx_total != total ||
                 s_rx_hash != hash)
            code = PPG_KUI_ERR_PACKET;
        else if (offset != s_rx_len) code = PPG_KUI_ERR_OFFSET;
        if (code == PPG_KUI_OK) {
            ppg_copy_bytes(s_rx + offset, pkt + PPG_KUI_HEADER, chunk_len);
            s_rx_len = (uint16_t)(offset + chunk_len);
            if (s_rx_len > s_rx_total) code = PPG_KUI_ERR_PACKET;
            else if (s_rx_len == s_rx_total) {
                if (type == PPG_KUI_TYPE_STORE)
                    code = ppg_ui_store_finalize(ctx, (uint8_t)id, hash, total);
                else
                    code = ppg_ui_fill_finalize(ctx, (uint8_t)id, hash, total);
                reply_hash = hash;
                ppg_ui_rx_reset(ctx);
                ppg_ui_reply(ctx, seq, id, code, reply_hash);
                return 1;
            } else {
                /* Intermediate chunk: the phone streams the next packet. */
                return 1;
            }
        }
        ppg_ui_rx_reset(ctx);
        ppg_ui_reply(ctx, seq, id, code, 0u);
        return 1;
    }
    if (type == PPG_KUI_TYPE_DELETE) {
        if (id == 0u) code = PPG_KUI_ERR_ID;
        else if (chunk_len != 0u || total != 0u || offset != 0u) code = PPG_KUI_ERR_PACKET;
        else {
            ppg_ui_volatile_remove(ctx, id, 1);
            ppg_ui_fill_remove(ctx, id);
            if (s_active_id == id && s_page_live) s_refresh_pending = 0u;
            if (s_last_id == id) {
                s_last_id = 0u;
                ppg_ui_last_save(ctx, 0u);
            }
            if (ppg_ui_persist_find(id) >= 0) {
                ppg_ui_persist_remove_entry(ctx, id, 1);
                ppg_ui_index_save(ctx);
            }
        }
        ppg_ui_reply(ctx, seq, id, code, 0u);
        return 1;
    }
    if (type == PPG_KUI_TYPE_NOTIFY) {
        if (id == 0u) code = PPG_KUI_ERR_ID;
        else if (chunk_len != 0u || total != 0u || offset != 0u) code = PPG_KUI_ERR_PACKET;
        else if (!ppg_notify_page_has_template(ctx, id)) code = PPG_KUI_ERR_NOTFOUND;
        else {
            if (ctx->display && ctx->display->wake_screen)
                (void)ctx->display->wake_screen(ctx);
            ppg_notify_page_request(ctx, id);
        }
        ppg_ui_reply(ctx, seq, id, code, 0u);
        return 1;
    }
    ppg_ui_reply(ctx, seq, id, PPG_KUI_ERR_TYPE, 0u);
    return 1;
}

static int32_t ppg_builtin_text(const struct canopus_context_v1 *ctx,
                                struct canopus_ui_tree_v1 *tree,
                                uint32_t key, const char *value, uint32_t style)
{
    struct canopus_ui_text_props_v1 text;
    text.struct_size = sizeof(text);
    text.text = value;
    text.text_len = ppg_strlen(value);
    text.style = style;
    return ctx->ui->text(tree, key, &text);
}

static int32_t ppg_builtin_section_begin(const struct canopus_context_v1 *ctx,
                                         struct canopus_ui_tree_v1 *tree,
                                         uint32_t key, const char *title)
{
    struct canopus_ui_section_props_v1 section;
    section.struct_size = sizeof(section);
    section.title = title;
    section.title_len = ppg_strlen(title);
    return ctx->ui->section(tree, key, &section);
}

static int32_t ppg_builtin_progress(const struct canopus_context_v1 *ctx,
                                    struct canopus_ui_tree_v1 *tree,
                                    uint32_t key, int32_t value)
{
    struct canopus_ui_component_props_v1 props;
    uint8_t *bytes = (uint8_t *)&props;
    uint32_t i;
    for (i = 0u; i < sizeof(props); i++) bytes[i] = 0u;
    props.struct_size = sizeof(props);
    props.primary = "";
    props.primary_len = 0u;
    props.secondary = "";
    props.secondary_len = 0u;
    props.flags = CANOPUS_UI_NODE_FLAG_VISIBLE;
    props.value = value;
    props.minimum = 0;
    props.maximum = 100;
    return ctx->ui->component(tree, key, CANOPUS_UI_NODE_PROGRESS, &props);
}

static int32_t ppg_builtin_tile(const struct canopus_context_v1 *ctx,
                                struct canopus_ui_tree_v1 *tree,
                                uint32_t key, const char *label,
                                const char *detail, uint32_t event_id,
                                int active)
{
    struct canopus_ui_action_row_props_v1 action;
    struct canopus_ui_style_v1 style = CANOPUS_UI_STYLE_DEFAULT;
    struct canopus_ui_layout_v1 layout = CANOPUS_UI_LAYOUT_DEFAULT;
    int32_t rc;
    action.struct_size = sizeof(action);
    action.label = label;
    action.label_len = ppg_strlen(label);
    action.detail = detail;
    action.detail_len = ppg_strlen(detail);
    action.event_id = event_id;
    action.enabled = 1u;
    rc = ctx->ui->action_row(tree, key, &action);
    if (rc != CANOPUS_UI_OK) return rc;
    style.variant = CANOPUS_UI_VARIANT_PLAIN;
    style.background = active ? CANOPUS_UI_COLOR_ACCENT
                              : CANOPUS_UI_COLOR_SURFACE_ALT;
    style.foreground = CANOPUS_UI_COLOR_TEXT_PRIMARY;
    style.corner_radius = 16;
    rc = ctx->ui->node_set_style(tree, key, &style);
    if (rc != CANOPUS_UI_OK) return rc;
    layout.width = 104;
    layout.height = 104;
    return ctx->ui->node_set_layout(tree, key, &layout);
}

static int32_t ppg_builtin_render_welcome(const struct canopus_context_v1 *ctx,
                                          struct canopus_ui_tree_v1 *tree)
{
    struct canopus_ui_component_props_v1 row_props;
    struct canopus_ui_button_props_v1 button;
    struct canopus_ui_layout_v1 row_layout = CANOPUS_UI_LAYOUT_DEFAULT;
    uint32_t row_key;
    uint8_t *bytes;
    uint32_t i;
    int32_t rc;

    row_key = 0x201u;
    bytes = (uint8_t *)&row_props;
    for (i = 0u; i < sizeof(row_props); i++) bytes[i] = 0u;
    row_props.struct_size = sizeof(row_props);
    row_props.primary = "";
    row_props.primary_len = 0u;
    row_props.secondary = "";
    row_props.secondary_len = 0u;
    row_props.flags = CANOPUS_UI_NODE_FLAG_VISIBLE;
    rc = ctx->ui->component(tree, row_key, CANOPUS_UI_NODE_LIST, &row_props);
    if (rc == CANOPUS_UI_OK) {
        row_layout.axis = CANOPUS_UI_AXIS_HORIZONTAL;
        row_layout.align = CANOPUS_UI_ALIGN_CENTER;
        row_layout.justify = CANOPUS_UI_JUSTIFY_CENTER;
        rc = ctx->ui->node_set_layout(tree, row_key, &row_layout);
    }
    if (rc == CANOPUS_UI_OK)
        rc = ppg_builtin_text(ctx, tree, 0x202u, s_welcome_label,
                              CANOPUS_UI_TEXT_TITLE);
    if (rc == CANOPUS_UI_OK) rc = ctx->ui->end(tree);
    if (rc == CANOPUS_UI_OK) {
        button.struct_size = sizeof(button);
        button.label = s_gallery_label;
        button.label_len = ppg_strlen(s_gallery_label);
        button.event_id = 6u;
        button.enabled = 1u;
        rc = ctx->ui->button(tree, 0x203u, &button);
    }
    if (rc == CANOPUS_UI_OK) {
        row_layout = (struct canopus_ui_layout_v1)CANOPUS_UI_LAYOUT_DEFAULT;
        row_layout.width = 240;
        row_layout.height = 56;
        rc = ctx->ui->node_set_layout(tree, 0x203u, &row_layout);
    }
    return rc;
}

static int32_t ppg_builtin_render_gallery(const struct canopus_context_v1 *ctx,
                                          struct canopus_ui_tree_v1 *tree)
{
    struct canopus_ui_switch_row_props_v1 sw;
    struct canopus_ui_status_row_props_v1 status;
    struct canopus_ui_action_row_props_v1 action;
    struct canopus_ui_component_props_v1 row_props;
    struct canopus_ui_layout_v1 row_layout = CANOPUS_UI_LAYOUT_DEFAULT;
    uint32_t key = 0x201u;
    uint32_t row_key;
    uint8_t *bytes;
    uint32_t i;
    int32_t rc;

    rc = ppg_builtin_text(ctx, tree, key++, "组件 Gallery", CANOPUS_UI_TEXT_TITLE);
    if (rc == CANOPUS_UI_OK)
        rc = ppg_builtin_section_begin(ctx, tree, key++, "进度");
    if (rc == CANOPUS_UI_OK)
        rc = ppg_builtin_text(ctx, tree, key++, "电量 72%", CANOPUS_UI_TEXT_BODY);
    if (rc == CANOPUS_UI_OK)
        rc = ppg_builtin_progress(ctx, tree, key++, 72);
    if (rc == CANOPUS_UI_OK) rc = ctx->ui->end(tree);
    if (rc == CANOPUS_UI_OK)
        rc = ppg_builtin_section_begin(ctx, tree, key++, "开关");
    if (rc == CANOPUS_UI_OK) {
        sw.struct_size = sizeof(sw);
        sw.label = "触感反馈";
        sw.label_len = ppg_strlen(sw.label);
        sw.detail = "切换时振动";
        sw.detail_len = ppg_strlen(sw.detail);
        sw.event_id = 2u;
        sw.checked = 1u;
        sw.enabled = 1u;
        rc = ctx->ui->switch_row(tree, key++, &sw);
    }
    if (rc == CANOPUS_UI_OK) rc = ctx->ui->end(tree);
    if (rc == CANOPUS_UI_OK)
        rc = ppg_builtin_section_begin(ctx, tree, key++, "列表");
    if (rc == CANOPUS_UI_OK) {
        status.struct_size = sizeof(status);
        status.label = "连接状态";
        status.label_len = ppg_strlen(status.label);
        status.value = "已同步";
        status.value_len = ppg_strlen(status.value);
        rc = ctx->ui->status_row(tree, key++, &status);
    }
    if (rc == CANOPUS_UI_OK) {
        action.struct_size = sizeof(action);
        action.label = s_gallery_back_label;
        action.label_len = ppg_strlen(s_gallery_back_label);
        action.detail = s_gallery_back_detail;
        action.detail_len = ppg_strlen(s_gallery_back_detail);
        action.event_id = 1u;
        action.enabled = 1u;
        rc = ctx->ui->action_row(tree, key++, &action);
    }
    if (rc == CANOPUS_UI_OK) rc = ctx->ui->end(tree);
    if (rc == CANOPUS_UI_OK)
        rc = ppg_builtin_section_begin(ctx, tree, key++, "Stream Deck 方块");
    if (rc == CANOPUS_UI_OK) {
        row_key = key++;
        bytes = (uint8_t *)&row_props;
        for (i = 0u; i < sizeof(row_props); i++) bytes[i] = 0u;
        row_props.struct_size = sizeof(row_props);
        row_props.primary = "";
        row_props.primary_len = 0u;
        row_props.secondary = "";
        row_props.secondary_len = 0u;
        row_props.flags = CANOPUS_UI_NODE_FLAG_VISIBLE;
        rc = ctx->ui->component(tree, row_key, CANOPUS_UI_NODE_LIST, &row_props);
        if (rc == CANOPUS_UI_OK) {
            row_layout = (struct canopus_ui_layout_v1)CANOPUS_UI_LAYOUT_DEFAULT;
            row_layout.axis = CANOPUS_UI_AXIS_HORIZONTAL;
            row_layout.align = CANOPUS_UI_ALIGN_CENTER;
            row_layout.justify = CANOPUS_UI_JUSTIFY_CENTER;
            row_layout.gap = 8;
            rc = ctx->ui->node_set_layout(tree, row_key, &row_layout);
        }
        if (rc == CANOPUS_UI_OK)
            rc = ppg_builtin_tile(ctx, tree, key++, "麦克风", "开", 3u, 1);
        if (rc == CANOPUS_UI_OK)
            rc = ppg_builtin_tile(ctx, tree, key++, "摄像头", "关", 4u, 0);
        if (rc == CANOPUS_UI_OK)
            rc = ppg_builtin_tile(ctx, tree, key++, "静音", "关", 5u, 0);
        if (rc == CANOPUS_UI_OK) rc = ctx->ui->end(tree);
    }
    if (rc == CANOPUS_UI_OK) rc = ctx->ui->end(tree);
    return rc;
}

static int32_t ppg_notify_page_render_builtin(const struct canopus_context_v1 *ctx,
                                              struct canopus_ui_context_v1 *ui,
                                              uint8_t view)
{
    struct canopus_ui_tree_v1 *tree = 0;
    struct canopus_ui_navigation_page_props_v1 page;
    struct canopus_ui_navigation_header_props_v1 header;
    struct canopus_ui_text_props_v1 text;
    struct canopus_ui_status_row_props_v1 status;
    struct canopus_ui_action_row_props_v1 action;
    struct canopus_ui_layout_v1 page_layout = CANOPUS_UI_LAYOUT_DEFAULT;
    int32_t rc;
    if (!ctx || !ctx->ui || !ui) return CANOPUS_SVC_ERR_ARGUMENT;
    s_using_doc = 0u;
    s_builtin_view = view;
    s_page_count = 0u;
    s_node_count = 0u;
    s_current_page = 0u;
    s_back_depth = 0u;
    rc = ctx->ui->tree_begin(ui, &tree);
    if (rc != CANOPUS_UI_OK) return rc;
    page.struct_size = sizeof(page);
    page.title = s_page_title;
    page.title_len = (uint32_t)(sizeof(s_page_title) - 1u);
    rc = ctx->ui->navigation_page(tree, 0x100u, &page);
    if (rc == CANOPUS_UI_OK && ctx->ui->navigation_header != 0) {
        header.struct_size = sizeof(header);
        header.title = s_page_title;
        header.title_len = (uint32_t)(sizeof(s_page_title) - 1u);
        header.subtitle = 0;
        header.subtitle_len = 0u;
        header.back_event_id = 0u;
        header.show_back = 0u;
        header.centered = 0u;
        header.elevated = 0u;
        rc = ctx->ui->navigation_header(tree, 0x101u, &header);
        if (rc == CANOPUS_UI_ERR_UNSUPPORTED) {
            rc = CANOPUS_UI_OK;
        } else if (rc == CANOPUS_UI_OK) {
            rc = ctx->ui->end(tree);
        }
    }
    if (rc == CANOPUS_UI_OK && view == PPG_BUILTIN_WELCOME) {
        page_layout.axis = CANOPUS_UI_AXIS_VERTICAL;
        page_layout.align = CANOPUS_UI_ALIGN_CENTER;
        page_layout.justify = CANOPUS_UI_JUSTIFY_CENTER;
        page_layout.gap = 12;
        rc = ctx->ui->node_set_layout(tree, 0x100u, &page_layout);
    }
    if (rc == CANOPUS_UI_OK && view == PPG_BUILTIN_WELCOME) {
        rc = ppg_builtin_render_welcome(ctx, tree);
    } else if (rc == CANOPUS_UI_OK && view == PPG_BUILTIN_GALLERY) {
        rc = ppg_builtin_render_gallery(ctx, tree);
    } else if (rc == CANOPUS_UI_OK) {
        text.struct_size = sizeof(text);
        text.text = s_missing_body;
        text.text_len = ppg_strlen(s_missing_body);
        text.style = CANOPUS_UI_TEXT_BODY;
        rc = ctx->ui->text(tree, 0x201u, &text);
        if (rc == CANOPUS_UI_OK) {
            status.struct_size = sizeof(status);
            status.label = s_status_label;
            status.label_len = ppg_strlen(s_status_label);
            status.value = s_missing_value;
            status.value_len = ppg_strlen(s_missing_value);
            rc = ctx->ui->status_row(tree, 0x202u, &status);
        }
        if (rc == CANOPUS_UI_OK) {
            action.struct_size = sizeof(action);
            action.label = s_close_label;
            action.label_len = ppg_strlen(s_close_label);
            action.detail = s_close_detail;
            action.detail_len = ppg_strlen(s_close_detail);
            action.event_id = 1u;
            action.enabled = 1u;
            rc = ctx->ui->action_row(tree, 0x203u, &action);
        }
    }
    if (rc == CANOPUS_UI_OK) rc = ctx->ui->end(tree);
    if (rc == CANOPUS_UI_OK) return ctx->ui->tree_commit(tree);
    if (tree) ctx->ui->tree_abort(tree);
    return rc;
}

static int32_t ppg_notify_page_render_current(const struct canopus_context_v1 *ctx,
                                              struct canopus_ui_context_v1 *ui)
{
    const uint8_t *doc = 0;
    uint16_t len = 0u;
    uint8_t temp = 0u;
    uint8_t pages = 0u;
    uint8_t nodes = 0u;
    const uint8_t *fill = 0;
    uint16_t fill_len = 0u;
    struct ppg_ui_state_entry state[PPG_UI_STATE_MAX];
    uint8_t state_count = 0u;
    int32_t rc;
    if (!ctx || !ctx->ui || !ui) return CANOPUS_SVC_ERR_ARGUMENT;
    if (s_active_id == 0u || !ppg_ui_resolve(ctx, s_active_id, &doc, &len, &temp)) {
        if (s_last_id == s_active_id) {
            s_last_id = 0u;
            ppg_ui_last_save(ctx, 0u);
        }
        s_active_id = 0u;
        return ppg_notify_page_render_builtin(ctx, ui, PPG_BUILTIN_MISSING);
    }
    ppg_ui_fill_get(s_active_id, &fill, &fill_len);
    ppg_ui_state_copy(s_active_id, state, &state_count);
    rc = ppg_ui_render_document(ctx, ui, doc, len, s_current_page,
                                fill, fill_len, s_active_id,
                                state_count ? state : 0, state_count,
                                s_actions, &pages, &nodes);
    if (temp && doc && ctx->mem && ctx->mem->free)
        ctx->mem->free(ctx, (void *)doc);
    if (rc != CANOPUS_UI_OK) {
        if (s_last_id == s_active_id) {
            s_last_id = 0u;
            ppg_ui_last_save(ctx, 0u);
        }
        s_active_id = 0u;
        return ppg_notify_page_render_builtin(ctx, ui, PPG_BUILTIN_MISSING);
    }
    ppg_ui_touch_persist(ctx, s_active_id);
    if (s_last_id != s_active_id) {
        s_last_id = s_active_id;
        ppg_ui_last_save(ctx, s_last_id);
    }
    s_using_doc = 1u;
    s_page_count = pages;
    s_node_count = nodes;
    return CANOPUS_UI_OK;
}

static int32_t ppg_notify_page_show_requested(const struct canopus_context_v1 *ctx,
                                              struct canopus_ui_context_v1 *ui,
                                              uint8_t id)
{
    s_active_id = id;
    s_requested_id = 0u;
    s_current_page = 0u;
    s_back_depth = 0u;
    s_using_doc = 0u;
    s_page_count = 0u;
    s_node_count = 0u;
    return ppg_notify_page_render_current(ctx, ui);
}

static int32_t ppg_notify_page_on_open(const struct canopus_context_v1 *ctx,
                                       struct canopus_ui_context_v1 *ui,
                                       void *user_data)
{
    (void)user_data;
    s_active_ui = ui;
    s_page_live = 1u;
    s_refresh_pending = 0u;
    s_current_page = 0u;
    s_back_depth = 0u;
    s_using_doc = 0u;
    s_page_count = 0u;
    s_node_count = 0u;
    if (s_requested_id != 0u)
        return ppg_notify_page_show_requested(ctx, ui, s_requested_id);
    s_active_id = 0u;
    /* Normal entry from the app list or Konapus shows the welcome page.
     * Notification-bound templates still open through s_requested_id. */
    return ppg_notify_page_render_builtin(ctx, ui, PPG_BUILTIN_WELCOME);
}

static int32_t ppg_notify_page_on_resume(const struct canopus_context_v1 *ctx,
                                         struct canopus_ui_context_v1 *ui,
                                         uint32_t route, void *user_data)
{
    (void)route;
    (void)user_data;
    s_active_ui = ui;
    s_page_live = 1u;
    s_refresh_pending = 0u;
    if (s_requested_id != 0u)
        return ppg_notify_page_show_requested(ctx, ui, s_requested_id);
    if (s_active_id != 0u || s_using_doc)
        return ppg_notify_page_render_current(ctx, ui);
    return ppg_notify_page_render_builtin(ctx, ui, s_builtin_view);
}

static void ppg_notify_page_on_pause(const struct canopus_context_v1 *ctx,
                                     uint32_t route, void *user_data)
{
    (void)ctx;
    (void)route;
    (void)user_data;
    /* Screen-off and background navigation only pause the page. The UI context
     * is revoked until on_resume, but the template, current sub-page and back
     * stack stay in the model so waking restores the exact page. */
    s_active_ui = 0;
    s_page_live = 0u;
    s_refresh_pending = 0u;
}

static int32_t ppg_notify_page_on_event(const struct canopus_context_v1 *ctx,
                                        struct canopus_ui_context_v1 *ui,
                                        const struct canopus_ui_event_v1 *event,
                                        void *user_data)
{
    uint32_t base;
    uint32_t idx;
    struct ppg_ui_action_meta meta;
    (void)user_data;
    if (!ctx || !ctx->ui || !event) return CANOPUS_UI_ERR_ARGUMENT;
    if (event->type != CANOPUS_UI_EVENT_ACTIVATE &&
        event->type != CANOPUS_UI_EVENT_VALUE_CHANGED) return CANOPUS_UI_OK;
    if (!s_using_doc) {
        if (event->type == CANOPUS_UI_EVENT_ACTIVATE) {
            if (event->event_id == 6u && s_builtin_view == PPG_BUILTIN_WELCOME)
                return ppg_notify_page_render_builtin(ctx, ui, PPG_BUILTIN_GALLERY);
            if (event->event_id == 1u) {
                if (s_builtin_view == PPG_BUILTIN_GALLERY)
                    return ppg_notify_page_render_builtin(ctx, ui, PPG_BUILTIN_WELCOME);
                return ctx->ui->close_page(ctx);
            }
        }
        if (event->event_id >= 2u && event->event_id <= 5u &&
            ctx->haptics && ctx->haptics->vibrate) {
            (void)ctx->haptics->vibrate(ctx, event->event_id == 2u ? 120u : 160u);
        }
        return CANOPUS_UI_OK;
    }
    base = 0x200u + (uint32_t)s_current_page * 32u;
    if (event->event_id < base) return CANOPUS_UI_OK;
    idx = event->event_id - base;
    if (idx >= s_node_count || idx >= PPG_UI_MAX_TOTAL_NODES) return CANOPUS_UI_OK;
    meta = s_actions[idx];
    {
        uint8_t state_changed = 0u;
        if (meta.state_kind != PPG_UI_STATE_NONE && meta.state_key[0] != '\0') {
            ppg_ui_state_toggle(s_active_id, meta.state_key);
            state_changed = 1u;
        }
        if (meta.vibrate && ctx->haptics && ctx->haptics->vibrate)
            (void)ctx->haptics->vibrate(ctx, 120u);
        if (meta.kind == PPG_UI_ACTION_CLOSE) {
            return ctx->ui->close_page(ctx);
        }
        if (meta.kind == PPG_UI_ACTION_VIBRATE) {
            if (!meta.vibrate && ctx->haptics && ctx->haptics->vibrate)
                (void)ctx->haptics->vibrate(ctx, 160u);
            if (state_changed) return ppg_notify_page_render_current(ctx, ui);
            return CANOPUS_UI_OK;
        }
        if (meta.kind == PPG_UI_ACTION_BACK) {
            if (s_back_depth > 0u) {
                s_current_page = s_back_stack[--s_back_depth];
                return ppg_notify_page_render_current(ctx, ui);
            }
            return ctx->ui->close_page(ctx);
        }
        if (meta.kind == PPG_UI_ACTION_PAGE && meta.page < s_page_count) {
            if (s_back_depth < PPG_UI_MAX_PAGES) {
                s_back_stack[s_back_depth++] = s_current_page;
            } else {
                for (uint32_t i = 1u; i < PPG_UI_MAX_PAGES; i++)
                    s_back_stack[i - 1u] = s_back_stack[i];
                s_back_stack[PPG_UI_MAX_PAGES - 1u] = s_current_page;
            }
            s_current_page = meta.page;
            return ppg_notify_page_render_current(ctx, ui);
        }
        if (meta.kind == PPG_UI_ACTION_EMIT && s_active_id != 0u) {
            ppg_device_send_ui_event(ctx, s_active_id, meta.emit_id);
        }
        if (state_changed) return ppg_notify_page_render_current(ctx, ui);
    }
    return CANOPUS_UI_OK;
}

static int32_t ppg_notify_page_on_back(const struct canopus_context_v1 *ctx,
                                       struct canopus_ui_context_v1 *ui,
                                       void *user_data)
{
    int32_t rc;
    (void)user_data;
    if (s_using_doc && s_back_depth > 0u) {
        s_current_page = s_back_stack[--s_back_depth];
        rc = ppg_notify_page_render_current(ctx, ui);
        return rc == CANOPUS_UI_OK ? 0 : rc;
    }
    if (!s_using_doc && s_builtin_view == PPG_BUILTIN_GALLERY) {
        rc = ppg_notify_page_render_builtin(ctx, ui, PPG_BUILTIN_WELCOME);
        return rc == CANOPUS_UI_OK ? 0 : rc;
    }
    return 1;
}

static void ppg_notify_page_on_close(const struct canopus_context_v1 *ctx,
                                     void *user_data)
{
    (void)ctx;
    (void)user_data;
    s_active_ui = 0;
    s_page_live = 0u;
    s_refresh_pending = 0u;
    s_active_id = 0u;
    s_requested_id = 0u;
    s_current_page = 0u;
    s_back_depth = 0u;
    s_using_doc = 0u;
    s_builtin_view = PPG_BUILTIN_WELCOME;
    s_page_count = 0u;
    s_node_count = 0u;
}

static const struct canopus_ui_entry_v1 s_entry = {
    sizeof(struct canopus_ui_entry_v1),
    "Kairo",
    ppg_notify_page_on_open,
    ppg_notify_page_on_event,
    ppg_notify_page_on_back,
    ppg_notify_page_on_close,
    0,
    0u,
    ppg_notify_page_on_resume,
    ppg_notify_page_on_pause,
};

static void ppg_notify_page_refresh(const struct canopus_context_v1 *ctx,
                                    void *user_data)
{
    (void)user_data;
    if (!s_page_live || s_active_id == 0u || !s_active_ui) return;
    (void)ppg_notify_page_render_current(ctx, s_active_ui);
}

static void ppg_notify_page_navigate(const struct canopus_context_v1 *ctx,
                                     void *user_data)
{
    (void)user_data;
    if (s_requested_id != 0u && s_page_live && s_active_ui != 0) {
        struct canopus_ui_context_v1 *ui = s_active_ui;
        uint8_t id = s_requested_id;
        (void)ppg_notify_page_show_requested(ctx, ui, id);
        return;
    }
    if (s_app_id > 0)
        (void)canopus_fw_page_goto((uint32_t)s_app_id << 16, 0u, 0u, 0u);
}

void ppg_notify_page_activate(const struct canopus_context_v1 *ctx)
{
    uint32_t i;
    s_app_id = 0;
    s_entry_registered = 0u;
    s_open_pending = 0u;
    s_requested_id = 0u;
    s_active_id = 0u;
    s_last_id = 0u;
    s_current_page = 0u;
    s_page_count = 0u;
    s_node_count = 0u;
    s_using_doc = 0u;
    s_builtin_view = PPG_BUILTIN_WELCOME;
    s_back_depth = 0u;
    s_active_ui = 0;
    s_page_live = 0u;
    s_refresh_pending = 0u;
    ppg_ui_rx_reset(ctx);
    ppg_ui_fill_clear_all(ctx);
    for (i = 0u; i < PPG_UI_VOLATILE_SLOTS; i++) {
        if (s_volatile[i].doc && ctx && ctx->mem && ctx->mem->free)
            ctx->mem->free(ctx, s_volatile[i].doc);
        s_volatile[i].used = 0u;
        s_volatile[i].id = 0u;
        s_volatile[i].len = 0u;
        s_volatile[i].doc = 0;
    }
    for (i = 0u; i < PPG_UI_PERSIST_SLOTS; i++) {
        s_persist[i].used = 0u;
        s_persist[i].id = 0u;
    }
    s_persist_count = 0u;
    ppg_ui_index_load(ctx);
    s_last_id = ppg_ui_last_load(ctx);
    if (!ctx || !ctx->ui || !ctx->ui->set_entry) return;
    if (ctx->ui->set_entry(ctx, &s_entry) == CANOPUS_SVC_OK)
        s_entry_registered = 1u;
}

void ppg_notify_page_request(const struct canopus_context_v1 *ctx,
                             uint8_t template_id)
{
    if (!ctx || !ctx->ui || !ctx->ui->post || template_id == 0u) return;
    s_requested_id = template_id;
    s_open_pending = 1u;
}

void ppg_notify_page_tick(const struct canopus_context_v1 *ctx)
{
    int32_t rc;
    if (!ctx || !ctx->ui || !ctx->ui->post) return;
    if (s_refresh_pending) {
        if (s_page_live && s_active_id != 0u && s_active_ui) {
            rc = ctx->ui->post(ctx, ppg_notify_page_refresh, 0);
            if (rc == CANOPUS_SVC_OK) s_refresh_pending = 0u;
            else if (rc != CANOPUS_SVC_ERR_BUSY) s_refresh_pending = 0u;
        } else {
            s_refresh_pending = 0u;
        }
        if (s_refresh_pending) return;
    }
    if (!s_open_pending || s_app_id <= 0) return;
    rc = ctx->ui->post(ctx, ppg_notify_page_navigate, 0);
    if (rc == CANOPUS_SVC_OK) {
        s_open_pending = 0u;
    } else if (rc != CANOPUS_SVC_ERR_BUSY) {
        /* Unsupported or stale module state: drop instead of retrying forever. */
        s_open_pending = 0u;
    }
}

void ppg_notify_page_cleanup(const struct canopus_context_v1 *ctx)
{
    uint32_t i;
    ppg_ui_rx_reset(ctx);
    ppg_ui_fill_clear_all(ctx);
    for (i = 0u; i < PPG_UI_VOLATILE_SLOTS; i++) {
        if (s_volatile[i].doc && ctx && ctx->mem && ctx->mem->free)
            ctx->mem->free(ctx, s_volatile[i].doc);
        s_volatile[i].used = 0u;
        s_volatile[i].id = 0u;
        s_volatile[i].len = 0u;
        s_volatile[i].doc = 0;
    }
    for (i = 0u; i < PPG_UI_PERSIST_SLOTS; i++) {
        s_persist[i].used = 0u;
        s_persist[i].id = 0u;
    }
    s_persist_count = 0u;
    if (s_entry_registered && ctx && ctx->ui && ctx->ui->set_entry)
        (void)ctx->ui->set_entry(ctx, 0);
    s_entry_registered = 0u;
    s_app_id = 0;
    s_open_pending = 0u;
    s_requested_id = 0u;
    s_active_id = 0u;
    s_last_id = 0u;
    s_current_page = 0u;
    s_page_count = 0u;
    s_node_count = 0u;
    s_using_doc = 0u;
    s_builtin_view = PPG_BUILTIN_WELCOME;
    s_back_depth = 0u;
    s_active_ui = 0;
    s_page_live = 0u;
    s_refresh_pending = 0u;
    ppg_ui_state_clear_all();
}

int32_t ppg_notify_page_publish_stage(const struct canopus_context_v1 *ctx,
                                      uint32_t stage)
{
    struct canopus_app_entry_v1 entry;
    int32_t app_id;
    if (stage == 1u) {
        if (!ctx || !canopus_services_has(ctx, CANOPUS_SVC_LAUNCHER, 1u) ||
            !ctx->launcher || !ctx->launcher->register_app)
            return CANOPUS_SVC_ERR_UNSUPPORTED;
        if (!s_entry_registered) return CANOPUS_SVC_ERR_STATE;
        if (s_app_id > 0) return CANOPUS_SVC_OK;
        entry.struct_size = sizeof(entry);
        entry.label = "Kairo";
        entry.icon = s_kairo_icon;
        entry.pages = 0;
        entry.page_count = 0u;
        app_id = ctx->launcher->register_app(ctx, &entry);
        if (app_id < 0) return app_id;
        s_app_id = app_id;
        return CANOPUS_SVC_OK;
    }
    if (stage == 2u) return CANOPUS_SVC_OK;
    return CANOPUS_SVC_ERR_ARGUMENT;
}
