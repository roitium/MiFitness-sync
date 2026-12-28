#include "ppg_internal.h"

/* Text/binary transmit queue and protocol replies. */

int32_t ppg_tx_drain(const struct canopus_context_v1 *ctx)
{
    if (!ctx || !ctx->connect || !ctx->connect->send) return CANOPUS_SVC_ERR_UNSUPPORTED;
    while (ppg_state.tx_count > 0u) {
        struct ppg_tx_slot *slot = &ppg_state.txq[ppg_state.tx_head];
        int32_t rc = ctx->connect->send(ctx, CANOPUS_CONNECT_TEXT, slot->data, slot->len);
        if (rc == CANOPUS_SVC_OK) {
            ppg_state.tx_head = (ppg_state.tx_head + 1u) % PPG_TX_QUEUE_LEN;
            ppg_state.tx_count--;
            continue;
        }
        if (rc == CANOPUS_SVC_ERR_BUSY) return 0;
        ppg_state.tx_head = 0u;
        ppg_state.tx_tail = 0u;
        ppg_state.tx_count = 0u;
        return rc;
    }
    return 1;
}

void ppg_tx_flush(const struct canopus_context_v1 *ctx, uint32_t attempts)
{
    uint32_t i;
    for (i = 0u; i < attempts && ppg_state.tx_count > 0u; i++) {
        int32_t rc = ppg_tx_drain(ctx);
        if (rc != 0) return;
        if (ctx && ctx->time && ctx->time->sleep_ms) {
            ctx->time->sleep_ms(ctx, PPG_TX_RETRY_MS);
        }
    }
}

int32_t ppg_send_text(const struct canopus_context_v1 *ctx,
                             const struct ppg_text_buf *buf)
{
    int32_t rc;
    struct ppg_tx_slot *slot;
    if (!ctx || !ctx->connect || !ctx->connect->send) return CANOPUS_SVC_ERR_UNSUPPORTED;
    if (ppg_state.tx_count == 0u) {
        rc = ctx->connect->send(ctx, CANOPUS_CONNECT_TEXT, buf->data, buf->len);
        if (rc != CANOPUS_SVC_ERR_BUSY) return rc;
    }
    if (ppg_state.tx_count >= PPG_TX_QUEUE_LEN) {
        rc = ppg_tx_drain(ctx);
        if (rc < 0) return rc;
        if (ppg_state.tx_count >= PPG_TX_QUEUE_LEN) {
            return CANOPUS_SVC_ERR_BUSY;
        }
    }
    slot = &ppg_state.txq[ppg_state.tx_tail];
    slot->len = (uint16_t)buf->len;
    ppg_copy_bytes(slot->data, buf->data, buf->len);
    ppg_state.tx_tail = (ppg_state.tx_tail + 1u) % PPG_TX_QUEUE_LEN;
    ppg_state.tx_count++;
    return ppg_tx_drain(ctx);
}

void ppg_send_error(const struct canopus_context_v1 *ctx, const char *code)
{
    struct ppg_text_buf buf;
    ppg_buf_init(&buf);
    ppg_buf_puts(&buf, "ERROR code=");
    ppg_buf_puts(&buf, code);
    (void)ppg_send_text(ctx, &buf);
}

uint32_t ppg_time_service_version(const struct canopus_context_v1 *ctx)
{
    if (canopus_services_has(ctx, CANOPUS_SVC_TIME, 2u)) return 2u;
    if (canopus_services_has(ctx, CANOPUS_SVC_TIME, 1u)) return 1u;
    return 0u;
}

void ppg_send_timer_error(const struct canopus_context_v1 *ctx,
                                 const char *stage, int32_t rc,
                                 int32_t timer_id, int32_t background_rc)
{
    struct ppg_text_buf buf;
    ppg_buf_init(&buf);
    ppg_buf_puts(&buf, "ERROR code=");
    ppg_buf_puts(&buf, stage);
    ppg_buf_puts(&buf, " rc=");
    ppg_buf_i32(&buf, rc);
    ppg_buf_puts(&buf, " id=");
    ppg_buf_i32(&buf, timer_id);
    ppg_buf_puts(&buf, " bg=");
    ppg_buf_i32(&buf, background_rc);
    ppg_buf_puts(&buf, " time_v=");
    ppg_buf_u32(&buf, ppg_time_service_version(ctx));
    ppg_buf_puts(&buf, " abi=");
    ppg_buf_u32(&buf, ctx->abi);
    ppg_buf_puts(&buf, " slot=");
    ppg_buf_u32(&buf, ctx->slot);
    if (ctx->system && ctx->system->framework_revision) {
        ppg_buf_puts(&buf, " fw_rev=");
        ppg_buf_u32(&buf, ctx->system->framework_revision(ctx));
    }
    (void)ppg_send_text(ctx, &buf);
}

void ppg_send_ready(const struct canopus_context_v1 *ctx)
{
    struct ppg_text_buf buf;
    ppg_buf_init(&buf);
    ppg_buf_puts(&buf, "READY module=kairo_probe version=");
    ppg_buf_puts(&buf, PPG_MODULE_VERSION);
    if (ctx->system && ctx->system->target_id) {
        ppg_buf_puts(&buf, " target=");
        ppg_buf_puts(&buf, ctx->system->target_id(ctx));
    }
    if (ctx->system && ctx->system->firmware_version) {
        ppg_buf_puts(&buf, " fw=");
        ppg_buf_puts(&buf, ctx->system->firmware_version(ctx));
    }
    (void)ppg_send_text(ctx, &buf);
}
