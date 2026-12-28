#include "ppg_internal.h"

/* Downlink device actions: haptics, notifications, display and system info.
 * Every request gets exactly one reply line starting with its result prefix,
 * so the phone can match replies against queued commands by order. */

#define PPG_DEVICE_TITLE_MAX 65u
#define PPG_DEVICE_BODY_MAX 257u
#define PPG_DEVICE_ICON_MAX 161u
#define PPG_DEVICE_SOURCE_MAX 65u
#define PPG_DEVICE_ACTION_MAX 25u
#define PPG_NOTIFY_EVENT_QUEUE 16u

static int ppg_send_reply(const struct canopus_context_v1 *ctx,
                          struct ppg_text_buf *buf);
static void ppg_send_rc_error(const struct canopus_context_v1 *ctx,
                              const char *code, int32_t rc);

struct ppg_notify_event_item {
    uint32_t kind;
    uint32_t notification_id;
    uint32_t action_id;
};
static struct ppg_notify_event_item s_notify_events[PPG_NOTIFY_EVENT_QUEUE];
static volatile uint32_t s_notify_event_head;
static volatile uint32_t s_notify_event_tail;
static volatile uint32_t s_notify_listening;

#define PPG_NOTIFY_UI_BINDINGS 16u
struct ppg_notify_ui_binding {
    uint32_t notification_id;
    uint8_t template_id;
    uint8_t used;
};
static struct ppg_notify_ui_binding s_notify_ui[PPG_NOTIFY_UI_BINDINGS];

static void ppg_notify_ui_bind(uint32_t notification_id, uint8_t template_id)
{
    uint32_t slot = notification_id % PPG_NOTIFY_UI_BINDINGS;
    if (template_id == 0u) {
        if (s_notify_ui[slot].used && s_notify_ui[slot].notification_id == notification_id) {
            s_notify_ui[slot].used = 0u;
            s_notify_ui[slot].template_id = 0u;
        }
        return;
    }
    s_notify_ui[slot].used = 1u;
    s_notify_ui[slot].notification_id = notification_id;
    s_notify_ui[slot].template_id = template_id;
}

static uint8_t ppg_notify_ui_lookup(uint32_t notification_id)
{
    uint32_t slot = notification_id % PPG_NOTIFY_UI_BINDINGS;
    if (s_notify_ui[slot].used && s_notify_ui[slot].notification_id == notification_id)
        return s_notify_ui[slot].template_id;
    return 0u;
}

static void ppg_notify_event_cb(const struct canopus_context_v1 *ctx,
                                const struct canopus_notify_event *event,
                                void *user_data)
{
    uint32_t head, next;
    (void)ctx;
    (void)user_data;
    if (!event || !s_notify_listening) return;
    head = s_notify_event_head;
    next = (head + 1u) % PPG_NOTIFY_EVENT_QUEUE;
    if (next == s_notify_event_tail) return;
    s_notify_events[head].kind = event->kind;
    s_notify_events[head].notification_id = event->notification_id;
    s_notify_events[head].action_id = event->action_id;
    s_notify_event_head = next;
}

void ppg_device_activate(const struct canopus_context_v1 *ctx)
{
    s_notify_event_head = 0u;
    s_notify_event_tail = 0u;
    s_notify_listening = 0u;
    for (uint32_t i = 0u; i < PPG_NOTIFY_UI_BINDINGS; i++) {
        s_notify_ui[i].used = 0u;
        s_notify_ui[i].template_id = 0u;
        s_notify_ui[i].notification_id = 0u;
    }
    ppg_notify_page_activate(ctx);
    if (ctx && ctx->notify && ctx->notify->listen &&
        ctx->notify->listen(ctx, ppg_notify_event_cb, 0) == CANOPUS_SVC_OK) {
        s_notify_listening = 1u;
    }
}

/* Module-side haptic scheduler: the supervisor's pattern pump follows LVGL
 * foreground heartbeats, so it stalls while the screen is off. Our own
 * background timer keeps ticking during capture/screen-off, so multi-step
 * patterns are driven from ppg_timer_cb instead. */
static struct {
    uint16_t steps[CANOPUS_HAPTIC_PATTERN_MAX];
    uint32_t count;
    uint32_t index;
    uint32_t next_ms;
    uint8_t active;
} s_haptic_plan;

static void ppg_haptic_stop(const struct canopus_context_v1 *ctx)
{
    if (s_haptic_plan.active && ctx && ctx->haptics && ctx->haptics->cancel) {
        (void)ctx->haptics->cancel(ctx);
    }
    s_haptic_plan.active = 0u;
    s_haptic_plan.count = 0u;
}

static int ppg_haptic_start(const struct canopus_context_v1 *ctx,
                            const uint16_t *steps, uint32_t count)
{
    uint32_t i;
    if (!ctx || !ctx->haptics || !ctx->haptics->vibrate || !ctx->time ||
        !ctx->time->monotonic_ms || !steps || count == 0u ||
        count > CANOPUS_HAPTIC_PATTERN_MAX) {
        return 0;
    }
    ppg_haptic_stop(ctx);
    for (i = 0u; i < count; i++) s_haptic_plan.steps[i] = steps[i];
    s_haptic_plan.count = count;
    s_haptic_plan.index = 0u;
    s_haptic_plan.next_ms = ctx->time->monotonic_ms(ctx);
    s_haptic_plan.active = 1u;
    return 1;
}

void ppg_device_tick(const struct canopus_context_v1 *ctx)
{
    uint32_t now;
    while (s_notify_event_tail != s_notify_event_head) {
        uint32_t tail = s_notify_event_tail;
        struct ppg_notify_event_item item = s_notify_events[tail];
        struct ppg_text_buf buf;
        s_notify_event_tail = (tail + 1u) % PPG_NOTIFY_EVENT_QUEUE;
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "NOTIFY_EVENT kind=");
        if (item.kind == CANOPUS_NOTIFY_EVENT_OPEN) ppg_buf_puts(&buf, "open");
        else if (item.kind == CANOPUS_NOTIFY_EVENT_DESTROY) ppg_buf_puts(&buf, "destroy");
        else if (item.kind == CANOPUS_NOTIFY_EVENT_ACTION) {
            uint8_t template_id = ppg_notify_ui_lookup(item.notification_id);
            ppg_buf_puts(&buf, "action");
            if (template_id != 0u) ppg_notify_page_request(ctx, template_id);
        }
        else continue;
        ppg_buf_puts(&buf, " id=");
        ppg_buf_u32(&buf, item.notification_id);
        ppg_buf_puts(&buf, " action=");
        ppg_buf_u32(&buf, item.action_id);
        if (ctx) (void)ppg_send_reply(ctx, &buf);
    }
    ppg_notify_page_tick(ctx);
    if (!s_haptic_plan.active || !ctx || !ctx->haptics || !ctx->haptics->vibrate ||
        !ctx->time || !ctx->time->monotonic_ms) {
        return;
    }
    now = ctx->time->monotonic_ms(ctx);
    while (s_haptic_plan.active) {
        uint32_t step = s_haptic_plan.index;
        uint32_t end = s_haptic_plan.next_ms + s_haptic_plan.steps[step];
        if ((int32_t)(now - s_haptic_plan.next_ms) < 0) return;
        if ((step & 1u) == 0u && (int32_t)(end - now) > 0) {
            if (ctx->haptics->vibrate(ctx, end - now) != CANOPUS_SVC_OK) {
                s_haptic_plan.active = 0u;
                return;
            }
        }
        s_haptic_plan.next_ms = end;
        s_haptic_plan.index = step + 1u;
        if (s_haptic_plan.index >= s_haptic_plan.count) {
            s_haptic_plan.active = 0u;
            return;
        }
    }
}

static int ppg_b64_value(char ch)
{
    if (ch >= 'A' && ch <= 'Z') return (int)(ch - 'A');
    if (ch >= 'a' && ch <= 'z') return (int)(ch - 'a') + 26;
    if (ch >= '0' && ch <= '9') return (int)(ch - '0') + 52;
    if (ch == '+' || ch == '-') return 62;
    if (ch == '/' || ch == '_') return 63;
    return -1;
}

/* Decodes base64 (standard or URL-safe, optional '=' padding) into a
 * NUL-terminated buffer. Missing key yields an empty string. Returns 1 on
 * success, 0 on invalid input or overflow. */
static int ppg_b64_decode_token(const char *cmd, const char *key,
                                char *out, uint32_t out_size)
{
    uint32_t start = 0u;
    uint32_t length = 0u;
    uint32_t i;
    uint32_t written = 0u;
    uint32_t acc = 0u;
    uint32_t bits = 0u;
    if (!ppg_token_slice(cmd, key, &start, &length)) {
        out[0] = '\0';
        return 1;
    }
    for (i = 0u; i < length; i++) {
        int value;
        if (cmd[start + i] == '=') break;
        value = ppg_b64_value(cmd[start + i]);
        if (value < 0) return 0;
        acc = (acc << 6u) | (uint32_t)value;
        bits += 6u;
        if (bits >= 8u) {
            bits -= 8u;
            if (written + 1u >= out_size) return 0;
            out[written++] = (char)((acc >> bits) & 0xffu);
        }
    }
    out[written] = '\0';
    return 1;
}

static void ppg_b64_encode_puts(struct ppg_text_buf *buf, const char *text)
{
    static const char table[] =
        "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    uint32_t len;
    uint32_t i;
    if (!text) return;
    len = ppg_strlen(text);
    for (i = 0u; i + 2u < len; i += 3u) {
        uint32_t triple = ((uint32_t)(uint8_t)text[i] << 16u) |
                          ((uint32_t)(uint8_t)text[i + 1u] << 8u) |
                          (uint32_t)(uint8_t)text[i + 2u];
        ppg_buf_char(buf, table[(triple >> 18u) & 0x3fu]);
        ppg_buf_char(buf, table[(triple >> 12u) & 0x3fu]);
        ppg_buf_char(buf, table[(triple >> 6u) & 0x3fu]);
        ppg_buf_char(buf, table[triple & 0x3fu]);
    }
    if (i < len) {
        uint32_t triple = (uint32_t)(uint8_t)text[i] << 16u;
        int remaining = (int)(len - i);
        if (remaining > 1) triple |= (uint32_t)(uint8_t)text[i + 1u] << 8u;
        ppg_buf_char(buf, table[(triple >> 18u) & 0x3fu]);
        ppg_buf_char(buf, table[(triple >> 12u) & 0x3fu]);
        ppg_buf_char(buf, remaining > 1 ? table[(triple >> 6u) & 0x3fu] : '=');
        ppg_buf_char(buf, '=');
    }
}

static void ppg_send_rc_error(const struct canopus_context_v1 *ctx,
                              const char *code, int32_t rc)
{
    struct ppg_text_buf buf;
    ppg_buf_init(&buf);
    ppg_buf_puts(&buf, "ERROR code=");
    ppg_buf_puts(&buf, code);
    ppg_buf_puts(&buf, " rc=");
    ppg_buf_i32(&buf, rc);
    (void)ppg_send_text(ctx, &buf);
    ppg_tx_flush(ctx, 3u);
}

static int ppg_send_reply(const struct canopus_context_v1 *ctx,
                          struct ppg_text_buf *buf)
{
    int32_t rc = ppg_send_text(ctx, buf);
    if (rc < 0 && rc != CANOPUS_CONNECT_NOT_LISTENING) {
        return rc;
    }
    ppg_tx_flush(ctx, 3u);
    return 0;
}

void ppg_device_send_ui_event(const struct canopus_context_v1 *ctx,
                              uint8_t template_id, uint32_t event_id)
{
    struct ppg_text_buf buf;
    if (!ctx || template_id == 0u || event_id == 0u) return;
    ppg_buf_init(&buf);
    ppg_buf_puts(&buf, "NOTIFY_EVENT kind=ui id=");
    ppg_buf_u32(&buf, template_id);
    ppg_buf_puts(&buf, " action=");
    ppg_buf_u32(&buf, event_id);
    (void)ppg_send_reply(ctx, &buf);
}

static int ppg_handle_haptic(const struct canopus_context_v1 *ctx, const char *cmd)
{
    struct ppg_text_buf buf;
    if (!ppg_starts_with(cmd, "HAPTIC_")) return 0;
    if (!ctx->haptics) {
        ppg_send_rc_error(ctx, "haptic_unsupported", CANOPUS_SVC_ERR_UNSUPPORTED);
        return 1;
    }
    if (ppg_starts_with(cmd, "HAPTIC_VIBRATE ")) {
        uint32_t duration_ms = 0u;
        int32_t rc;
        if (!ppg_parse_u32(cmd, "duration=", &duration_ms) ||
            duration_ms < 1u || duration_ms > CANOPUS_HAPTIC_MAX_MS ||
            !ctx->haptics->vibrate) {
            ppg_send_rc_error(ctx, "haptic_bad_duration", CANOPUS_SVC_ERR_ARGUMENT);
            return 1;
        }
        ppg_haptic_stop(ctx);
        rc = ctx->haptics->vibrate(ctx, duration_ms);
        if (rc != CANOPUS_SVC_OK) {
            ppg_send_rc_error(ctx, "haptic_failed", rc);
            return 1;
        }
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "HAPTIC_OK kind=vibrate ms=");
        ppg_buf_u32(&buf, duration_ms);
        (void)ppg_send_reply(ctx, &buf);
        return 1;
    }
    if (ppg_starts_with(cmd, "HAPTIC_PATTERN ")) {
        uint32_t start = 0u;
        uint32_t length = 0u;
        uint16_t pattern[CANOPUS_HAPTIC_PATTERN_MAX];
        uint32_t count = 0u;
        uint32_t total = 0u;
        uint32_t pos;
        if (!ppg_token_slice(cmd, "pattern=", &start, &length)) {
            ppg_send_rc_error(ctx, "haptic_bad_pattern", CANOPUS_SVC_ERR_ARGUMENT);
            return 1;
        }
        pos = 0u;
        while (pos < length && count < CANOPUS_HAPTIC_PATTERN_MAX) {
            uint32_t value = 0u;
            uint32_t digits = 0u;
            while (pos < length && cmd[start + pos] != ',') {
                char ch = cmd[start + pos];
                if (ch < '0' || ch > '9') {
                    ppg_send_rc_error(ctx, "haptic_bad_pattern", CANOPUS_SVC_ERR_ARGUMENT);
                    return 1;
                }
                value = value * 10u + (uint32_t)(ch - '0');
                if (value > CANOPUS_HAPTIC_MAX_MS) value = CANOPUS_HAPTIC_MAX_MS + 1u;
                digits++;
                pos++;
            }
            if (digits == 0u || value == 0u || value > CANOPUS_HAPTIC_MAX_MS) {
                ppg_send_rc_error(ctx, "haptic_bad_pattern", CANOPUS_SVC_ERR_ARGUMENT);
                return 1;
            }
            pattern[count++] = (uint16_t)(value > 0xffffu ? 0xffffu : value);
            total += value;
            if (pos < length) pos++;
        }
        if (count == 0u || pos != length || total == 0u ||
            count > CANOPUS_HAPTIC_PATTERN_MAX || !ctx->haptics->vibrate) {
            ppg_send_rc_error(ctx, "haptic_bad_pattern", CANOPUS_SVC_ERR_ARGUMENT);
            return 1;
        }
        if (!ppg_haptic_start(ctx, pattern, count)) {
            ppg_send_rc_error(ctx, "haptic_failed", CANOPUS_SVC_ERR_STATE);
            return 1;
        }
        ppg_device_tick(ctx);
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "HAPTIC_OK kind=pattern steps=");
        ppg_buf_u32(&buf, count);
        ppg_buf_puts(&buf, " ms=");
        ppg_buf_u32(&buf, total);
        (void)ppg_send_reply(ctx, &buf);
        return 1;
    }
    if (ppg_starts_with(cmd, "HAPTIC_PRESET ")) {
        uint32_t preset = 0u;
        uint32_t start = 0u;
        uint32_t length = 0u;
        if (ppg_token_slice(cmd, "preset=", &start, &length)) {
            if (length == 5u && ppg_strneq(&cmd[start], "click", 5u)) preset = CANOPUS_HAPTIC_CLICK;
            else if (length == 12u && ppg_strneq(&cmd[start], "double_click", 12u)) preset = CANOPUS_HAPTIC_DOUBLE_CLICK;
            else if (length == 5u && ppg_strneq(&cmd[start], "heavy", 5u)) preset = CANOPUS_HAPTIC_HEAVY;
            else if (length == 5u && ppg_strneq(&cmd[start], "alert", 5u)) preset = CANOPUS_HAPTIC_ALERT;
            else if (length == 4u && ppg_strneq(&cmd[start], "tick", 4u)) preset = CANOPUS_HAPTIC_TICK;
        }
        {
            static const uint16_t preset_click[] = {20u};
            static const uint16_t preset_double_click[] = {20u, 60u, 20u};
            static const uint16_t preset_heavy[] = {100u};
            static const uint16_t preset_alert[] = {250u};
            static const uint16_t preset_tick[] = {10u};
            const uint16_t *steps = 0;
            uint32_t step_count = 0u;
            if (preset == 0u) (void)ppg_parse_u32(cmd, "preset=", &preset);
            switch (preset) {
            case CANOPUS_HAPTIC_CLICK: steps = preset_click; step_count = 1u; break;
            case CANOPUS_HAPTIC_DOUBLE_CLICK: steps = preset_double_click; step_count = 3u; break;
            case CANOPUS_HAPTIC_HEAVY: steps = preset_heavy; step_count = 1u; break;
            case CANOPUS_HAPTIC_ALERT: steps = preset_alert; step_count = 1u; break;
            case CANOPUS_HAPTIC_TICK: steps = preset_tick; step_count = 1u; break;
            default: break;
            }
            if (!steps || !ctx->haptics->vibrate) {
                ppg_send_rc_error(ctx, "haptic_bad_preset", CANOPUS_SVC_ERR_ARGUMENT);
                return 1;
            }
            if (!ppg_haptic_start(ctx, steps, step_count)) {
                ppg_send_rc_error(ctx, "haptic_failed", CANOPUS_SVC_ERR_STATE);
                return 1;
            }
            ppg_device_tick(ctx);
        }
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "HAPTIC_OK kind=preset preset=");
        ppg_buf_u32(&buf, preset);
        (void)ppg_send_reply(ctx, &buf);
        return 1;
    }
    if (ppg_streq(cmd, "HAPTIC_CANCEL")) {
        int32_t rc;
        if (!ctx->haptics->cancel) {
            ppg_send_rc_error(ctx, "haptic_unsupported", CANOPUS_SVC_ERR_UNSUPPORTED);
            return 1;
        }
        ppg_haptic_stop(ctx);
        rc = ctx->haptics->cancel(ctx);
        if (rc != CANOPUS_SVC_OK) {
            ppg_send_rc_error(ctx, "haptic_failed", rc);
            return 1;
        }
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "HAPTIC_OK kind=cancel");
        (void)ppg_send_reply(ctx, &buf);
        return 1;
    }
    ppg_send_error(ctx, "unknown_haptic_command");
    return 1;
}

static int ppg_notify_preset_steps(const char *cmd,
                                   const uint16_t **steps_out, uint32_t *count_out)
{
    static const uint16_t preset_click[] = {20u};
    static const uint16_t preset_double_click[] = {20u, 60u, 20u};
    static const uint16_t preset_heavy[] = {100u};
    static const uint16_t preset_alert[] = {250u};
    static const uint16_t preset_tick[] = {10u};
    uint32_t start = 0u;
    uint32_t length = 0u;
    if (!ppg_token_slice(cmd, "preset=", &start, &length)) return 0;
    if (length == 5u && ppg_strneq(&cmd[start], "click", 5u)) {
        *steps_out = preset_click;
        *count_out = 1u;
    } else if (length == 12u && ppg_strneq(&cmd[start], "double_click", 12u)) {
        *steps_out = preset_double_click;
        *count_out = 3u;
    } else if (length == 5u && ppg_strneq(&cmd[start], "heavy", 5u)) {
        *steps_out = preset_heavy;
        *count_out = 1u;
    } else if (length == 5u && ppg_strneq(&cmd[start], "alert", 5u)) {
        *steps_out = preset_alert;
        *count_out = 1u;
    } else if (length == 4u && ppg_strneq(&cmd[start], "tick", 4u)) {
        *steps_out = preset_tick;
        *count_out = 1u;
    } else {
        return 0;
    }
    return 1;
}

static int ppg_notify_pattern_steps(const char *cmd,
                                    uint16_t *steps_out, uint32_t *count_out)
{
    uint32_t start = 0u;
    uint32_t length = 0u;
    uint32_t pos = 0u;
    uint32_t count = 0u;
    if (!ppg_token_slice(cmd, "pattern=", &start, &length) || length == 0u) return 0;
    while (pos < length && count < CANOPUS_HAPTIC_PATTERN_MAX) {
        uint32_t value = 0u;
        uint32_t digits = 0u;
        while (pos < length && cmd[start + pos] != ',') {
            char ch = cmd[start + pos];
            if (ch < '0' || ch > '9') return 0;
            value = value * 10u + (uint32_t)(ch - '0');
            if (value > CANOPUS_HAPTIC_MAX_MS) return 0;
            digits++;
            pos++;
        }
        if (digits == 0u || value == 0u || value > CANOPUS_HAPTIC_MAX_MS) return 0;
        steps_out[count++] = (uint16_t)value;
        if (pos < length) pos++;
    }
    if (count == 0u || pos != length) return 0;
    *count_out = count;
    return 1;
}

/* Notify v2. Design note: with reminder=1 the stock firmware on Band 10 Pro
 * wakes the screen and shows the reminder directly; that path does not emit
 * NOTIFY_EVENT open. open is emitted only when the user enters the entry from
 * the swipe-down notification center. */
static int ppg_handle_notify(const struct canopus_context_v1 *ctx, const char *cmd)
{
    char title[PPG_DEVICE_TITLE_MAX];
    char body[PPG_DEVICE_BODY_MAX];
    char icon[PPG_DEVICE_ICON_MAX];
    char source[PPG_DEVICE_SOURCE_MAX];
    char action_label[PPG_DEVICE_ACTION_MAX];
    uint32_t vibrate = 1u;
    uint32_t reminder = 0u;
    uint32_t events = 0u;
    uint32_t action_id = 0u;
    uint32_t ui_template = 0u;
    int has_ui;
    uint32_t start = 0u;
    uint32_t length = 0u;
    int has_icon;
    int has_vibrate;
    int has_preset;
    int has_pattern;
    int has_reminder;
    int has_events;
    int has_action_id;
    const uint16_t *preset_steps = NULL;
    uint32_t preset_count = 0u;
    uint16_t pattern_steps[CANOPUS_HAPTIC_PATTERN_MAX];
    uint32_t pattern_count = 0u;
    int32_t rc;
    struct canopus_notify_request request = {0};
    struct canopus_notify_result result = {0};
    struct ppg_text_buf buf;
    if (!ppg_starts_with(cmd, "NOTIFY ")) return 0;
    if (!ctx->notify || !ctx->notify->post) {
        ppg_send_rc_error(ctx, "notify_unsupported", CANOPUS_SVC_ERR_UNSUPPORTED);
        return 1;
    }
    if (!ppg_b64_decode_token(cmd, "title=", title, sizeof(title)) ||
        !ppg_b64_decode_token(cmd, "body=", body, sizeof(body)) ||
        !ppg_b64_decode_token(cmd, "icon=", icon, sizeof(icon)) ||
        !ppg_b64_decode_token(cmd, "source=", source, sizeof(source)) ||
        !ppg_b64_decode_token(cmd, "action_label=", action_label, sizeof(action_label))) {
        ppg_send_rc_error(ctx, "notify_bad_argument", CANOPUS_SVC_ERR_ARGUMENT);
        return 1;
    }
    has_icon = ppg_token_slice(cmd, "icon=", &start, &length);
    has_vibrate = ppg_token_slice(cmd, "vibrate=", &start, &length);
    has_preset = ppg_token_slice(cmd, "preset=", &start, &length);
    has_pattern = ppg_token_slice(cmd, "pattern=", &start, &length);
    has_reminder = ppg_token_slice(cmd, "reminder=", &start, &length);
    has_events = ppg_token_slice(cmd, "events=", &start, &length);
    has_action_id = ppg_token_slice(cmd, "action_id=", &start, &length);
    has_ui = ppg_token_slice(cmd, "ui=", &start, &length);
    if (has_ui) {
        if (!ppg_parse_u32(cmd, "ui=", &ui_template) || ui_template == 0u ||
            ui_template > 255u || !ppg_notify_page_has_template(ctx, ui_template)) {
            ppg_send_rc_error(ctx, "notify_bad_argument", CANOPUS_SVC_ERR_ARGUMENT);
            return 1;
        }
    }
    if (has_vibrate) {
        vibrate = 9u;
        (void)ppg_parse_u32(cmd, "vibrate=", &vibrate);
        if (vibrate > 1u) {
            ppg_send_rc_error(ctx, "notify_bad_argument", CANOPUS_SVC_ERR_ARGUMENT);
            return 1;
        }
    }
    if (has_reminder && (!ppg_parse_u32(cmd, "reminder=", &reminder) || reminder > 1u)) {
        ppg_send_rc_error(ctx, "notify_bad_argument", CANOPUS_SVC_ERR_ARGUMENT);
        return 1;
    }
    if (has_events && (!ppg_parse_u32(cmd, "events=", &events) || events > 1u)) {
        ppg_send_rc_error(ctx, "notify_bad_argument", CANOPUS_SVC_ERR_ARGUMENT);
        return 1;
    }
    if (has_action_id && !ppg_parse_u32(cmd, "action_id=", &action_id)) {
        ppg_send_rc_error(ctx, "notify_bad_argument", CANOPUS_SVC_ERR_ARGUMENT);
        return 1;
    }
    if (action_label[0] != '\0' && ppg_strlen(action_label) >= CANOPUS_NOTIFY_ACTION_LABEL_MAX)
        action_label[CANOPUS_NOTIFY_ACTION_LABEL_MAX - 1u] = '\0';
    if (source[0] != '\0' && ppg_strlen(source) >= CANOPUS_NOTIFY_SOURCE_MAX)
        source[CANOPUS_NOTIFY_SOURCE_MAX - 1u] = '\0';
    if (has_preset && has_pattern) {
        ppg_send_rc_error(ctx, "notify_bad_argument", CANOPUS_SVC_ERR_ARGUMENT);
        return 1;
    }
    if (has_preset) {
        if (vibrate == 0u || !ctx->haptics || !ctx->haptics->vibrate ||
            !ppg_notify_preset_steps(cmd, &preset_steps, &preset_count)) {
            ppg_send_rc_error(ctx, "notify_bad_argument", CANOPUS_SVC_ERR_ARGUMENT);
            return 1;
        }
    }
    if (has_pattern) {
        if (vibrate == 0u || !ctx->haptics || !ctx->haptics->vibrate ||
            !ppg_notify_pattern_steps(cmd, pattern_steps, &pattern_count)) {
            ppg_send_rc_error(ctx, "notify_bad_argument", CANOPUS_SVC_ERR_ARGUMENT);
            return 1;
        }
    }
    if (title[0] != '\0' && ppg_strlen(title) >= CANOPUS_NOTIFY_TITLE_MAX) title[CANOPUS_NOTIFY_TITLE_MAX - 1u] = '\0';
    if (ppg_strlen(body) >= CANOPUS_NOTIFY_BODY_MAX) body[CANOPUS_NOTIFY_BODY_MAX - 1u] = '\0';
    request.struct_size = sizeof(request);
    request.title = title;
    request.body = body;
    request.source = source[0] != '\0' ? source : 0;
    request.icon_path = (has_icon && icon[0] != '\0') ? icon : 0;
    request.action_id = action_id;
    request.action_label = action_label[0] != '\0' ? action_label : 0;
    if (reminder != 0u) request.flags |= CANOPUS_NOTIFY_FLAG_REMINDER;
    if (events != 0u) request.flags |= CANOPUS_NOTIFY_FLAG_EVENTS;
    /* A custom preset/pattern suppresses the Supervisor's system haptic and is
     * played by our own scheduler below. Otherwise let the Supervisor play its
     * notification haptic and report whether it actually ran. */
    if (vibrate != 0u && !has_preset && !has_pattern) {
        request.flags |= CANOPUS_NOTIFY_FLAG_VIBRATE;
    }
    result.struct_size = sizeof(result);
    rc = ctx->notify->post(ctx, &request, &result);
    if (rc < 0) {
        ppg_send_rc_error(ctx, "notify_failed", rc);
        return 1;
    }
    ppg_notify_ui_bind(result.notification_id, has_ui ? (uint8_t)ui_template : 0u);
    if (has_preset || has_pattern) {
        const uint16_t *steps = has_preset ? preset_steps : pattern_steps;
        uint32_t count = has_preset ? preset_count : pattern_count;
        if (ppg_haptic_start(ctx, steps, count)) {
            ppg_device_tick(ctx);
        }
    }
    ppg_buf_init(&buf);
    ppg_buf_puts(&buf, "NOTIFY_OK id=");
    ppg_buf_u32(&buf, result.notification_id);
    ppg_buf_puts(&buf, " haptic=");
    if (has_preset) {
        ppg_buf_puts(&buf, "preset");
    } else if (has_pattern) {
        ppg_buf_puts(&buf, "pattern");
    } else if (vibrate == 0u) {
        ppg_buf_puts(&buf, "off");
    } else {
        ppg_buf_puts(&buf,
                     (result.flags & CANOPUS_NOTIFY_RESULT_VIBRATED) != 0u
                         ? "played"
                         : "skipped");
    }
    (void)ppg_send_reply(ctx, &buf);
    return 1;
}

static int32_t ppg_device_wakelock_release(const struct canopus_context_v1 *ctx,
                                           const struct canopus_display_obj *display)
{
    int32_t lock = ppg_state.device_wake_lock;
    int32_t rc = CANOPUS_SVC_OK;
    if (lock >= 0 && display && display->release_wake_lock) {
        rc = display->release_wake_lock(ctx, lock);
    }
    ppg_state.device_wake_lock = -1;
    return rc;
}

static int32_t ppg_device_wakelock_acquire(const struct canopus_context_v1 *ctx,
                                           const struct canopus_display_obj *display)
{
    int32_t lock;
    if (!display || !display->acquire_wake_lock) {
        return CANOPUS_SVC_ERR_UNSUPPORTED;
    }
    lock = display->acquire_wake_lock(ctx, CANOPUS_WAKELOCK_SCREEN);
    if (lock >= 0) ppg_state.device_wake_lock = lock;
    return lock;
}

static int ppg_handle_display(const struct canopus_context_v1 *ctx, const char *cmd)
{
    struct ppg_text_buf buf;
    const struct canopus_display_obj *display = ctx->display;
    if (!ppg_starts_with(cmd, "DISPLAY_")) return 0;
    if (!display) {
        ppg_send_rc_error(ctx, "display_unsupported", CANOPUS_SVC_ERR_UNSUPPORTED);
        return 1;
    }
    if (ppg_starts_with(cmd, "DISPLAY_BRIGHTNESS ")) {
        uint32_t percent = 0u;
        int32_t rc;
        if (!ppg_parse_u32(cmd, "percent=", &percent) || percent > 100u ||
            !display->set_brightness) {
            ppg_send_rc_error(ctx, "display_bad_percent", CANOPUS_SVC_ERR_ARGUMENT);
            return 1;
        }
        rc = display->set_brightness(ctx, percent);
        if (rc != CANOPUS_SVC_OK) {
            ppg_send_rc_error(ctx, "display_failed", rc);
            return 1;
        }
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "DISPLAY_OK brightness=");
        ppg_buf_u32(&buf, percent);
        (void)ppg_send_reply(ctx, &buf);
        return 1;
    }
    if (ppg_streq(cmd, "DISPLAY_WAKE")) {
        int32_t rc;
        if (!display->wake_screen) {
            ppg_send_rc_error(ctx, "display_unsupported", CANOPUS_SVC_ERR_UNSUPPORTED);
            return 1;
        }
        rc = display->wake_screen(ctx);
        if (rc != CANOPUS_SVC_OK) {
            ppg_send_rc_error(ctx, "display_failed", rc);
            return 1;
        }
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "DISPLAY_OK wake=1");
        (void)ppg_send_reply(ctx, &buf);
        return 1;
    }
    if (ppg_starts_with(cmd, "DISPLAY_WAKELOCK_ACQUIRE")) {
        int32_t lock;
        int already = ppg_state.device_wake_lock >= 0;
        if (!display->acquire_wake_lock) {
            ppg_send_rc_error(ctx, "display_unsupported", CANOPUS_SVC_ERR_UNSUPPORTED);
            return 1;
        }
        /* 先释放旧锁再重新获取，确保屏幕常亮真正生效。 */
        if (already) (void)ppg_device_wakelock_release(ctx, display);
        lock = ppg_device_wakelock_acquire(ctx, display);
        if (lock < 0) {
            ppg_send_rc_error(ctx, "wakelock_failed", lock);
            return 1;
        }
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "WAKELOCK_OK state=held id=");
        ppg_buf_i32(&buf, lock);
        ppg_buf_puts(&buf, " already=");
        ppg_buf_u32(&buf, already ? 1u : 0u);
        (void)ppg_send_reply(ctx, &buf);
        return 1;
    }
    if (ppg_starts_with(cmd, "DISPLAY_WAKELOCK_RELEASE")) {
        int32_t lock = ppg_state.device_wake_lock;
        int32_t rc = CANOPUS_SVC_OK;
        if (lock >= 0) {
            rc = ppg_device_wakelock_release(ctx, display);
            if (rc < 0) {
                ppg_send_rc_error(ctx, "wakelock_failed", rc);
                return 1;
            }
        }
        /* 先获取一次再释放，确保屏幕常亮真正关闭。 */
        if (display->acquire_wake_lock && display->release_wake_lock) {
            int32_t opposite = ppg_device_wakelock_acquire(ctx, display);
            if (opposite >= 0) {
                lock = opposite;
                rc = ppg_device_wakelock_release(ctx, display);
                if (rc < 0) {
                    ppg_send_rc_error(ctx, "wakelock_failed", rc);
                    return 1;
                }
            }
        }
        ppg_state.device_wake_lock = -1;
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "WAKELOCK_OK state=released id=");
        ppg_buf_i32(&buf, lock);
        (void)ppg_send_reply(ctx, &buf);
        return 1;
    }
    if (ppg_streq(cmd, "DISPLAY_STATE") || ppg_streq(cmd, "DISPLAY_INFO")) {
        uint32_t width = 0u;
        uint32_t height = 0u;
        int screen = display->is_screen_on ? display->is_screen_on(ctx) : -1;
        if (display->get_resolution) display->get_resolution(ctx, &width, &height);
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "DISPLAY_STATE screen=");
        ppg_buf_i32(&buf, screen);
        ppg_buf_puts(&buf, " brightness=");
        if (display->get_brightness) {
            uint32_t brightness = display->get_brightness(ctx);
            if (brightness == CANOPUS_DISPLAY_BRIGHTNESS_UNKNOWN) {
                ppg_buf_puts(&buf, "unknown");
            } else {
                ppg_buf_u32(&buf, brightness);
            }
        } else {
            ppg_buf_puts(&buf, "unknown");
        }
        ppg_buf_puts(&buf, " width=");
        ppg_buf_u32(&buf, width);
        ppg_buf_puts(&buf, " height=");
        ppg_buf_u32(&buf, height);
        ppg_buf_puts(&buf, " wakelock=");
        ppg_buf_u32(&buf, ppg_state.device_wake_lock >= 0 ? 1u : 0u);
        (void)ppg_send_reply(ctx, &buf);
        return 1;
    }
    ppg_send_error(ctx, "unknown_display_command");
    return 1;
}

static int ppg_handle_system(const struct canopus_context_v1 *ctx, const char *cmd)
{
    struct ppg_text_buf buf;
    const struct canopus_system_obj *system = ctx->system;
    if (!ppg_starts_with(cmd, "SYSTEM_") && !ppg_starts_with(cmd, "DEVICE_CAPS")) return 0;
    if (ppg_starts_with(cmd, "SYSTEM_INFO")) {
        uint32_t battery = CANOPUS_SYSTEM_BATTERY_UNKNOWN;
        int charging = -1;
        uint64_t uptime = 0u;
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "SYSTEM_INFO");
        if (system) {
            const char *target = system->target_id ? system->target_id(ctx) : 0;
            const char *model = system->device_model ? system->device_model(ctx) : 0;
            const char *firmware = system->firmware_version ? system->firmware_version(ctx) : 0;
            if (system->battery_level) battery = system->battery_level(ctx);
            if (system->is_charging) charging = system->is_charging(ctx);
            if (system->uptime_ms) uptime = system->uptime_ms(ctx);
            ppg_buf_puts(&buf, " target=");
            ppg_buf_puts(&buf, target ? target : "unknown");
            ppg_buf_puts(&buf, " model_b64=");
            ppg_b64_encode_puts(&buf, model ? model : "");
            ppg_buf_puts(&buf, " firmware_b64=");
            ppg_b64_encode_puts(&buf, firmware ? firmware : "");
            ppg_buf_puts(&buf, " framework=");
            ppg_buf_u32(&buf, system->framework_revision ? system->framework_revision(ctx) : 0u);
        }
        ppg_buf_puts(&buf, " battery=");
        if (battery == CANOPUS_SYSTEM_BATTERY_UNKNOWN) ppg_buf_puts(&buf, "unknown");
        else ppg_buf_u32(&buf, battery);
        ppg_buf_puts(&buf, " charging=");
        ppg_buf_i32(&buf, charging);
        ppg_buf_puts(&buf, " uptime_ms=");
        ppg_buf_u32(&buf, (uint32_t)(uptime > 0xffffffffu ? 0xffffffffu : uptime));
        (void)ppg_send_reply(ctx, &buf);
        return 1;
    }
    if (ppg_starts_with(cmd, "SYSTEM_CAPS") || ppg_starts_with(cmd, "DEVICE_CAPS")) {
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "DEVICE_CAPS");
        ppg_buf_puts(&buf, " haptics=");
        ppg_buf_u32(&buf, (ctx->haptics && ctx->haptics->vibrate) ? 1u : 0u);
        ppg_buf_puts(&buf, " pattern=");
        ppg_buf_u32(&buf, (ctx->haptics && ctx->haptics->vibrate_pattern) ? 1u : 0u);
        ppg_buf_puts(&buf, " preset=");
        ppg_buf_u32(&buf, (ctx->haptics && ctx->haptics->vibrate_preset) ? 1u : 0u);
        ppg_buf_puts(&buf, " cancel=");
        ppg_buf_u32(&buf, (ctx->haptics && ctx->haptics->cancel) ? 1u : 0u);
        ppg_buf_puts(&buf, " notify=");
        ppg_buf_u32(&buf, (ctx->notify && ctx->notify->post) ? 1u : 0u);
        ppg_buf_puts(&buf, " notify_icon=");
        ppg_buf_u32(&buf, (ctx->notify && ctx->notify->post) ? 1u : 0u);
        ppg_buf_puts(&buf, " notify_events=");
        ppg_buf_u32(&buf, (ctx->notify && ctx->notify->listen && s_notify_listening) ? 1u : 0u);
        ppg_buf_puts(&buf, " notify_actions=");
        ppg_buf_puts(&buf, "0");
        ppg_buf_puts(&buf, " notify_source_max=");
        ppg_buf_u32(&buf, CANOPUS_NOTIFY_SOURCE_MAX - 1u);
        ppg_buf_puts(&buf, " notify_action_label_max=");
        ppg_buf_u32(&buf, CANOPUS_NOTIFY_ACTION_LABEL_MAX - 1u);
        ppg_buf_puts(&buf, " ui=");
        ppg_buf_puts(&buf, "1");
        ppg_buf_puts(&buf, " ui_max=");
        ppg_buf_u32(&buf, PPG_UI_DOC_MAX);
        ppg_buf_puts(&buf, " ui_templates=");
        ppg_buf_u32(&buf, 8u);
        ppg_buf_puts(&buf, " ui_volatile=");
        ppg_buf_u32(&buf, 4u);
        ppg_buf_puts(&buf, " ui_fill=");
        ppg_buf_puts(&buf, "1");
        ppg_buf_puts(&buf, " ui_fill_max=");
        ppg_buf_u32(&buf, PPG_UI_FILL_MAX);
        ppg_buf_puts(&buf, " ui_state=1");
        ppg_buf_puts(&buf, " ui_color=1");
        ppg_buf_puts(&buf, " display=");
        ppg_buf_u32(&buf, ctx->display ? 1u : 0u);
        ppg_buf_puts(&buf, " brightness=");
        ppg_buf_u32(&buf, (ctx->display && ctx->display->set_brightness) ? 1u : 0u);
        ppg_buf_puts(&buf, " wake=");
        ppg_buf_u32(&buf, (ctx->display && ctx->display->wake_screen) ? 1u : 0u);
        ppg_buf_puts(&buf, " wakelock=");
        ppg_buf_u32(&buf, (ctx->display && ctx->display->acquire_wake_lock) ? 1u : 0u);
        ppg_buf_puts(&buf, " system=");
        ppg_buf_u32(&buf, ctx->system ? 1u : 0u);
        ppg_buf_puts(&buf, " max_vibrate_ms=");
        ppg_buf_u32(&buf, CANOPUS_HAPTIC_MAX_MS);
        ppg_buf_puts(&buf, " max_pattern=");
        ppg_buf_u32(&buf, CANOPUS_HAPTIC_PATTERN_MAX);
        ppg_buf_puts(&buf, " title_max=");
        ppg_buf_u32(&buf, CANOPUS_NOTIFY_TITLE_MAX - 1u);
        ppg_buf_puts(&buf, " body_max=");
        ppg_buf_u32(&buf, CANOPUS_NOTIFY_BODY_MAX - 1u);
        (void)ppg_send_reply(ctx, &buf);
        return 1;
    }
    ppg_send_error(ctx, "unknown_system_command");
    return 1;
}

int ppg_handle_device_command(const struct canopus_context_v1 *ctx, const char *cmd)
{
    if (!ctx || !cmd) return 0;
    if (ppg_handle_haptic(ctx, cmd)) return 1;
    if (ppg_handle_notify(ctx, cmd)) return 1;
    if (ppg_handle_display(ctx, cmd)) return 1;
    if (ppg_handle_system(ctx, cmd)) return 1;
    return 0;
}

void ppg_device_cleanup(const struct canopus_context_v1 *ctx)
{
    ppg_notify_page_cleanup(ctx);
    if (ctx && ctx->notify && ctx->notify->listen) {
        (void)ctx->notify->listen(ctx, 0, 0);
    }
    s_notify_listening = 0u;
    s_notify_event_head = 0u;
    s_notify_event_tail = 0u;
    for (uint32_t i = 0u; i < PPG_NOTIFY_UI_BINDINGS; i++) {
        s_notify_ui[i].used = 0u;
        s_notify_ui[i].template_id = 0u;
        s_notify_ui[i].notification_id = 0u;
    }
    ppg_haptic_stop(ctx);
    if (ctx && ctx->display && ctx->display->release_wake_lock &&
        ppg_state.device_wake_lock >= 0) {
        (void)ctx->display->release_wake_lock(ctx, ppg_state.device_wake_lock);
    }
    ppg_state.device_wake_lock = -1;
}
