#include "ppg_internal.h"

/* Record file naming, listing, and deletion. */

static char ppg_hex_digit(uint8_t value)
{
    return (char)(value < 10u ? ('0' + value) : ('a' + value - 10u));
}

static int ppg_hex_value(char ch)
{
    if (ch >= '0' && ch <= '9') return ch - '0';
    if (ch >= 'a' && ch <= 'f') return ch - 'a' + 10;
    if (ch >= 'A' && ch <= 'F') return ch - 'A' + 10;
    return -1;
}

void ppg_record_file_name(uint32_t capture_id, uint32_t segment,
                                 char *out, uint32_t out_size)
{
    uint32_t i;
    uint8_t digits[4];
    if (!out || out_size < 22u) {
        if (out && out_size > 0u) out[0] = '\0';
        return;
    }
    out[0] = 'r';
    out[1] = 'e';
    out[2] = 'c';
    out[3] = '_';
    for (i = 0u; i < 8u; i++) {
        out[4u + i] = ppg_hex_digit((uint8_t)(capture_id >> (28u - i * 4u)) & 0x0fu);
    }
    out[12] = '_';
    digits[0] = (uint8_t)(segment / 1000u);
    digits[1] = (uint8_t)((segment / 100u) % 10u);
    digits[2] = (uint8_t)((segment / 10u) % 10u);
    digits[3] = (uint8_t)(segment % 10u);
    for (i = 0u; i < 4u; i++) out[13u + i] = (char)('0' + digits[i]);
    out[17] = '.';
    out[18] = 'm';
    out[19] = 'p';
    out[20] = 'r';
    out[21] = '\0';
}

int ppg_record_parse_name(const char *name, uint32_t *capture_id,
                                 uint32_t *segment)
{
    uint32_t value = 0u;
    uint32_t seg = 0u;
    uint32_t i;
    if (!name || ppg_strlen(name) != 21u ||
        !ppg_strneq(name, "rec_", 4u) ||
        !ppg_strneq(name + 17u, ".mpr", 4u) ||
        name[12] != '_') {
        return 0;
    }
    for (i = 0u; i < 8u; i++) {
        int nibble = ppg_hex_value(name[4u + i]);
        if (nibble < 0) return 0;
        value = (value << 4u) | (uint32_t)nibble;
    }
    for (i = 0u; i < 4u; i++) {
        char ch = name[13u + i];
        if (ch < '0' || ch > '9') return 0;
        seg = seg * 10u + (uint32_t)(ch - '0');
    }
    if (capture_id) *capture_id = value;
    if (segment) *segment = seg;
    return 1;
}

void ppg_record_list(const struct canopus_context_v1 *ctx)
{
    void *dir;
    uint32_t count = 0u;
    struct ppg_text_buf buf;
    if (!ppg_record_fs_ready(ctx)) {
        ppg_send_error(ctx, "fs_unavailable");
        return;
    }
    if (ppg_state.capturing) {
        ppg_send_error(ctx, "busy");
        return;
    }
    ppg_buf_init(&buf);
    ppg_buf_puts(&buf, "RECORD_LIST_START");
    (void)ppg_send_text(ctx, &buf);
    dir = ctx->fs->opendir(ctx, ".");
    if (dir) {
        for (;;) {
            struct canopus_fs_dirent entry;
            uint32_t capture_id;
            uint32_t segment;
            char path[PPG_RECORD_NAME_MAX];
            uint32_t size = 0u;
            uint32_t records = 0u;
            int complete = 0;
            int32_t fd;
            uint8_t header[PPG_RECORD_HEADER_SIZE];
            uint8_t footer[PPG_RECORD_FOOTER_SIZE];
            int32_t rc = ctx->fs->readdir(ctx, dir, &entry);
            if (rc != 0) break;
            if (entry.is_dir ||
                !ppg_record_parse_name(entry.name, &capture_id, &segment)) {
                continue;
            }
            ppg_copy_string(path, sizeof(path), entry.name);
            fd = ctx->fs->open(ctx, path, CANOPUS_FS_READ);
            if (fd < 0) continue;
            rc = ppg_probe_fs_read_exact(ctx, fd, header,
                                         PPG_RECORD_HEADER_SIZE, 0);
            if (rc == 1 && ppg_record_header_valid(header)) {
                int64_t file_size = ctx->fs->size(ctx, fd);
                if (file_size >= 0) size = (uint32_t)file_size;
                if (size >= PPG_RECORD_HEADER_SIZE + PPG_RECORD_FOOTER_SIZE &&
                    ctx->fs->seek(ctx, fd,
                                  (int64_t)size - PPG_RECORD_FOOTER_SIZE,
                                  CANOPUS_FS_SEEK_SET) >= 0 &&
                    ppg_probe_fs_read_exact(ctx, fd, footer,
                                            PPG_RECORD_FOOTER_SIZE, 0) == 1 &&
                    ppg_record_footer_valid(footer)) {
                    records = ppg_get_u32(footer + 4);
                    complete = 1;
                }
                ppg_buf_init(&buf);
                ppg_buf_puts(&buf, "RECORD_ITEM file=");
                ppg_buf_puts(&buf, path);
                ppg_buf_puts(&buf, " capture_id=");
                ppg_buf_u32(&buf, capture_id);
                ppg_buf_puts(&buf, " segment=");
                ppg_buf_u32(&buf, segment);
                ppg_buf_puts(&buf, " bytes=");
                ppg_buf_u32(&buf, size);
                ppg_buf_puts(&buf, " records=");
                ppg_buf_u32(&buf, records);
                ppg_buf_puts(&buf, " complete=");
                ppg_buf_u32(&buf, complete ? 1u : 0u);
                (void)ppg_send_text(ctx, &buf);
                count++;
                if ((count % 8u) == 0u) ppg_tx_flush(ctx, 20u);
                if (count >= PPG_RECORD_LIST_MAX) break;
            }
            (void)ctx->fs->close(ctx, fd);
        }
        (void)ctx->fs->closedir(ctx, dir);
    }
    ppg_buf_init(&buf);
    ppg_buf_puts(&buf, "RECORD_LIST_DONE count=");
    ppg_buf_u32(&buf, count);
    (void)ppg_send_text(ctx, &buf);
    ppg_tx_flush(ctx, 20u);
}

static int ppg_record_remove_first_matching(
    const struct canopus_context_v1 *ctx, uint32_t capture_id,
    const char *file_name)
{
    if (file_name && file_name[0]) {
        uint32_t parsed_capture;
        uint32_t parsed_segment;
        if (!ppg_record_parse_name(file_name, &parsed_capture,
                                   &parsed_segment)) {
            return CANOPUS_SVC_ERR_ARGUMENT;
        }
        return ctx->fs->remove(ctx, file_name);
    }
    {
        void *dir = ctx->fs->opendir(ctx, ".");
        int32_t result = CANOPUS_SVC_ERR_NOTFOUND;
        if (dir) {
            for (;;) {
                struct canopus_fs_dirent entry;
                uint32_t parsed_capture;
                uint32_t parsed_segment;
                int32_t rc = ctx->fs->readdir(ctx, dir, &entry);
                if (rc != 0) break;
                if (entry.is_dir ||
                    !ppg_record_parse_name(entry.name, &parsed_capture,
                                           &parsed_segment) ||
                    parsed_capture != capture_id) {
                    continue;
                }
                {
                    char path[PPG_RECORD_NAME_MAX];
                    ppg_copy_string(path, sizeof(path), entry.name);
                    (void)ctx->fs->closedir(ctx, dir);
                    dir = 0;
                    result = ctx->fs->remove(ctx, path);
                }
                break;
            }
            if (dir) (void)ctx->fs->closedir(ctx, dir);
        }
        return result;
    }
}

void ppg_record_delete(const struct canopus_context_v1 *ctx,
                              const char *cmd)
{
    uint32_t capture_id = 0u;
    char file_name[PPG_RECORD_NAME_MAX];
    int has_capture = 0;
    int has_file = 0;
    uint32_t deleted = 0u;
    uint32_t passes = 0u;
    int32_t rc = CANOPUS_SVC_OK;
    if (ppg_state.capturing) {
        ppg_send_error(ctx, "busy");
        return;
    }
    has_capture = ppg_parse_u32(cmd, "capture_id=", &capture_id);
    file_name[0] = '\0';
    {
        uint32_t start = 0u;
        uint32_t length = 0u;
        if (ppg_token_slice(cmd, "file=", &start, &length)) {
            uint32_t copy_len = length;
            if (copy_len + 1u > sizeof(file_name)) {
                copy_len = (uint32_t)sizeof(file_name) - 1u;
            }
            for (uint32_t i = 0u; i < copy_len; i++) {
                file_name[i] = cmd[start + i];
            }
            file_name[copy_len] = '\0';
            has_file = 1;
        }
    }
    if (!has_capture && !has_file) {
        ppg_send_error(ctx, "bad_delete");
        return;
    }
    if (has_file) {
        rc = ppg_record_remove_first_matching(ctx, 0u, file_name);
        if (rc == CANOPUS_SVC_OK) deleted = 1u;
    } else {
        while (passes < PPG_RECORD_LIST_MAX) {
            rc = ppg_record_remove_first_matching(ctx, capture_id, 0);
            if (rc == CANOPUS_SVC_ERR_NOTFOUND) {
                rc = CANOPUS_SVC_OK;
                break;
            }
            if (rc != CANOPUS_SVC_OK) break;
            deleted++;
            passes++;
        }
    }
    if (rc != CANOPUS_SVC_OK) {
        ppg_send_error(ctx, rc == CANOPUS_SVC_ERR_ARGUMENT ? "bad_file"
                                                            : "delete_failed");
        return;
    }
    {
        struct ppg_text_buf buf;
        ppg_buf_init(&buf);
        ppg_buf_puts(&buf, "RECORD_DELETE_DONE capture_id=");
        ppg_buf_u32(&buf, capture_id);
        ppg_buf_puts(&buf, " files=");
        ppg_buf_u32(&buf, deleted);
        (void)ppg_send_text(ctx, &buf);
        ppg_tx_flush(ctx, 20u);
    }
    ppg_record_list(ctx);
}
