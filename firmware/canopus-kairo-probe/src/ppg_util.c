#include "ppg_internal.h"

/* String, memory, integer encoding, CRC, and uORB syscall helpers. */

typedef int (*ppg_open_fn)(const char *, int, ...);
typedef int (*ppg_ioctl_fn)(int, uint32_t, ...);


uint32_t ppg_strlen(const char *text)
{
    uint32_t len = 0u;
    if (!text) return 0u;
    while (text[len] != '\0') len++;
    return len;
}

int ppg_streq(const char *left, const char *right)
{
    uint32_t i = 0u;
    if (!left || !right) return 0;
    while (left[i] != '\0' && right[i] != '\0') {
        if (left[i] != right[i]) return 0;
        i++;
    }
    return left[i] == right[i];
}

int ppg_strneq(const char *left, const char *right, uint32_t len)
{
    uint32_t i;
    if (!left || !right) return 0;
    for (i = 0u; i < len; i++) {
        if (left[i] == '\0' || left[i] != right[i]) return 0;
    }
    return 1;
}

int ppg_starts_with(const char *text, const char *prefix)
{
    uint32_t i = 0u;
    if (!text || !prefix) return 0;
    while (prefix[i] != '\0') {
        if (text[i] != prefix[i]) return 0;
        i++;
    }
    return 1;
}

void ppg_copy_string(char *dst, uint32_t dst_size, const char *src)
{
    uint32_t i = 0u;
    if (!dst || dst_size == 0u) return;
    if (!src) {
        dst[0] = '\0';
        return;
    }
    while (src[i] != '\0' && i + 1u < dst_size) {
        dst[i] = src[i];
        i++;
    }
    dst[i] = '\0';
}

void ppg_copy_bytes(void *dst, const void *src, uint32_t len)
{
    uint8_t *out = (uint8_t *)dst;
    const uint8_t *in = (const uint8_t *)src;
    uint32_t i;
    for (i = 0u; i < len; i++) out[i] = in[i];
}

void ppg_copy_printable(char *dst, uint32_t dst_size, const char *src)
{
    uint32_t i = 0u;
    if (!dst || dst_size == 0u) return;
    if (!src) {
        dst[0] = '\0';
        return;
    }
    while (src[i] != '\0' && i + 1u < dst_size) {
        unsigned char ch = (unsigned char)src[i];
        dst[i] = (ch >= 0x20u && ch <= 0x7eu) ? (char)ch : '.';
        i++;
    }
    dst[i] = '\0';
}

void ppg_copy_token(char *dst, uint32_t dst_size, const char *src)
{
    uint32_t i = 0u;
    if (!dst || dst_size == 0u) return;
    if (!src) {
        dst[0] = '\0';
        return;
    }
    while (src[i] != '\0' && i + 1u < dst_size) {
        unsigned char ch = (unsigned char)src[i];
        dst[i] = (ch > 0x20u && ch < 0x7fu && ch != ',' && ch != '/')
                     ? (char)ch
                     : '_';
        i++;
    }
    dst[i] = '\0';
}

void ppg_buf_init(struct ppg_text_buf *buf)
{
    buf->len = 0u;
    buf->data[0] = '\0';
}

void ppg_buf_char(struct ppg_text_buf *buf, char value)
{
    if (buf->len + 1u >= sizeof(buf->data)) return;
    buf->data[buf->len++] = value;
    buf->data[buf->len] = '\0';
}

void ppg_buf_puts(struct ppg_text_buf *buf, const char *text)
{
    if (!text) return;
    while (*text != '\0') {
        ppg_buf_char(buf, *text);
        text++;
    }
}

void ppg_buf_u32(struct ppg_text_buf *buf, uint32_t value)
{
    char digits[10];
    uint32_t count = 0u;
    if (value == 0u) {
        ppg_buf_char(buf, '0');
        return;
    }
    while (value > 0u && count < sizeof(digits)) {
        digits[count++] = (char)('0' + (value % 10u));
        value /= 10u;
    }
    while (count > 0u) ppg_buf_char(buf, digits[--count]);
}

void ppg_buf_i32(struct ppg_text_buf *buf, int32_t value)
{
    uint32_t magnitude;
    if (value < 0) {
        ppg_buf_char(buf, '-');
        magnitude = (uint32_t)(-(value + 1)) + 1u;
    } else {
        magnitude = (uint32_t)value;
    }
    ppg_buf_u32(buf, magnitude);
}

int ppg_token_slice(const char *cmd, const char *key,
                           uint32_t *start, uint32_t *length)
{
    uint32_t key_len = ppg_strlen(key);
    uint32_t pos = 0u;
    if (!cmd || !key) return 0;
    while (cmd[pos] != '\0') {
        if ((pos == 0u || cmd[pos - 1u] == ' ') && ppg_starts_with(&cmd[pos], key)) {
            uint32_t value_start = pos + key_len;
            uint32_t value_end = value_start;
            while (cmd[value_end] != '\0' && cmd[value_end] != ' ') value_end++;
            if (value_end > value_start) {
                *start = value_start;
                *length = value_end - value_start;
                return 1;
            }
        }
        pos++;
    }
    return 0;
}

int ppg_parse_u32(const char *cmd, const char *key, uint32_t *out)
{
    uint32_t start = 0u;
    uint32_t length = 0u;
    uint32_t i;
    uint32_t value = 0u;
    if (!ppg_token_slice(cmd, key, &start, &length)) return 0;
    for (i = 0u; i < length; i++) {
        char ch = cmd[start + i];
        if (ch < '0' || ch > '9') return 0;
        value = value * 10u + (uint32_t)(ch - '0');
    }
    *out = value;
    return 1;
}

int ppg_uorb_open(const char *path)
{
    ppg_open_fn open_fn = (ppg_open_fn)(uintptr_t)CANOPUS_SUP_NUTTX_OPEN;
    return open_fn(path, PPG_OPEN_FLAGS);
}

int ppg_uorb_set_interval(int fd, uint32_t interval_us)
{
    ppg_ioctl_fn ioctl_fn = (ppg_ioctl_fn)(uintptr_t)PPG_FW_NUTTX_IOCTL;
    return ioctl_fn(fd, PPG_SNIOC_SET_INTERVAL, (uintptr_t)interval_us);
}

void ppg_put_u16(uint8_t *target, uint16_t value)
{
    target[0] = (uint8_t)(value & 0xffu);
    target[1] = (uint8_t)((value >> 8u) & 0xffu);
}

void ppg_put_u32(uint8_t *target, uint32_t value)
{
    target[0] = (uint8_t)(value & 0xffu);
    target[1] = (uint8_t)((value >> 8u) & 0xffu);
    target[2] = (uint8_t)((value >> 16u) & 0xffu);
    target[3] = (uint8_t)((value >> 24u) & 0xffu);
}

uint16_t ppg_get_u16(const uint8_t *source)
{
    return (uint16_t)((uint16_t)source[0] |
                      ((uint16_t)source[1] << 8u));
}

uint32_t ppg_get_u32(const uint8_t *source)
{
    return (uint32_t)source[0] |
           ((uint32_t)source[1] << 8u) |
           ((uint32_t)source[2] << 16u) |
           ((uint32_t)source[3] << 24u);
}

uint64_t ppg_get_u64(const uint8_t *source)
{
    return (uint64_t)ppg_get_u32(source) |
           ((uint64_t)ppg_get_u32(source + 4) << 32u);
}

int32_t ppg_get_i32(const uint8_t *source)
{
    return (int32_t)ppg_get_u32(source);
}

void ppg_put_u64(uint8_t *target, uint64_t value)
{
    ppg_put_u32(target, (uint32_t)(value & UINT32_C(0xffffffff)));
    ppg_put_u32(target + 4, (uint32_t)(value >> 32u));
}

uint32_t ppg_crc32_update(uint32_t crc, const uint8_t *data, uint32_t len)
{
    uint32_t i;
    uint32_t bit;
    for (i = 0u; i < len; i++) {
        crc ^= data[i];
        for (bit = 0u; bit < 8u; bit++) {
            uint32_t mask = (uint32_t)(0u - (crc & 1u));
            crc = (crc >> 1u) ^ (UINT32_C(0xedb88320) & mask);
        }
    }
    return crc;
}

uint32_t ppg_crc32_bytes(const uint8_t *data, uint32_t len)
{
    return ppg_crc32_update(UINT32_C(0xffffffff), data, len) ^
           UINT32_C(0xffffffff);
}
