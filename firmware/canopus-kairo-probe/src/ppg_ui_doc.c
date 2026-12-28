#include "ppg_internal.h"
#include "canopus_ui.h"

/* Bounded JSON reader/renderer for custom Canopus UI documents.
 * The phone Side serializes these documents from a fixed schema; this file
 * accepts arbitrary object key order and rejects unknown fields, oversize
 * strings and broken action targets before a template can be stored. */

#define UI_STR_TITLE_MAX 64u
#define UI_STR_TEXT_MAX 256u
#define UI_STR_LABEL_MAX 64u
#define UI_STR_VALUE_MAX 64u
#define UI_STR_DETAIL_MAX 128u
#define UI_STR_KEY_MAX 24u
#define UI_STR_COLOR_MAX 32u

struct ui_jp {
    const uint8_t *p;
    const uint8_t *end;
};

static int ui_jp_eat(struct ui_jp *j, char c)
{
    if (j->p >= j->end || *j->p != (uint8_t)c) return 0;
    j->p++;
    return 1;
}

static void ui_jp_ws(struct ui_jp *j)
{
    while (j->p < j->end) {
        uint8_t c = *j->p;
        if (c == ' ' || c == '\t' || c == '\r' || c == '\n') j->p++;
        else break;
    }
}

static int ui_jp_hex4(struct ui_jp *j, uint32_t *out)
{
    uint32_t v = 0u;
    uint32_t i;
    if (j->end - j->p < 4) return 0;
    for (i = 0u; i < 4u; i++) {
        uint8_t c = *j->p++;
        v <<= 4;
        if (c >= '0' && c <= '9') v |= (uint32_t)(c - '0');
        else if (c >= 'a' && c <= 'f') v |= (uint32_t)(c - 'a' + 10);
        else if (c >= 'A' && c <= 'F') v |= (uint32_t)(c - 'A' + 10);
        else return 0;
    }
    *out = v;
    return 1;
}

static int ui_jp_put_byte(struct ui_jp *j, char *out, uint32_t out_size,
                          uint32_t *len, uint8_t byte)
{
    (void)j;
    if (out) {
        if (*len + 1u >= out_size) return 0;
        out[*len] = (char)byte;
    }
    (*len)++;
    return 1;
}

static int ui_jp_string(struct ui_jp *j, char *out, uint32_t out_size)
{
    uint32_t len = 0u;
    if (out && out_size > 0u) out[0] = '\0';
    ui_jp_ws(j);
    if (!ui_jp_eat(j, '"')) return 0;
    while (j->p < j->end) {
        uint8_t c = *j->p++;
        if (c == '"') {
            if (out && out_size > 0u)
                out[len < out_size ? len : out_size - 1u] = '\0';
            return 1;
        }
        if (c == '\\') {
            uint32_t cp;
            if (j->p >= j->end) return 0;
            c = *j->p++;
            if (c == '"' || c == '\\' || c == '/') {
                if (!ui_jp_put_byte(j, out, out_size, &len, c)) return 0;
            } else if (c == 'b') {
                if (!ui_jp_put_byte(j, out, out_size, &len, '\b')) return 0;
            } else if (c == 'f') {
                if (!ui_jp_put_byte(j, out, out_size, &len, '\f')) return 0;
            } else if (c == 'n') {
                if (!ui_jp_put_byte(j, out, out_size, &len, '\n')) return 0;
            } else if (c == 'r') {
                if (!ui_jp_put_byte(j, out, out_size, &len, '\r')) return 0;
            } else if (c == 't') {
                if (!ui_jp_put_byte(j, out, out_size, &len, '\t')) return 0;
            } else if (c == 'u') {
                if (!ui_jp_hex4(j, &cp)) return 0;
                if (cp >= 0xd800u && cp <= 0xdbffu) {
                    uint32_t low;
                    if (j->end - j->p < 6 || j->p[0] != '\\' || j->p[1] != 'u')
                        return 0;
                    j->p += 2;
                    if (!ui_jp_hex4(j, &low) || low < 0xdc00u || low > 0xdfffu)
                        return 0;
                    cp = 0x10000u + ((cp - 0xd800u) << 10) + (low - 0xdc00u);
                } else if (cp >= 0xdc00u && cp <= 0xdfffu) {
                    return 0;
                }
                if (cp < 0x80u) {
                    if (!ui_jp_put_byte(j, out, out_size, &len, (uint8_t)cp)) return 0;
                } else if (cp < 0x800u) {
                    if (!ui_jp_put_byte(j, out, out_size, &len,
                                        (uint8_t)(0xc0u | (cp >> 6)))) return 0;
                    if (!ui_jp_put_byte(j, out, out_size, &len,
                                        (uint8_t)(0x80u | (cp & 0x3fu)))) return 0;
                } else if (cp < 0x10000u) {
                    if (!ui_jp_put_byte(j, out, out_size, &len,
                                        (uint8_t)(0xe0u | (cp >> 12)))) return 0;
                    if (!ui_jp_put_byte(j, out, out_size, &len,
                                        (uint8_t)(0x80u | ((cp >> 6) & 0x3fu)))) return 0;
                    if (!ui_jp_put_byte(j, out, out_size, &len,
                                        (uint8_t)(0x80u | (cp & 0x3fu)))) return 0;
                } else {
                    if (!ui_jp_put_byte(j, out, out_size, &len,
                                        (uint8_t)(0xf0u | (cp >> 18)))) return 0;
                    if (!ui_jp_put_byte(j, out, out_size, &len,
                                        (uint8_t)(0x80u | ((cp >> 12) & 0x3fu)))) return 0;
                    if (!ui_jp_put_byte(j, out, out_size, &len,
                                        (uint8_t)(0x80u | ((cp >> 6) & 0x3fu)))) return 0;
                    if (!ui_jp_put_byte(j, out, out_size, &len,
                                        (uint8_t)(0x80u | (cp & 0x3fu)))) return 0;
                }
            } else {
                return 0;
            }
            continue;
        }
        if (c < 0x20u) return 0;
        if (!ui_jp_put_byte(j, out, out_size, &len, c)) return 0;
    }
    return 0;
}

static int ui_jp_skip_string(struct ui_jp *j)
{
    return ui_jp_string(j, 0, 0u);
}

static int ui_jp_skip_value(struct ui_jp *j, uint32_t depth)
{
    uint8_t c;
    if (depth > 12u) return 0;
    ui_jp_ws(j);
    if (j->p >= j->end) return 0;
    c = *j->p;
    if (c == '"') return ui_jp_skip_string(j);
    if (c == '{') {
        int first = 1;
        j->p++;
        for (;;) {
            int more;
            ui_jp_ws(j);
            if (j->p >= j->end) return 0;
            if (*j->p == '}') {
                if (!first) { /* handled by separator check below */ }
                j->p++;
                return 1;
            }
            if (!first) {
                if (*j->p != ',') return 0;
                j->p++;
                ui_jp_ws(j);
                if (j->p >= j->end || *j->p == '}') return 0;
            }
            first = 0;
            if (!ui_jp_skip_string(j)) return 0;
            ui_jp_ws(j);
            if (!ui_jp_eat(j, ':')) return 0;
            if (!ui_jp_skip_value(j, depth + 1u)) return 0;
            more = 1;
            (void)more;
        }
    }
    if (c == '[') {
        int first = 1;
        j->p++;
        for (;;) {
            ui_jp_ws(j);
            if (j->p >= j->end) return 0;
            if (*j->p == ']') {
                j->p++;
                return 1;
            }
            if (!first) {
                if (*j->p != ',') return 0;
                j->p++;
                ui_jp_ws(j);
                if (j->p >= j->end || *j->p == ']') return 0;
            }
            first = 0;
            if (!ui_jp_skip_value(j, depth + 1u)) return 0;
        }
    }
    if (j->end - j->p >= 4 && j->p[0] == 't' && j->p[1] == 'r' &&
        j->p[2] == 'u' && j->p[3] == 'e') {
        j->p += 4;
        return 1;
    }
    if (j->end - j->p >= 5 && j->p[0] == 'f' && j->p[1] == 'a' &&
        j->p[2] == 'l' && j->p[3] == 's' && j->p[4] == 'e') {
        j->p += 5;
        return 1;
    }
    if (j->end - j->p >= 4 && j->p[0] == 'n' && j->p[1] == 'u' &&
        j->p[2] == 'l' && j->p[3] == 'l') {
        j->p += 4;
        return 1;
    }
    if (c == '-') j->p++;
    if (j->p >= j->end || *j->p < '0' || *j->p > '9') return 0;
    while (j->p < j->end && *j->p >= '0' && *j->p <= '9') j->p++;
    if (j->p < j->end && *j->p == '.') {
        j->p++;
        if (j->p >= j->end || *j->p < '0' || *j->p > '9') return 0;
        while (j->p < j->end && *j->p >= '0' && *j->p <= '9') j->p++;
    }
    if (j->p < j->end && (*j->p == 'e' || *j->p == 'E')) {
        j->p++;
        if (j->p < j->end && (*j->p == '+' || *j->p == '-')) j->p++;
        if (j->p >= j->end || *j->p < '0' || *j->p > '9') return 0;
        while (j->p < j->end && *j->p >= '0' && *j->p <= '9') j->p++;
    }
    return 1;
}

static int ui_jp_u32(struct ui_jp *j, uint32_t *out)
{
    uint32_t v = 0u;
    uint32_t digits = 0u;
    ui_jp_ws(j);
    while (j->p < j->end && *j->p >= '0' && *j->p <= '9') {
        if (v > 1000000u) return 0;
        v = v * 10u + (uint32_t)(*j->p - '0');
        j->p++;
        digits++;
    }
    if (digits == 0u || v > 1000000u) return 0;
    if (j->p < j->end && (*j->p == '.' || *j->p == 'e' || *j->p == 'E'))
        return 0;
    *out = v;
    return 1;
}

static int ui_jp_bool(struct ui_jp *j, uint8_t *out)
{
    ui_jp_ws(j);
    if (j->end - j->p >= 4 && j->p[0] == 't' && j->p[1] == 'r' &&
        j->p[2] == 'u' && j->p[3] == 'e') {
        j->p += 4;
        *out = 1u;
        return 1;
    }
    if (j->end - j->p >= 5 && j->p[0] == 'f' && j->p[1] == 'a' &&
        j->p[2] == 'l' && j->p[3] == 's' && j->p[4] == 'e') {
        j->p += 5;
        *out = 0u;
        return 1;
    }
    return 0;
}

static int ui_jp_obj_next(struct ui_jp *j, int *first)
{
    ui_jp_ws(j);
    if (j->p >= j->end) return -1;
    if (*first) {
        *first = 0;
        if (*j->p == '}') {
            j->p++;
            return 0;
        }
        return 1;
    }
    if (*j->p == '}') {
        j->p++;
        return 0;
    }
    if (*j->p != ',') return -1;
    j->p++;
    ui_jp_ws(j);
    if (j->p >= j->end || *j->p == '}') return -1;
    return 1;
}

static int ui_jp_arr_next(struct ui_jp *j, int *first)
{
    ui_jp_ws(j);
    if (j->p >= j->end) return -1;
    if (*first) {
        *first = 0;
        if (*j->p == ']') {
            j->p++;
            return 0;
        }
        return 1;
    }
    if (*j->p == ']') {
        j->p++;
        return 0;
    }
    if (*j->p != ',') return -1;
    j->p++;
    ui_jp_ws(j);
    if (j->p >= j->end || *j->p == ']') return -1;
    return 1;
}

static int ui_jp_key(struct ui_jp *j, char *out, uint32_t out_size)
{
    ui_jp_ws(j);
    if (!ui_jp_string(j, out, out_size)) return 0;
    ui_jp_ws(j);
    return ui_jp_eat(j, ':');
}

static int ui_fill_key_char(char c)
{
    return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') ||
           (c >= '0' && c <= '9') || c == '_' || c == '-' || c == '.';
}

static int ui_fill_key_valid(const char *key)
{
    uint32_t n = 0u;
    while (key[n]) {
        if (n >= PPG_UI_FILL_KEY_MAX || !ui_fill_key_char(key[n])) return 0;
        n++;
    }
    return n > 0u;
}

/* Finds key in the validated fill object. Strings decode into out_text when
 * supplied; booleans and unsigned integers return their typed value. */
static int ui_fill_lookup_ex(const uint8_t *fill, uint32_t fill_len,
                             const char *key, uint8_t *out_kind,
                             uint8_t *out_bool, uint32_t *out_uint,
                             char *out_text, uint32_t out_text_size)
{
    struct ui_jp j;
    char cur[PPG_UI_FILL_KEY_MAX + 1];
    int first = 1;
    int more;
    if (!fill || fill_len == 0u) return 0;
    j.p = fill;
    j.end = fill + fill_len;
    ui_jp_ws(&j);
    if (!ui_jp_eat(&j, '{')) return 0;
    while ((more = ui_jp_obj_next(&j, &first)) > 0) {
        if (!ui_jp_key(&j, cur, sizeof(cur))) return 0;
        if (ppg_streq(cur, key)) {
            ui_jp_ws(&j);
            if (j.p >= j.end) return 0;
            if (*j.p == '"') {
                if (out_text) {
                    if (!ui_jp_string(&j, out_text, out_text_size)) return 0;
                } else if (!ui_jp_skip_string(&j)) {
                    return 0;
                }
                if (out_kind) *out_kind = 1u;
                return 1;
            }
            if (*j.p == 't' || *j.p == 'f') {
                uint8_t b = 0u;
                if (!ui_jp_bool(&j, &b)) return 0;
                if (out_kind) *out_kind = 2u;
                if (out_bool) *out_bool = b;
                return 1;
            }
            {
                uint32_t u = 0u;
                if (!ui_jp_u32(&j, &u)) return 0;
                if (out_kind) *out_kind = 3u;
                if (out_uint) *out_uint = u;
                return 1;
            }
        }
        if (!ui_jp_skip_value(&j, 1u)) return 0;
    }
    return 0;
}

static uint32_t ui_format_u32(uint32_t value, char *out)
{
    char tmp[10];
    uint32_t n = 0u, i = 0u;
    if (value == 0u) {
        out[0] = '0';
        out[1] = '\0';
        return 1u;
    }
    while (value > 0u && n < sizeof(tmp)) {
        tmp[n++] = (char)('0' + (value % 10u));
        value /= 10u;
    }
    while (n > 0u) out[i++] = tmp[--n];
    out[i] = '\0';
    return i;
}

/* Expands {{key}} placeholders from fill; unknown/malformed tokens stay literal. */
static void ui_expand_text(const char *src, uint32_t src_len,
                           char *out, uint32_t out_size,
                           const uint8_t *fill, uint32_t fill_len)
{
    uint32_t i = 0u, o = 0u;
    if (!out || out_size == 0u) return;
    while (i < src_len && src[i] != '\0' && o + 1u < out_size) {
        if (src[i] == '{' && i + 1u < src_len && src[i + 1u] == '{') {
            char key[PPG_UI_FILL_KEY_MAX + 1];
            char val[PPG_UI_FILL_VALUE_MAX + 1];
            uint32_t kn = 0u, k = i + 2u, vl = 0u;
            int closed = 0;
            while (k + 1u < src_len && kn <= PPG_UI_FILL_KEY_MAX) {
                if (src[k] == '}' && src[k + 1u] == '}') {
                    closed = kn > 0u;
                    break;
                }
                if (kn >= PPG_UI_FILL_KEY_MAX || !ui_fill_key_char(src[k])) break;
                key[kn++] = src[k++];
            }
            if (closed) {
                uint8_t kind = 0u, b = 0u;
                uint32_t u = 0u;
                key[kn] = '\0';
                if (fill && ui_fill_lookup_ex(fill, fill_len, key, &kind, &b,
                                              &u, val, sizeof(val))) {
                    uint32_t x = 0u;
                    if (kind == 2u) {
                        if (b) {
                            val[0] = 't'; val[1] = 'r'; val[2] = 'u'; val[3] = 'e';
                            vl = 4u;
                        } else {
                            val[0] = 'f'; val[1] = 'a'; val[2] = 'l'; val[3] = 's'; val[4] = 'e';
                            vl = 5u;
                        }
                        val[vl] = '\0';
                    } else if (kind == 3u) {
                        vl = ui_format_u32(u, val);
                    } else {
                        vl = ppg_strlen(val);
                    }
                    while (x < vl && o + 1u < out_size) out[o++] = val[x++];
                    i = k + 2u;
                    continue;
                }
            }
        }
        out[o++] = src[i++];
    }
    out[o] = '\0';
}

static int ui_fill_placeholder_key(const char *text, char *out, uint32_t out_size)
{
    uint32_t n = 0u;
    if (!text || text[0] != '{' || text[1] != '{') return 0;
    text += 2;
    while (text[n] != '\0' && !(text[n] == '}' && text[n + 1u] == '}')) {
        if (n >= PPG_UI_FILL_KEY_MAX || !ui_fill_key_char(text[n])) return 0;
        if (out && n + 1u < out_size) out[n] = text[n];
        n++;
    }
    if (n == 0u || text[n] != '}' || text[n + 1u] != '}' ||
        text[n + 2u] != '\0') return 0;
    if (out && out_size > 0u) out[n < out_size ? n : out_size - 1u] = '\0';
    return 1;
}

static int ui_parse_hex_color(const char *text, uint32_t *out)
{
    uint32_t i;
    uint32_t value = 0u;
    if (!text || text[0] != '#' || ppg_strlen(text) != 7u) return 0;
    for (i = 1u; i < 7u; i++) {
        uint32_t digit;
        char c = text[i];
        if (c >= '0' && c <= '9') digit = (uint32_t)(c - '0');
        else if (c >= 'a' && c <= 'f') digit = (uint32_t)(c - 'a' + 10);
        else if (c >= 'A' && c <= 'F') digit = (uint32_t)(c - 'A' + 10);
        else return 0;
        value = (value << 4) | digit;
    }
    if (out) *out = value;
    return 1;
}

static int ui_color_spec_valid(const char *text)
{
    return ui_parse_hex_color(text, 0) ||
           ui_fill_placeholder_key(text, 0, 0u);
}

static int ui_jp_text_is(const char *text, const char *literal)
{
    return ppg_streq(text, literal);
}

static int ui_action_parse(const char *text, uint8_t *kind, uint8_t *page,
                           uint32_t *emit_id)
{
    *page = 0u;
    *emit_id = 0u;
    if (text[0] == '\0') return 0;
    if (ui_jp_text_is(text, "back")) {
        *kind = PPG_UI_ACTION_BACK;
        return 1;
    }
    if (ui_jp_text_is(text, "close")) {
        *kind = PPG_UI_ACTION_CLOSE;
        return 1;
    }
    if (ui_jp_text_is(text, "vibrate")) {
        *kind = PPG_UI_ACTION_VIBRATE;
        return 1;
    }
    if (ppg_starts_with(text, "emit:")) {
        const char *p = text + 5;
        uint32_t v = 0u;
        if (*p == '\0') return 0;
        while (*p) {
            uint32_t digit;
            if (*p < '0' || *p > '9') return 0;
            digit = (uint32_t)(*p - '0');
            if (v > (0xffffffffu - digit) / 10u) return 0;
            v = v * 10u + digit;
            p++;
        }
        if (v == 0u) return 0;
        *kind = PPG_UI_ACTION_EMIT;
        *emit_id = v;
        return 1;
    }
    if (ppg_starts_with(text, "page:")) {
        const char *p = text + 5;
        uint32_t v = 0u;
        if (*p == '\0') return 0;
        while (*p) {
            if (*p < '0' || *p > '9') return 0;
            v = v * 10u + (uint32_t)(*p - '0');
            if (v > 4u) return 0;
            p++;
        }
        if (v == 0u) return 0;
        *kind = PPG_UI_ACTION_PAGE;
        *page = (uint8_t)(v - 1u);
        return 1;
    }
    return 0;
}

static int ui_style_parse(const char *text, uint32_t *style)
{
    if (text[0] == '\0' || ui_jp_text_is(text, "body")) *style = CANOPUS_UI_TEXT_BODY;
    else if (ui_jp_text_is(text, "title")) *style = CANOPUS_UI_TEXT_TITLE;
    else if (ui_jp_text_is(text, "description")) *style = CANOPUS_UI_TEXT_DESCRIPTION;
    else if (ui_jp_text_is(text, "warning")) *style = CANOPUS_UI_TEXT_WARNING;
    else return 0;
    return 1;
}

static void ui_zero_bytes(void *ptr, uint32_t size)
{
    uint8_t *bytes = (uint8_t *)ptr;
    while (size-- > 0u) *bytes++ = 0u;
}

struct ui_node_fields {
    char type[16];
    char title[UI_STR_TITLE_MAX];
    char text[UI_STR_TEXT_MAX];
    char label[UI_STR_LABEL_MAX];
    char value[UI_STR_VALUE_MAX];
    char detail[UI_STR_DETAIL_MAX];
    char style[16];
    char action[16];
    char foreground[UI_STR_COLOR_MAX];
    char background[UI_STR_COLOR_MAX];
    char border[UI_STR_COLOR_MAX];
    char checked_key[PPG_UI_FILL_KEY_MAX + 1u];
    char active_key[PPG_UI_FILL_KEY_MAX + 1u];
    uint32_t num_value;
    uint32_t min_value;
    uint32_t max_value;
    uint32_t size;
    uint32_t columns;
    const uint8_t *items_start;
    const uint8_t *items_end;
    uint8_t have_type;
    uint8_t have_title;
    uint8_t have_text;
    uint8_t have_label;
    uint8_t have_value;
    uint8_t have_num_value;
    uint8_t have_detail;
    uint8_t have_style;
    uint8_t have_action;
    uint8_t have_foreground;
    uint8_t have_background;
    uint8_t have_border;
    uint8_t have_vibrate;
    uint8_t have_checked;
    uint8_t have_active;
    uint8_t have_enabled;
    uint8_t have_min;
    uint8_t have_max;
    uint8_t have_size;
    uint8_t have_columns;
    uint8_t have_items;
    uint8_t vibrate;
    uint8_t checked;
    uint8_t active;
    uint8_t enabled;
    uint8_t checked_bound;
    uint8_t active_bound;
};

struct ui_item_fields {
    char label[UI_STR_LABEL_MAX];
    char value[UI_STR_VALUE_MAX];
    char detail[UI_STR_DETAIL_MAX];
    char action[16];
    char foreground[UI_STR_COLOR_MAX];
    char background[UI_STR_COLOR_MAX];
    char border[UI_STR_COLOR_MAX];
    char active_key[PPG_UI_FILL_KEY_MAX + 1u];
    uint8_t have_label;
    uint8_t have_value;
    uint8_t have_detail;
    uint8_t have_action;
    uint8_t have_foreground;
    uint8_t have_background;
    uint8_t have_border;
    uint8_t have_vibrate;
    uint8_t have_active;
    uint8_t have_enabled;
    uint8_t vibrate;
    uint8_t active;
    uint8_t enabled;
    uint8_t active_bound;
};

/* Parses a node object into fixed bounded fields; arrays are kept as slices
 * so callers can validate or render them after the node type is known. */
static int ui_parse_node_fields(struct ui_jp *j, struct ui_node_fields *f)
{
    char key[UI_STR_KEY_MAX];
    int first = 1;
    int more;
    ui_zero_bytes(f, sizeof(*f));
    ui_jp_ws(j);
    if (!ui_jp_eat(j, '{')) return 0;
    while ((more = ui_jp_obj_next(j, &first)) > 0) {
        if (!ui_jp_key(j, key, sizeof(key))) return 0;
        if (ppg_streq(key, "type")) {
            if (!ui_jp_string(j, f->type, sizeof(f->type))) return 0;
            f->have_type = 1u;
        } else if (ppg_streq(key, "title")) {
            if (!ui_jp_string(j, f->title, sizeof(f->title))) return 0;
            f->have_title = 1u;
        } else if (ppg_streq(key, "text")) {
            if (!ui_jp_string(j, f->text, sizeof(f->text))) return 0;
            f->have_text = 1u;
        } else if (ppg_streq(key, "label")) {
            if (!ui_jp_string(j, f->label, sizeof(f->label))) return 0;
            f->have_label = 1u;
        } else if (ppg_streq(key, "value")) {
            ui_jp_ws(j);
            if (j->p < j->end && *j->p == '"') {
                if (!ui_jp_string(j, f->value, sizeof(f->value))) return 0;
                f->have_value = 1u;
            } else {
                if (!ui_jp_u32(j, &f->num_value)) return 0;
                f->have_num_value = 1u;
            }
        } else if (ppg_streq(key, "detail")) {
            if (!ui_jp_string(j, f->detail, sizeof(f->detail))) return 0;
            f->have_detail = 1u;
        } else if (ppg_streq(key, "style")) {
            if (!ui_jp_string(j, f->style, sizeof(f->style))) return 0;
            f->have_style = 1u;
        } else if (ppg_streq(key, "action")) {
            if (!ui_jp_string(j, f->action, sizeof(f->action))) return 0;
            f->have_action = 1u;
        } else if (ppg_streq(key, "foreground")) {
            if (!ui_jp_string(j, f->foreground, sizeof(f->foreground))) return 0;
            f->have_foreground = 1u;
        } else if (ppg_streq(key, "background")) {
            if (!ui_jp_string(j, f->background, sizeof(f->background))) return 0;
            f->have_background = 1u;
        } else if (ppg_streq(key, "border")) {
            if (!ui_jp_string(j, f->border, sizeof(f->border))) return 0;
            f->have_border = 1u;
        } else if (ppg_streq(key, "vibrate")) {
            if (!ui_jp_bool(j, &f->vibrate)) return 0;
            f->have_vibrate = 1u;
        } else if (ppg_streq(key, "checked")) {
            ui_jp_ws(j);
            if (j->p < j->end && *j->p == '"') {
                if (!ui_jp_string(j, f->checked_key, sizeof(f->checked_key))) return 0;
                f->checked_bound = 1u;
            } else if (!ui_jp_bool(j, &f->checked)) {
                return 0;
            }
            f->have_checked = 1u;
        } else if (ppg_streq(key, "active")) {
            ui_jp_ws(j);
            if (j->p < j->end && *j->p == '"') {
                if (!ui_jp_string(j, f->active_key, sizeof(f->active_key))) return 0;
                f->active_bound = 1u;
            } else if (!ui_jp_bool(j, &f->active)) {
                return 0;
            }
            f->have_active = 1u;
        } else if (ppg_streq(key, "enabled")) {
            if (!ui_jp_bool(j, &f->enabled)) return 0;
            f->have_enabled = 1u;
        } else if (ppg_streq(key, "min")) {
            if (!ui_jp_u32(j, &f->min_value)) return 0;
            f->have_min = 1u;
        } else if (ppg_streq(key, "max")) {
            if (!ui_jp_u32(j, &f->max_value)) return 0;
            f->have_max = 1u;
        } else if (ppg_streq(key, "size")) {
            if (!ui_jp_u32(j, &f->size)) return 0;
            f->have_size = 1u;
        } else if (ppg_streq(key, "columns")) {
            if (!ui_jp_u32(j, &f->columns)) return 0;
            f->have_columns = 1u;
        } else if (ppg_streq(key, "items")) {
            struct ui_jp nj;
            ui_jp_ws(j);
            f->items_start = j->p;
            nj.p = j->p;
            nj.end = j->end;
            if (!ui_jp_skip_value(&nj, 1u)) return 0;
            f->items_end = nj.p;
            j->p = nj.p;
            f->have_items = 1u;
        } else {
            return 0;
        }
    }
    if (more < 0 || !f->have_type) return 0;
    return 1;
}

static int ui_parse_item_fields(struct ui_jp *j, struct ui_item_fields *f,
                                uint8_t allow_tile_fields)
{
    char key[UI_STR_KEY_MAX];
    int first = 1;
    int more;
    ui_zero_bytes(f, sizeof(*f));
    ui_jp_ws(j);
    if (!ui_jp_eat(j, '{')) return 0;
    while ((more = ui_jp_obj_next(j, &first)) > 0) {
        if (!ui_jp_key(j, key, sizeof(key))) return 0;
        if (ppg_streq(key, "label")) {
            if (!ui_jp_string(j, f->label, sizeof(f->label))) return 0;
            f->have_label = 1u;
        } else if (ppg_streq(key, "value")) {
            if (!ui_jp_string(j, f->value, sizeof(f->value))) return 0;
            f->have_value = 1u;
        } else if (ppg_streq(key, "detail")) {
            if (!ui_jp_string(j, f->detail, sizeof(f->detail))) return 0;
            f->have_detail = 1u;
        } else if (ppg_streq(key, "action")) {
            if (!ui_jp_string(j, f->action, sizeof(f->action))) return 0;
            f->have_action = 1u;
        } else if (ppg_streq(key, "foreground")) {
            if (!ui_jp_string(j, f->foreground, sizeof(f->foreground))) return 0;
            f->have_foreground = 1u;
        } else if (ppg_streq(key, "background")) {
            if (!ui_jp_string(j, f->background, sizeof(f->background))) return 0;
            f->have_background = 1u;
        } else if (ppg_streq(key, "border")) {
            if (!ui_jp_string(j, f->border, sizeof(f->border))) return 0;
            f->have_border = 1u;
        } else if (ppg_streq(key, "vibrate")) {
            if (!ui_jp_bool(j, &f->vibrate)) return 0;
            f->have_vibrate = 1u;
        } else if (allow_tile_fields && ppg_streq(key, "active")) {
            ui_jp_ws(j);
            if (j->p < j->end && *j->p == '"') {
                if (!ui_jp_string(j, f->active_key, sizeof(f->active_key))) return 0;
                f->active_bound = 1u;
            } else if (!ui_jp_bool(j, &f->active)) {
                return 0;
            }
            f->have_active = 1u;
        } else if (allow_tile_fields && ppg_streq(key, "enabled")) {
            if (!ui_jp_bool(j, &f->enabled)) return 0;
            f->have_enabled = 1u;
        } else {
            return 0;
        }
    }
    return more >= 0;
}

static int ui_action_parse_target(const char *text, uint8_t *kind,
                                  uint8_t *page, uint32_t *emit_id,
                                  uint8_t *max_target)
{
    if (!ui_action_parse(text, kind, page, emit_id)) return 0;
    if (*kind == PPG_UI_ACTION_PAGE && (uint8_t)(*page + 1u) > *max_target)
        *max_target = (uint8_t)(*page + 1u);
    return 1;
}

static int ui_validate_tile_item(const struct ui_item_fields *f,
                                 uint8_t *max_target)
{
    uint8_t kind = PPG_UI_ACTION_BACK;
    uint8_t page = 0u;
    uint32_t emit_id = 0u;
    if (!f->have_label || f->label[0] == '\0' || !f->have_action ||
        f->action[0] == '\0') return 0;
    if ((f->have_foreground && !ui_color_spec_valid(f->foreground)) ||
        (f->have_background && !ui_color_spec_valid(f->background)) ||
        (f->have_border && !ui_color_spec_valid(f->border))) return 0;
    if (f->have_active && f->active_bound &&
        !ui_fill_placeholder_key(f->active_key, 0, 0u)) return 0;
    if (!ui_action_parse_target(f->action, &kind, &page, &emit_id, max_target))
        return 0;
    (void)kind;
    (void)page;
    (void)emit_id;
    return 1;
}

static int ui_validate_list_item(const struct ui_item_fields *f,
                                 uint8_t *max_target)
{
    uint8_t kind = PPG_UI_ACTION_BACK;
    uint8_t page = 0u;
    uint32_t emit_id = 0u;
    if (!f->have_label || f->label[0] == '\0') return 0;
    if ((f->have_foreground && !ui_color_spec_valid(f->foreground)) ||
        (f->have_background && !ui_color_spec_valid(f->background)) ||
        (f->have_border && !ui_color_spec_valid(f->border))) return 0;
    if (f->have_action) {
        if (f->have_value || f->action[0] == '\0') return 0;
        if (!ui_action_parse_target(f->action, &kind, &page, &emit_id,
                                    max_target))
            return 0;
    } else {
        if (!f->have_value || f->have_detail || f->have_vibrate) return 0;
    }
    (void)kind;
    (void)page;
    (void)emit_id;
    return 1;
}

static int ui_validate_item_array(const uint8_t *start, const uint8_t *end,
                                  uint8_t tile_items, uint32_t *out_count,
                                  uint8_t *max_target)
{
    struct ui_jp j;
    int first = 1;
    int more;
    uint32_t count = 0u;
    if (!start || !end) return 0;
    j.p = start;
    j.end = end;
    ui_jp_ws(&j);
    if (!ui_jp_eat(&j, '[')) return 0;
    while ((more = ui_jp_arr_next(&j, &first)) > 0) {
        struct ui_item_fields item;
        count++;
        if (count > 12u) return 0;
        if (!ui_parse_item_fields(&j, &item, tile_items)) return 0;
        if (tile_items) {
            if (!ui_validate_tile_item(&item, max_target)) return 0;
        } else if (!ui_validate_list_item(&item, max_target)) {
            return 0;
        }
    }
    if (more < 0) return 0;
    ui_jp_ws(&j);
    if (j.p != end || count == 0u) return 0;
    *out_count = count;
    return 1;
}

static int ui_add_nodes(uint32_t *total_nodes, uint32_t expanded)
{
    if (expanded == 0u || *total_nodes + expanded > PPG_UI_MAX_TOTAL_NODES)
        return 0;
    *total_nodes += expanded;
    return 1;
}

/* Validates one node object and charges its expanded native node count. */
static int ui_validate_node(struct ui_jp *j, uint32_t *total_nodes,
                            uint8_t *max_target)
{
    struct ui_node_fields f;
    uint32_t expanded = 1u;
    uint8_t action_kind = PPG_UI_ACTION_BACK;
    uint8_t action_page = 0u;
    uint32_t action_emit_id = 0u;
    uint8_t kind = PPG_UI_ACTION_BACK;
    uint8_t page = 0u;
    uint32_t emit_id = 0u;
    uint32_t min_value;
    uint32_t max_value;
    uint32_t item_count = 0u;
    uint32_t columns;
    uint32_t size;
    uint32_t parsed_style = 0u;

    if (!ui_parse_node_fields(j, &f)) return 0;
    if ((f.have_foreground && !ui_color_spec_valid(f.foreground)) ||
        (f.have_background && !ui_color_spec_valid(f.background)) ||
        (f.have_border && !ui_color_spec_valid(f.border))) return 0;
    if (ui_jp_text_is(f.type, "text")) {
        if (!f.have_text || f.text[0] == '\0' || f.have_title ||
            f.have_label || f.have_value || f.have_num_value ||
            f.have_detail || f.have_action || f.have_vibrate ||
            f.have_checked || f.have_active || f.have_enabled ||
            f.have_min || f.have_max || f.have_size || f.have_columns ||
            f.have_items) return 0;
        if (!ui_style_parse(f.style, &parsed_style)) return 0;
        (void)parsed_style;
        expanded = 1u;
    } else if (ui_jp_text_is(f.type, "status")) {
        if (!f.have_label || f.label[0] == '\0' || !f.have_value ||
            f.have_title || f.have_text || f.have_num_value ||
            f.have_detail || f.have_style || f.have_action ||
            f.have_vibrate || f.have_checked || f.have_active ||
            f.have_enabled || f.have_min || f.have_max ||
            f.have_size || f.have_columns || f.have_items) return 0;
        expanded = 1u;
    } else if (ui_jp_text_is(f.type, "action")) {
        if (!f.have_label || f.label[0] == '\0' || !f.have_action ||
            f.action[0] == '\0' || f.have_title ||
            f.have_text || f.have_value || f.have_num_value ||
            f.have_style || f.have_checked || f.have_active ||
            f.have_enabled || f.have_min || f.have_max ||
            f.have_size || f.have_columns || f.have_items) return 0;
        if (!ui_action_parse_target(f.action, &action_kind, &action_page,
                                    &action_emit_id, max_target)) return 0;
        (void)action_kind;
        (void)action_page;
        (void)action_emit_id;
        expanded = 1u;
    } else if (ui_jp_text_is(f.type, "progress")) {
        uint8_t value_bound = 0u;
        if (f.have_title || f.have_text || f.have_style || f.have_action ||
            f.have_vibrate || f.have_checked || f.have_active ||
            f.have_enabled || f.have_size || f.have_columns ||
            f.have_items || (!f.have_num_value && !f.have_value)) return 0;
        if (f.have_value) {
            if (f.have_num_value || !ui_fill_placeholder_key(f.value, 0, 0u))
                return 0;
            value_bound = 1u;
        }
        if (f.have_label && f.label[0] == '\0') return 0;
        min_value = f.have_min ? f.min_value : 0u;
        max_value = f.have_max ? f.max_value : 100u;
        if (min_value > 1000000u || max_value > 1000000u) return 0;
        if (min_value >= max_value) return 0;
        if (!value_bound && (f.num_value > 1000000u ||
            f.num_value < min_value || f.num_value > max_value)) return 0;
        expanded = 1u + (f.have_label ? 1u : 0u) +
                   ((f.have_detail && f.detail[0] != '\0') ? 1u : 0u);
    } else if (ui_jp_text_is(f.type, "switch")) {
        if (!f.have_label || f.label[0] == '\0' || !f.have_action ||
            f.action[0] == '\0' || f.have_title ||
            f.have_text || f.have_value || f.have_num_value ||
            f.have_style || f.have_active || f.have_enabled ||
            f.have_min || f.have_max || f.have_size ||
            f.have_columns || f.have_items) return 0;
        if (f.have_checked && f.checked_bound &&
            !ui_fill_placeholder_key(f.checked_key, 0, 0u)) return 0;
        if (!ui_action_parse_target(f.action, &action_kind, &action_page,
                                    &action_emit_id, max_target)) return 0;
        (void)action_kind;
        (void)action_page;
        (void)action_emit_id;
        expanded = 1u;
    } else if (ui_jp_text_is(f.type, "list")) {
        if (f.have_text || f.have_label || f.have_value ||
            f.have_num_value || f.have_detail || f.have_style ||
            f.have_action || f.have_vibrate || f.have_checked ||
            f.have_active || f.have_enabled || f.have_min ||
            f.have_max || f.have_size || f.have_columns ||
            !f.have_items) return 0;
        if (f.have_title && f.title[0] == '\0') return 0;
        if (!ui_validate_item_array(f.items_start, f.items_end, 0u,
                                    &item_count, max_target)) return 0;
        expanded = 1u + item_count;
    } else if (ui_jp_text_is(f.type, "tile")) {
        if (!f.have_label || f.label[0] == '\0' || f.have_title ||
            f.have_text || f.have_value || f.have_num_value ||
            f.have_style || !f.have_action || f.action[0] == '\0' ||
            f.have_checked || f.have_min || f.have_max ||
            f.have_columns || f.have_items) return 0;
        if (f.have_detail && f.detail[0] == '\0') {
            /* An empty detail is allowed and renders no secondary text. */
        }
        if (f.have_active && f.active_bound &&
            !ui_fill_placeholder_key(f.active_key, 0, 0u)) return 0;
        size = f.have_size ? f.size : 104u;
        if (size < 48u || size > 120u) return 0;
        if (!ui_action_parse_target(f.action, &action_kind, &action_page,
                                    &action_emit_id, max_target)) return 0;
        (void)action_kind;
        (void)action_page;
        (void)action_emit_id;
        expanded = 1u;
    } else if (ui_jp_text_is(f.type, "tiles")) {
        if (f.have_title || f.have_text || f.have_label || f.have_value ||
            f.have_num_value || f.have_detail || f.have_style ||
            f.have_action || f.have_vibrate || f.have_checked ||
            f.have_active || f.have_enabled || f.have_min ||
            f.have_max || !f.have_items) return 0;
        columns = f.have_columns ? f.columns : 3u;
        size = f.have_size ? f.size : 104u;
        if (columns < 1u || columns > 4u || size < 48u || size > 120u)
            return 0;
        if (!ui_validate_item_array(f.items_start, f.items_end, 1u,
                                    &item_count, max_target)) return 0;
        expanded = ((item_count + columns - 1u) / columns) + item_count;
    } else {
        return 0;
    }
    (void)kind;
    (void)page;
    (void)emit_id;
    return ui_add_nodes(total_nodes, expanded);
}

static int ui_validate_nodes(struct ui_jp *j, uint32_t *total_nodes,
                             uint8_t *max_target, uint8_t allow_empty)
{
    int first = 1;
    int more;
    uint32_t count = 0u;
    ui_jp_ws(j);
    if (!ui_jp_eat(j, '[')) return 0;
    while ((more = ui_jp_arr_next(j, &first)) > 0) {
        count++;
        if (!ui_validate_node(j, total_nodes, max_target)) return 0;
    }
    if (more < 0) return 0;
    if (!allow_empty && count == 0u) return 0;
    return 1;
}

static int ui_validate_page(struct ui_jp *j, uint32_t *total_nodes,
                            uint8_t *max_target)
{
    char key[UI_STR_KEY_MAX];
    char title[UI_STR_TITLE_MAX];
    uint8_t have_title = 0u, have_nodes = 0u;
    int first = 1;
    int more;
    ui_jp_ws(j);
    if (!ui_jp_eat(j, '{')) return 0;
    while ((more = ui_jp_obj_next(j, &first)) > 0) {
        if (!ui_jp_key(j, key, sizeof(key))) return 0;
        if (ppg_streq(key, "title")) {
            if (!ui_jp_string(j, title, sizeof(title)) || title[0] == '\0') return 0;
            have_title = 1u;
        } else if (ppg_streq(key, "nodes")) {
            if (!ui_validate_nodes(j, total_nodes, max_target, 0u)) return 0;
            have_nodes = 1u;
        } else {
            return 0;
        }
    }
    if (more < 0 || !have_title || !have_nodes) return 0;
    return 1;
}

int ppg_ui_validate_document(const uint8_t *doc, uint32_t len,
                             uint32_t expected_id, uint8_t *out_persist,
                             uint8_t *out_pages)
{
    struct ui_jp j;
    char key[UI_STR_KEY_MAX];
    char title[UI_STR_TITLE_MAX];
    uint32_t id = 0u, version = 0u;
    uint8_t persist = 1u;
    uint8_t have_id = 0u, have_version = 0u, have_title = 0u;
    uint8_t have_pages = 0u, have_nodes = 0u;
    uint8_t max_target = 0u;
    uint32_t page_count = 0u;
    uint32_t total_nodes = 0u;
    int first = 1;
    int more;

    if (!doc || len == 0u) return 0;
    j.p = doc;
    j.end = doc + len;
    ui_jp_ws(&j);
    if (!ui_jp_eat(&j, '{')) return 0;
    while ((more = ui_jp_obj_next(&j, &first)) > 0) {
        if (!ui_jp_key(&j, key, sizeof(key))) return 0;
        if (ppg_streq(key, "version")) {
            if (!ui_jp_u32(&j, &version)) return 0;
            have_version = 1u;
        } else if (ppg_streq(key, "id")) {
            if (!ui_jp_u32(&j, &id) || id == 0u || id > 255u) return 0;
            have_id = 1u;
        } else if (ppg_streq(key, "title")) {
            if (!ui_jp_string(&j, title, sizeof(title)) || title[0] == '\0') return 0;
            have_title = 1u;
        } else if (ppg_streq(key, "persist")) {
            if (!ui_jp_bool(&j, &persist)) return 0;
        } else if (ppg_streq(key, "pages")) {
            int pfirst = 1;
            int pmore;
            uint32_t count = 0u;
            ui_jp_ws(&j);
            if (!ui_jp_eat(&j, '[')) return 0;
            while ((pmore = ui_jp_arr_next(&j, &pfirst)) > 0) {
                count++;
                if (count > PPG_UI_MAX_PAGES) return 0;
                if (!ui_validate_page(&j, &total_nodes, &max_target)) return 0;
            }
            if (pmore < 0 || count == 0u) return 0;
            page_count = count;
            have_pages = 1u;
        } else if (ppg_streq(key, "nodes")) {
            if (!ui_validate_nodes(&j, &total_nodes, &max_target, 0u)) return 0;
            have_nodes = 1u;
        } else {
            return 0;
        }
    }
    if (more < 0) return 0;
    ui_jp_ws(&j);
    if (j.p != j.end) return 0;
    if (!have_version || version != 1u || !have_id || id != expected_id) return 0;
    (void)have_title;
    if (have_nodes && have_pages) return 0;
    if (have_nodes) page_count = 1u;
    if (page_count == 0u || total_nodes == 0u) return 0;
    if (max_target > page_count) return 0;
    if (out_persist) *out_persist = persist;
    if (out_pages) *out_pages = (uint8_t)page_count;
    return 1;
}

int ppg_ui_validate_fill(const uint8_t *doc, uint32_t len)
{
    struct ui_jp j;
    char key[UI_STR_KEY_MAX];
    char value[PPG_UI_FILL_VALUE_MAX + 1];
    int first = 1;
    int more;
    if (!doc || len == 0u || len > PPG_UI_FILL_MAX) return 0;
    j.p = doc;
    j.end = doc + len;
    ui_jp_ws(&j);
    if (!ui_jp_eat(&j, '{')) return 0;
    while ((more = ui_jp_obj_next(&j, &first)) > 0) {
        uint32_t n;
        ui_jp_ws(&j);
        if (!ui_jp_key(&j, key, sizeof(key)) || !ui_fill_key_valid(key)) return 0;
        ui_jp_ws(&j);
        if (j.p >= j.end) return 0;
        if (*j.p == '"') {
            if (!ui_jp_string(&j, value, sizeof(value))) return 0;
            for (n = 0u; n < PPG_UI_FILL_MAX; n++) {
                if (value[n] == '\0') break;
            }
            if (n >= sizeof(value)) return 0;
        } else if (*j.p == 't' || *j.p == 'f') {
            uint8_t b = 0u;
            if (!ui_jp_bool(&j, &b)) return 0;
            (void)b;
        } else {
            uint32_t u = 0u;
            if (!ui_jp_u32(&j, &u)) return 0;
            (void)u;
        }
    }
    if (more < 0) return 0;
    ui_jp_ws(&j);
    return j.p == j.end;
}

struct ui_render_ctx {
    const struct canopus_context_v1 *ctx;
    struct canopus_ui_tree_v1 *tree;
    const uint8_t *fill;
    uint32_t fill_len;
    uint8_t template_id;
    const struct ppg_ui_state_entry *state;
    uint8_t state_count;
    struct ppg_ui_action_meta *actions;
    uint32_t key_base;
    uint8_t node_seq;
};

static int ui_state_lookup(const struct ui_render_ctx *r, const char *key,
                           uint8_t *out)
{
    uint8_t i;
    if (!r->state || !key || key[0] == '\0') return 0;
    for (i = 0u; i < r->state_count && i < PPG_UI_STATE_MAX; i++) {
        if (!r->state[i].used || r->state[i].id != r->template_id) continue;
        if (ppg_streq(r->state[i].key, key)) {
            if (out) *out = r->state[i].value ? 1u : 0u;
            return 1;
        }
    }
    return 0;
}

static uint8_t ui_resolve_state_bool(const struct ui_render_ctx *r,
                                     uint8_t bound, const char *key,
                                     uint8_t literal)
{
    uint8_t value = 0u, kind = 0u, b = 0u;
    if (bound && key && key[0] != '\0') {
        if (ui_state_lookup(r, key, &value)) return value;
        if (ui_fill_lookup_ex(r->fill, r->fill_len, key, &kind, &b, 0, 0, 0u) &&
            kind == 2u)
            return b ? 1u : 0u;
        return 0u;
    }
    return literal ? 1u : 0u;
}

static uint32_t ui_resolve_progress(const struct ui_render_ctx *r,
                                    uint8_t bound, const char *key,
                                    uint32_t literal, uint32_t minimum,
                                    uint32_t maximum)
{
    uint8_t kind = 0u;
    uint32_t u = 0u;
    if (bound && key && key[0] != '\0') {
        if (ui_fill_lookup_ex(r->fill, r->fill_len, key, &kind, 0, &u, 0, 0u) &&
            kind == 3u) {
            if (u < minimum) return minimum;
            if (u > maximum) return maximum;
            return u;
        }
        return minimum;
    }
    return literal;
}

static int ui_resolve_color(const struct ui_render_ctx *r, const char *spec,
                            uint32_t *out_rgb)
{
    char key[PPG_UI_FILL_KEY_MAX + 1u];
    char val[PPG_UI_FILL_VALUE_MAX + 1u];
    uint8_t kind = 0u;
    if (!spec || spec[0] == '\0') return 0;
    if (ui_parse_hex_color(spec, out_rgb)) return 1;
    if (!ui_fill_placeholder_key(spec, key, sizeof(key))) return 0;
    if (!r->fill ||
        !ui_fill_lookup_ex(r->fill, r->fill_len, key, &kind, 0, 0,
                           val, sizeof(val)) ||
        kind != 1u)
        return 0;
    return ui_parse_hex_color(val, out_rgb);
}

static int ui_collect_colors(const struct ui_render_ctx *r,
                             const char *foreground, const char *background,
                             const char *border,
                             struct canopus_ui_visual_v1 *visual,
                             uint8_t *out_has_border)
{
    uint32_t rgb;
    int any = 0;
    *visual = (struct canopus_ui_visual_v1)CANOPUS_UI_VISUAL_DEFAULT;
    if (out_has_border) *out_has_border = 0u;
    if (ui_resolve_color(r, foreground, &rgb)) {
        visual->flags |= CANOPUS_UI_VISUAL_FLAG_FOREGROUND_RGB;
        visual->foreground_rgb = rgb;
        any = 1;
    }
    if (ui_resolve_color(r, background, &rgb)) {
        visual->flags |= CANOPUS_UI_VISUAL_FLAG_BACKGROUND_RGB;
        visual->background_rgb = rgb;
        any = 1;
    }
    if (ui_resolve_color(r, border, &rgb)) {
        visual->flags |= CANOPUS_UI_VISUAL_FLAG_BORDER_RGB;
        visual->border_rgb = rgb;
        if (out_has_border) *out_has_border = 1u;
        any = 1;
    }
    return any;
}

static int32_t ui_apply_node_colors(const struct ui_render_ctx *r,
                                    uint32_t key,
                                    const struct canopus_ui_style_v1 *base_style,
                                    const char *foreground,
                                    const char *background,
                                    const char *border)
{
    struct canopus_ui_style_v1 style = base_style
        ? *base_style
        : (struct canopus_ui_style_v1)CANOPUS_UI_STYLE_DEFAULT;
    struct canopus_ui_visual_v1 visual;
    uint8_t has_border = 0u;
    int32_t rc;
    if (!ui_collect_colors(r, foreground, background, border, &visual,
                           &has_border))
        return CANOPUS_UI_OK;
    if (has_border) style.border_width = 2;
    rc = r->ctx->ui->node_set_style(r->tree, key, &style);
    if (rc != CANOPUS_UI_OK) return rc;
    return r->ctx->ui->node_set_visual(r->tree, key, &visual);
}

static int ui_alloc_node(struct ui_render_ctx *r, uint32_t *out_key)
{
    if (r->node_seq >= PPG_UI_MAX_TOTAL_NODES) return 0;
    *out_key = r->key_base + (uint32_t)r->node_seq;
    r->node_seq++;
    return 1;
}

static int ui_record_action(struct ui_render_ctx *r, uint8_t slot,
                            const char *action_text, uint8_t vibrate,
                            uint8_t state_kind, const char *state_key)
{
    uint8_t kind = PPG_UI_ACTION_BACK;
    uint8_t page = 0u;
    uint32_t emit_id = 0u;
    uint8_t ignored_target = 0u;
    if (!ui_action_parse_target(action_text, &kind, &page, &emit_id,
                                &ignored_target)) return 0;
    r->actions[slot].kind = kind;
    r->actions[slot].page = page;
    r->actions[slot].vibrate = vibrate ? 1u : 0u;
    r->actions[slot].state_kind = state_kind;
    ppg_copy_string(r->actions[slot].state_key,
                    sizeof(r->actions[slot].state_key),
                    (state_kind != 0u && state_key) ? state_key : "");
    r->actions[slot].emit_id = emit_id;
    return 1;
}

static int32_t ui_render_tile_item(struct ui_render_ctx *r,
                                   const struct ui_item_fields *item,
                                   uint32_t size)
{
    struct canopus_ui_action_row_props_v1 props;
    struct canopus_ui_style_v1 style = CANOPUS_UI_STYLE_DEFAULT;
    struct canopus_ui_layout_v1 layout = CANOPUS_UI_LAYOUT_DEFAULT;
    char label_exp[UI_STR_TEXT_MAX];
    char detail_exp[UI_STR_DETAIL_MAX];
    uint32_t key;
    uint8_t slot = r->node_seq;
    uint8_t enabled = item->have_enabled ? item->enabled : 1u;
    uint8_t active_bound = item->have_active && item->active_bound &&
                           ui_fill_placeholder_key(item->active_key, 0, 0u);
    uint8_t active = ui_resolve_state_bool(r, active_bound, item->active_key,
                                           item->active);
    int32_t rc;
    if (!ui_alloc_node(r, &key)) return CANOPUS_UI_ERR_ARGUMENT;
    if (!ui_record_action(r, slot, item->action, item->vibrate,
                          active_bound ? PPG_UI_STATE_TILE : PPG_UI_STATE_NONE,
                          item->active_key))
        return CANOPUS_UI_ERR_ARGUMENT;
    ui_expand_text(item->label, ppg_strlen(item->label), label_exp,
                   sizeof(label_exp), r->fill, r->fill_len);
    ui_expand_text(item->detail, ppg_strlen(item->detail), detail_exp,
                   sizeof(detail_exp), r->fill, r->fill_len);
    if (label_exp[0] == '\0') return CANOPUS_UI_ERR_ARGUMENT;
    props.struct_size = sizeof(props);
    props.label = label_exp;
    props.label_len = ppg_strlen(label_exp);
    props.detail = detail_exp;
    props.detail_len = ppg_strlen(detail_exp);
    props.event_id = key;
    props.enabled = enabled ? 1u : 0u;
    rc = r->ctx->ui->action_row(r->tree, key, &props);
    if (rc != CANOPUS_UI_OK) return rc;
    style.variant = CANOPUS_UI_VARIANT_PLAIN;
    style.background = active ? CANOPUS_UI_COLOR_ACCENT
                              : CANOPUS_UI_COLOR_SURFACE_ALT;
    style.foreground = enabled ? CANOPUS_UI_COLOR_TEXT_PRIMARY
                               : CANOPUS_UI_COLOR_DISABLED;
    style.corner_radius = 16;
    {
        struct canopus_ui_visual_v1 visual;
        uint8_t has_border = 0u;
        int any = ui_collect_colors(r, item->foreground, item->background,
                                    item->border, &visual, &has_border);
        if (has_border) style.border_width = 2;
        rc = r->ctx->ui->node_set_style(r->tree, key, &style);
        if (rc != CANOPUS_UI_OK) return rc;
        if (any) {
            rc = r->ctx->ui->node_set_visual(r->tree, key, &visual);
            if (rc != CANOPUS_UI_OK) return rc;
        }
    }
    layout.width = (int16_t)size;
    layout.height = (int16_t)size;
    return r->ctx->ui->node_set_layout(r->tree, key, &layout);
}

static int32_t ui_render_list_item(struct ui_render_ctx *r,
                                   const struct ui_item_fields *item)
{
    char label_exp[UI_STR_TEXT_MAX];
    char detail_exp[UI_STR_DETAIL_MAX];
    uint32_t key;
    uint8_t slot = r->node_seq;
    int32_t rc;
    if (!ui_alloc_node(r, &key)) return CANOPUS_UI_ERR_ARGUMENT;
    ui_expand_text(item->label, ppg_strlen(item->label), label_exp,
                   sizeof(label_exp), r->fill, r->fill_len);
    ui_expand_text(item->have_value ? item->value : item->detail,
                   ppg_strlen(item->have_value ? item->value : item->detail),
                   detail_exp, sizeof(detail_exp), r->fill, r->fill_len);
    if (label_exp[0] == '\0') return CANOPUS_UI_ERR_ARGUMENT;
    if (item->have_action) {
        struct canopus_ui_action_row_props_v1 props;
        if (!ui_record_action(r, slot, item->action, item->vibrate,
                              PPG_UI_STATE_NONE, ""))
            return CANOPUS_UI_ERR_ARGUMENT;
        props.struct_size = sizeof(props);
        props.label = label_exp;
        props.label_len = ppg_strlen(label_exp);
        props.detail = detail_exp;
        props.detail_len = ppg_strlen(detail_exp);
        props.event_id = key;
        props.enabled = 1u;
        rc = r->ctx->ui->action_row(r->tree, key, &props);
    } else {
        struct canopus_ui_status_row_props_v1 props;
        props.struct_size = sizeof(props);
        props.label = label_exp;
        props.label_len = ppg_strlen(label_exp);
        props.value = detail_exp;
        props.value_len = ppg_strlen(detail_exp);
        rc = r->ctx->ui->status_row(r->tree, key, &props);
    }
    if (rc == CANOPUS_UI_OK)
        rc = ui_apply_node_colors(r, key, 0, item->foreground,
                                  item->background, item->border);
    return rc;
}

static int ui_count_items(const uint8_t *start, const uint8_t *end,
                          uint32_t *out_count)
{
    struct ui_jp j;
    int first = 1;
    int more;
    uint32_t count = 0u;
    if (!start || !end) return 0;
    j.p = start;
    j.end = end;
    ui_jp_ws(&j);
    if (!ui_jp_eat(&j, '[')) return 0;
    while ((more = ui_jp_arr_next(&j, &first)) > 0) {
        if (!ui_jp_skip_value(&j, 1u)) return 0;
        count++;
    }
    if (more < 0) return 0;
    *out_count = count;
    return 1;
}

static int32_t ui_render_node(struct ui_render_ctx *r, struct ui_jp *j)
{
    const struct canopus_context_v1 *ctx = r->ctx;
    struct canopus_ui_tree_v1 *tree = r->tree;
    struct ui_node_fields f;
    char text_exp[UI_STR_TEXT_MAX];
    char label_exp[UI_STR_TEXT_MAX];
    char detail_exp[UI_STR_DETAIL_MAX];
    char title_exp[UI_STR_TITLE_MAX];
    uint32_t key;
    int32_t rc;
    if (!ui_parse_node_fields(j, &f)) return CANOPUS_UI_ERR_ARGUMENT;

    if (ui_jp_text_is(f.type, "text")) {
        struct canopus_ui_text_props_v1 props;
        uint32_t text_style = CANOPUS_UI_TEXT_BODY;
        if (!f.have_text || f.text[0] == '\0' ||
            !ui_style_parse(f.style, &text_style))
            return CANOPUS_UI_ERR_ARGUMENT;
        if (!ui_alloc_node(r, &key)) return CANOPUS_UI_ERR_ARGUMENT;
        ui_expand_text(f.text, ppg_strlen(f.text), text_exp, sizeof(text_exp),
                       r->fill, r->fill_len);
        if (text_exp[0] == '\0') return CANOPUS_UI_ERR_ARGUMENT;
        props.struct_size = sizeof(props);
        props.text = text_exp;
        props.text_len = ppg_strlen(text_exp);
        props.style = text_style;
        rc = ctx->ui->text(tree, key, &props);
        if (rc == CANOPUS_UI_OK) {
            struct canopus_ui_style_v1 base =
                (struct canopus_ui_style_v1)CANOPUS_UI_STYLE_DEFAULT;
            base.text_style = text_style;
            rc = ui_apply_node_colors(r, key, &base, f.foreground,
                                      f.background, f.border);
        }
        return rc;
    }
    if (ui_jp_text_is(f.type, "status")) {
        struct canopus_ui_status_row_props_v1 props;
        if (!f.have_label || f.label[0] == '\0' || !f.have_value)
            return CANOPUS_UI_ERR_ARGUMENT;
        if (!ui_alloc_node(r, &key)) return CANOPUS_UI_ERR_ARGUMENT;
        ui_expand_text(f.label, ppg_strlen(f.label), label_exp,
                       sizeof(label_exp), r->fill, r->fill_len);
        ui_expand_text(f.value, ppg_strlen(f.value), detail_exp,
                       sizeof(detail_exp), r->fill, r->fill_len);
        if (label_exp[0] == '\0') return CANOPUS_UI_ERR_ARGUMENT;
        props.struct_size = sizeof(props);
        props.label = label_exp;
        props.label_len = ppg_strlen(label_exp);
        props.value = detail_exp;
        props.value_len = ppg_strlen(detail_exp);
        rc = ctx->ui->status_row(tree, key, &props);
        if (rc == CANOPUS_UI_OK)
            rc = ui_apply_node_colors(r, key, 0, f.foreground, f.background,
                                      f.border);
        return rc;
    }
    if (ui_jp_text_is(f.type, "action")) {
        struct canopus_ui_action_row_props_v1 props;
        uint8_t slot = r->node_seq;
        if (!f.have_label || f.label[0] == '\0')
            return CANOPUS_UI_ERR_ARGUMENT;
        if (!ui_alloc_node(r, &key)) return CANOPUS_UI_ERR_ARGUMENT;
        if (!ui_record_action(r, slot, f.action, f.vibrate,
                              PPG_UI_STATE_NONE, ""))
            return CANOPUS_UI_ERR_ARGUMENT;
        ui_expand_text(f.label, ppg_strlen(f.label), label_exp,
                       sizeof(label_exp), r->fill, r->fill_len);
        ui_expand_text(f.detail, ppg_strlen(f.detail), detail_exp,
                       sizeof(detail_exp), r->fill, r->fill_len);
        if (label_exp[0] == '\0') return CANOPUS_UI_ERR_ARGUMENT;
        props.struct_size = sizeof(props);
        props.label = label_exp;
        props.label_len = ppg_strlen(label_exp);
        props.detail = detail_exp;
        props.detail_len = ppg_strlen(detail_exp);
        props.event_id = key;
        props.enabled = 1u;
        rc = ctx->ui->action_row(tree, key, &props);
        if (rc == CANOPUS_UI_OK)
            rc = ui_apply_node_colors(r, key, 0, f.foreground, f.background,
                                      f.border);
        return rc;
    }
    if (ui_jp_text_is(f.type, "progress")) {
        struct canopus_ui_component_props_v1 props;
        uint32_t min_value = f.have_min ? f.min_value : 0u;
        uint32_t max_value = f.have_max ? f.max_value : 100u;
        uint32_t progress_value;
        uint8_t value_bound = 0u;
        if (f.have_value) {
            if (!ui_fill_placeholder_key(f.value, 0, 0u))
                return CANOPUS_UI_ERR_ARGUMENT;
            value_bound = 1u;
        } else if (!f.have_num_value) {
            return CANOPUS_UI_ERR_ARGUMENT;
        }
        progress_value = ui_resolve_progress(r, value_bound, f.value,
                                             f.num_value, min_value, max_value);
        if (f.have_label) {
            struct canopus_ui_text_props_v1 text;
            if (!ui_alloc_node(r, &key)) return CANOPUS_UI_ERR_ARGUMENT;
            ui_expand_text(f.label, ppg_strlen(f.label), label_exp,
                           sizeof(label_exp), r->fill, r->fill_len);
            if (label_exp[0] == '\0') return CANOPUS_UI_ERR_ARGUMENT;
            text.struct_size = sizeof(text);
            text.text = label_exp;
            text.text_len = ppg_strlen(label_exp);
            text.style = CANOPUS_UI_TEXT_BODY;
            rc = ctx->ui->text(tree, key, &text);
            if (rc != CANOPUS_UI_OK) return rc;
        }
        if (f.have_detail && f.detail[0] != '\0') {
            struct canopus_ui_text_props_v1 text;
            if (!ui_alloc_node(r, &key)) return CANOPUS_UI_ERR_ARGUMENT;
            ui_expand_text(f.detail, ppg_strlen(f.detail), detail_exp,
                           sizeof(detail_exp), r->fill, r->fill_len);
            text.struct_size = sizeof(text);
            text.text = detail_exp;
            text.text_len = ppg_strlen(detail_exp);
            text.style = CANOPUS_UI_TEXT_DESCRIPTION;
            rc = ctx->ui->text(tree, key, &text);
            if (rc != CANOPUS_UI_OK) return rc;
        }
        if (!ui_alloc_node(r, &key)) return CANOPUS_UI_ERR_ARGUMENT;
        ui_zero_bytes(&props, sizeof(props));
        props.struct_size = sizeof(props);
        props.primary = "";
        props.primary_len = 0u;
        props.secondary = "";
        props.secondary_len = 0u;
        props.flags = CANOPUS_UI_NODE_FLAG_VISIBLE;
        props.value = (int32_t)progress_value;
        props.minimum = (int32_t)min_value;
        props.maximum = (int32_t)max_value;
        rc = ctx->ui->component(tree, key, CANOPUS_UI_NODE_PROGRESS, &props);
        if (rc == CANOPUS_UI_OK)
            rc = ui_apply_node_colors(r, key, 0, f.foreground, f.background,
                                      f.border);
        return rc;
    }
    if (ui_jp_text_is(f.type, "switch")) {
        struct canopus_ui_switch_row_props_v1 props;
        uint8_t slot = r->node_seq;
        uint8_t checked_bound;
        uint8_t checked;
        if (!f.have_label || f.label[0] == '\0')
            return CANOPUS_UI_ERR_ARGUMENT;
        checked_bound = f.have_checked && f.checked_bound &&
                        ui_fill_placeholder_key(f.checked_key, 0, 0u);
        checked = ui_resolve_state_bool(r, checked_bound, f.checked_key,
                                        f.checked);
        if (!ui_alloc_node(r, &key)) return CANOPUS_UI_ERR_ARGUMENT;
        if (!ui_record_action(r, slot, f.action, f.vibrate,
                              checked_bound ? PPG_UI_STATE_SWITCH : PPG_UI_STATE_NONE,
                              f.checked_key))
            return CANOPUS_UI_ERR_ARGUMENT;
        ui_expand_text(f.label, ppg_strlen(f.label), label_exp,
                       sizeof(label_exp), r->fill, r->fill_len);
        ui_expand_text(f.detail, ppg_strlen(f.detail), detail_exp,
                       sizeof(detail_exp), r->fill, r->fill_len);
        if (label_exp[0] == '\0') return CANOPUS_UI_ERR_ARGUMENT;
        props.struct_size = sizeof(props);
        props.label = label_exp;
        props.label_len = ppg_strlen(label_exp);
        props.detail = detail_exp;
        props.detail_len = ppg_strlen(detail_exp);
        props.event_id = key;
        props.checked = checked ? 1u : 0u;
        props.enabled = 1u;
        rc = ctx->ui->switch_row(tree, key, &props);
        if (rc == CANOPUS_UI_OK)
            rc = ui_apply_node_colors(r, key, 0, f.foreground, f.background,
                                      f.border);
        return rc;
    }
    if (ui_jp_text_is(f.type, "list")) {
        struct canopus_ui_section_props_v1 section;
        struct ui_jp items;
        int first = 1;
        int more;
        uint32_t item_count = 0u;
        const char *title = "";
        uint32_t title_len = 0u;
        if (!f.have_items) return CANOPUS_UI_ERR_ARGUMENT;
        if (!ui_alloc_node(r, &key)) return CANOPUS_UI_ERR_ARGUMENT;
        if (f.have_title) {
            ui_expand_text(f.title, ppg_strlen(f.title), title_exp,
                           sizeof(title_exp), r->fill, r->fill_len);
            if (title_exp[0] == '\0') return CANOPUS_UI_ERR_ARGUMENT;
            title = title_exp;
            title_len = ppg_strlen(title_exp);
        }
        section.struct_size = sizeof(section);
        section.title = title;
        section.title_len = title_len;
        rc = ctx->ui->section(tree, key, &section);
        if (rc != CANOPUS_UI_OK) return rc;
        rc = ui_apply_node_colors(r, key, 0, f.foreground, f.background,
                                  f.border);
        if (rc != CANOPUS_UI_OK) return rc;
        items.p = f.items_start;
        items.end = f.items_end;
        ui_jp_ws(&items);
        if (!ui_jp_eat(&items, '[')) return CANOPUS_UI_ERR_ARGUMENT;
        while ((more = ui_jp_arr_next(&items, &first)) > 0) {
            struct ui_item_fields item;
            item_count++;
            if (item_count > 12u) return CANOPUS_UI_ERR_ARGUMENT;
            if (!ui_parse_item_fields(&items, &item, 0u))
                return CANOPUS_UI_ERR_ARGUMENT;
            rc = ui_render_list_item(r, &item);
            if (rc != CANOPUS_UI_OK) return rc;
        }
        if (more < 0 || item_count == 0u) return CANOPUS_UI_ERR_ARGUMENT;
        return ctx->ui->end(tree);
    }
    if (ui_jp_text_is(f.type, "tile")) {
        struct ui_item_fields item;
        uint32_t size = f.have_size ? f.size : 104u;
        if (!f.have_label || !f.have_action)
            return CANOPUS_UI_ERR_ARGUMENT;
        ui_zero_bytes(&item, sizeof(item));
        ppg_copy_string(item.label, sizeof(item.label), f.label);
        ppg_copy_string(item.detail, sizeof(item.detail), f.detail);
        ppg_copy_string(item.action, sizeof(item.action), f.action);
        item.have_label = 1u;
        item.have_action = 1u;
        item.vibrate = f.vibrate;
        item.active = f.active;
        item.active_bound = f.active_bound;
        ppg_copy_string(item.active_key, sizeof(item.active_key), f.active_key);
        item.enabled = f.enabled;
        item.have_enabled = f.have_enabled;
        ppg_copy_string(item.foreground, sizeof(item.foreground), f.foreground);
        ppg_copy_string(item.background, sizeof(item.background), f.background);
        ppg_copy_string(item.border, sizeof(item.border), f.border);
        item.have_foreground = f.have_foreground;
        item.have_background = f.have_background;
        item.have_border = f.have_border;
        return ui_render_tile_item(r, &item, size);
    }
    if (ui_jp_text_is(f.type, "tiles")) {
        struct canopus_ui_component_props_v1 row_props;
        struct canopus_ui_layout_v1 row_layout = CANOPUS_UI_LAYOUT_DEFAULT;
        struct ui_jp items;
        int first = 1;
        int more;
        uint32_t columns = f.have_columns ? f.columns : 3u;
        uint32_t size = f.have_size ? f.size : 104u;
        uint32_t item_count = 0u;
        uint32_t remaining;
        uint32_t container_key;
        if (!f.have_items || columns < 1u || columns > 4u ||
            size < 48u || size > 120u)
            return CANOPUS_UI_ERR_ARGUMENT;
        if (!ui_count_items(f.items_start, f.items_end, &item_count) ||
            item_count == 0u)
            return CANOPUS_UI_ERR_ARGUMENT;
        items.p = f.items_start;
        items.end = f.items_end;
        ui_jp_ws(&items);
        if (!ui_jp_eat(&items, '[')) return CANOPUS_UI_ERR_ARGUMENT;
        remaining = item_count;
        while (remaining > 0u) {
            uint32_t row_items = remaining > columns ? columns : remaining;
            uint32_t i;
            if (!ui_alloc_node(r, &container_key))
                return CANOPUS_UI_ERR_ARGUMENT;
            ui_zero_bytes(&row_props, sizeof(row_props));
            row_props.struct_size = sizeof(row_props);
            row_props.primary = "";
            row_props.primary_len = 0u;
            row_props.secondary = "";
            row_props.secondary_len = 0u;
            row_props.flags = CANOPUS_UI_NODE_FLAG_VISIBLE;
            rc = ctx->ui->component(tree, container_key,
                                    CANOPUS_UI_NODE_LIST, &row_props);
            if (rc != CANOPUS_UI_OK) return rc;
            row_layout = (struct canopus_ui_layout_v1)CANOPUS_UI_LAYOUT_DEFAULT;
            row_layout.axis = CANOPUS_UI_AXIS_HORIZONTAL;
            row_layout.align = CANOPUS_UI_ALIGN_CENTER;
            row_layout.justify = CANOPUS_UI_JUSTIFY_CENTER;
            row_layout.gap = 8;
            rc = ctx->ui->node_set_layout(tree, container_key, &row_layout);
            if (rc != CANOPUS_UI_OK) return rc;
            rc = ui_apply_node_colors(r, container_key, 0, f.foreground,
                                      f.background, f.border);
            if (rc != CANOPUS_UI_OK) return rc;
            for (i = 0u; i < row_items; i++) {
                struct ui_item_fields item;
                if (ui_jp_arr_next(&items, &first) != 1)
                    return CANOPUS_UI_ERR_ARGUMENT;
                if (!ui_parse_item_fields(&items, &item, 1u))
                    return CANOPUS_UI_ERR_ARGUMENT;
                rc = ui_render_tile_item(r, &item, size);
                if (rc != CANOPUS_UI_OK) return rc;
            }
            rc = ctx->ui->end(tree);
            if (rc != CANOPUS_UI_OK) return rc;
            remaining -= row_items;
        }
        more = ui_jp_arr_next(&items, &first);
        if (more != 0) return CANOPUS_UI_ERR_ARGUMENT;
        return CANOPUS_UI_OK;
    }
    return CANOPUS_UI_ERR_ARGUMENT;
}

static int32_t ui_render_nodes_slice(struct ui_render_ctx *r,
                                     const uint8_t *start,
                                     const uint8_t *end)
{
    struct ui_jp j;
    int first = 1;
    int more;
    int32_t rc;
    j.p = start;
    j.end = end;
    ui_jp_ws(&j);
    if (!ui_jp_eat(&j, '[')) return CANOPUS_UI_ERR_ARGUMENT;
    while ((more = ui_jp_arr_next(&j, &first)) > 0) {
        rc = ui_render_node(r, &j);
        if (rc != CANOPUS_UI_OK) return rc;
    }
    if (more < 0) return CANOPUS_UI_ERR_ARGUMENT;
    return CANOPUS_UI_OK;
}

/* Copies the top-level controls needed for rendering and records the raw
 * pages/nodes array slices. The document was validated before it got here. */
static int ui_locate_render_parts(const uint8_t *doc, uint32_t len,
                                  char *top_title, uint32_t top_title_size,
                                  uint8_t *page_count,
                                  const uint8_t **pages_start,
                                  const uint8_t **pages_end,
                                  const uint8_t **nodes_start,
                                  const uint8_t **nodes_end)
{
    struct ui_jp j;
    char key[UI_STR_KEY_MAX];
    int first = 1;
    int more;
    uint32_t v;
    top_title[0] = '\0';
    *page_count = 0u;
    *pages_start = *pages_end = *nodes_start = *nodes_end = 0;
    j.p = doc;
    j.end = doc + len;
    ui_jp_ws(&j);
    if (!ui_jp_eat(&j, '{')) return 0;
    while ((more = ui_jp_obj_next(&j, &first)) > 0) {
        if (!ui_jp_key(&j, key, sizeof(key))) return 0;
        if (ppg_streq(key, "title")) {
            if (!ui_jp_string(&j, top_title, top_title_size)) return 0;
        } else if (ppg_streq(key, "version") || ppg_streq(key, "id")) {
            if (!ui_jp_u32(&j, &v)) return 0;
        } else if (ppg_streq(key, "persist")) {
            uint8_t b;
            if (!ui_jp_bool(&j, &b)) return 0;
        } else if (ppg_streq(key, "pages")) {
            struct ui_jp pj;
            int pfirst = 1;
            int pmore;
            pj.p = j.p;
            pj.end = j.end;
            ui_jp_ws(&pj);
            if (!ui_jp_eat(&pj, '[')) return 0;
            while ((pmore = ui_jp_arr_next(&pj, &pfirst)) > 0) {
                if (!ui_jp_skip_value(&pj, 1u)) return 0;
                (*page_count)++;
            }
            if (pmore < 0) return 0;
            *pages_start = j.p;
            *pages_end = pj.p;
            j.p = pj.p;
        } else if (ppg_streq(key, "nodes")) {
            struct ui_jp nj;
            nj.p = j.p;
            nj.end = j.end;
            if (!ui_jp_skip_value(&nj, 1u)) return 0;
            *nodes_start = j.p;
            *nodes_end = nj.p;
            j.p = nj.p;
        } else {
            return 0;
        }
    }
    if (more < 0) return 0;
    return (top_title[0] != '\0') || *page_count > 0u;
}

static int ui_page_slice(const uint8_t *pages_start, const uint8_t *pages_end,
                         uint32_t page_idx, const uint8_t **out_start,
                         const uint8_t **out_end)
{
    struct ui_jp j;
    int first = 1;
    int more;
    uint32_t idx = 0u;
    j.p = pages_start;
    j.end = pages_end;
    ui_jp_ws(&j);
    if (!ui_jp_eat(&j, '[')) return 0;
    while ((more = ui_jp_arr_next(&j, &first)) > 0) {
        const uint8_t *s = j.p;
        if (!ui_jp_skip_value(&j, 1u)) return 0;
        if (idx == page_idx) {
            *out_start = s;
            *out_end = j.p;
            return 1;
        }
        idx++;
    }
    return 0;
}

static int ui_page_title_and_nodes(const uint8_t *start, const uint8_t *end,
                                   char *title, uint32_t title_size,
                                   const uint8_t *fill, uint32_t fill_len,
                                   const uint8_t **nodes_start,
                                   const uint8_t **nodes_end)
{
    struct ui_jp j;
    char key[UI_STR_KEY_MAX];
    char raw_title[UI_STR_TITLE_MAX];
    int first = 1;
    int more;
    j.p = start;
    j.end = end;
    ui_jp_ws(&j);
    if (!ui_jp_eat(&j, '{')) return 0;
    while ((more = ui_jp_obj_next(&j, &first)) > 0) {
        if (!ui_jp_key(&j, key, sizeof(key))) return 0;
        if (ppg_streq(key, "title")) {
            if (!ui_jp_string(&j, raw_title, sizeof(raw_title))) return 0;
            ui_expand_text(raw_title, ppg_strlen(raw_title), title, title_size,
                           fill, fill_len);
        } else if (!ui_jp_skip_value(&j, 1u)) {
            return 0;
        }
    }
    if (more < 0) return 0;
    j.p = start;
    j.end = end;
    first = 1;
    ui_jp_ws(&j);
    if (!ui_jp_eat(&j, '{')) return 0;
    while ((more = ui_jp_obj_next(&j, &first)) > 0) {
        if (!ui_jp_key(&j, key, sizeof(key))) return 0;
        if (ppg_streq(key, "nodes")) {
            struct ui_jp nj;
            nj.p = j.p;
            nj.end = j.end;
            if (!ui_jp_skip_value(&nj, 1u)) return 0;
            *nodes_start = j.p;
            *nodes_end = nj.p;
            return 1;
        }
        if (!ui_jp_skip_value(&j, 1u)) return 0;
    }
    return 0;
}

int ppg_ui_fill_bool_value(const uint8_t *doc, uint32_t len, const char *key,
                           uint8_t *out_value)
{
    uint8_t kind = 0u;
    uint8_t b = 0u;
    if (!key || key[0] == '\0') return 0;
    if (!ui_fill_lookup_ex(doc, len, key, &kind, &b, 0, 0, 0u) || kind != 2u)
        return 0;
    if (out_value) *out_value = b ? 1u : 0u;
    return 1;
}

int32_t ppg_ui_render_document(const struct canopus_context_v1 *ctx,
                               struct canopus_ui_context_v1 *ui,
                               const uint8_t *doc, uint32_t len,
                               uint32_t page_idx,
                               const uint8_t *fill, uint16_t fill_len,
                               uint8_t template_id,
                               const struct ppg_ui_state_entry *state,
                               uint8_t state_count,
                               struct ppg_ui_action_meta *actions,
                               uint8_t *out_page_count,
                               uint8_t *out_node_count)
{
    char top_title[UI_STR_TITLE_MAX];
    char top_title_exp[UI_STR_TITLE_MAX];
    char page_title[UI_STR_TITLE_MAX];
    uint8_t page_count = 0u;
    const uint8_t *pages_start = 0, *pages_end = 0;
    const uint8_t *top_nodes_start = 0, *top_nodes_end = 0;
    const uint8_t *slice_start = 0, *slice_end = 0;
    const uint8_t *nodes_start = 0, *nodes_end = 0;
    struct canopus_ui_tree_v1 *tree = 0;
    struct canopus_ui_navigation_page_props_v1 page;
    struct ui_render_ctx render;
    int32_t rc;

    if (!ctx || !ctx->ui || !ui || !doc || len == 0u || !actions)
        return CANOPUS_UI_ERR_ARGUMENT;
    if (!ui_locate_render_parts(doc, len, top_title, sizeof(top_title),
                                &page_count, &pages_start, &pages_end,
                                &top_nodes_start, &top_nodes_end))
        return CANOPUS_UI_ERR_ARGUMENT;
    ui_expand_text(top_title, ppg_strlen(top_title), top_title_exp,
                   sizeof(top_title_exp), fill, fill_len);
    if (pages_start) {
        if (page_idx >= page_count) return CANOPUS_UI_ERR_ARGUMENT;
        if (!ui_page_slice(pages_start, pages_end, page_idx, &slice_start, &slice_end))
            return CANOPUS_UI_ERR_ARGUMENT;
        ppg_copy_string(page_title, sizeof(page_title), top_title_exp);
        if (!ui_page_title_and_nodes(slice_start, slice_end, page_title,
                                     sizeof(page_title), fill, fill_len,
                                     &nodes_start, &nodes_end))
            return CANOPUS_UI_ERR_ARGUMENT;
    } else {
        if (page_idx != 0u || !top_nodes_start) return CANOPUS_UI_ERR_ARGUMENT;
        page_count = 1u;
        ppg_copy_string(page_title, sizeof(page_title), top_title_exp);
        nodes_start = top_nodes_start;
        nodes_end = top_nodes_end;
    }
    rc = ctx->ui->tree_begin(ui, &tree);
    if (rc != CANOPUS_UI_OK) return rc;
    page.struct_size = sizeof(page);
    page.title = page_title;
    page.title_len = ppg_strlen(page_title);
    rc = ctx->ui->navigation_page(tree, 0x100u + page_idx, &page);
    ui_zero_bytes(&render, sizeof(render));
    render.ctx = ctx;
    render.tree = tree;
    render.fill = fill;
    render.fill_len = fill_len;
    render.template_id = template_id;
    render.state = state;
    render.state_count = state_count;
    render.actions = actions;
    render.key_base = 0x200u + page_idx * 32u;
    if (rc == CANOPUS_UI_OK) {
        rc = ui_render_nodes_slice(&render, nodes_start, nodes_end);
    }
    if (rc == CANOPUS_UI_OK && render.node_seq == 0u)
        rc = CANOPUS_UI_ERR_ARGUMENT;
    if (rc == CANOPUS_UI_OK) rc = ctx->ui->end(tree);
    if (rc == CANOPUS_UI_OK) {
        rc = ctx->ui->tree_commit(tree);
        if (rc == CANOPUS_UI_OK) {
            if (out_page_count) *out_page_count = page_count;
            if (out_node_count) *out_node_count = render.node_seq;
        }
        return rc;
    }
    if (tree) ctx->ui->tree_abort(tree);
    return rc;
}
