#include "ppg_internal.h"

/* Capture status and progress message formatting. */

void ppg_send_topic_summary(const struct canopus_context_v1 *ctx,
                                   const struct ppg_topic *topic,
                                   int stopped)
{
    struct ppg_text_buf buf;
    ppg_buf_init(&buf);
    ppg_buf_puts(&buf, "CAPTURE_SUMMARY capture_id=");
    ppg_buf_u32(&buf, ppg_state.capture_id);
    ppg_buf_puts(&buf, " topic=");
    ppg_buf_puts(&buf, topic->name);
    ppg_buf_puts(&buf, " id=");
    ppg_buf_u32(&buf, topic->id);
    ppg_buf_puts(&buf, " path=");
    ppg_buf_puts(&buf, topic->path);
    ppg_buf_puts(&buf, " bytes=");
    ppg_buf_u32(&buf, topic->bytes);
    ppg_buf_puts(&buf, " frames=");
    ppg_buf_u32(&buf, topic->frames);
    ppg_buf_puts(&buf, " reads=");
    ppg_buf_u32(&buf, topic->reads);
    ppg_buf_puts(&buf, " empty=");
    ppg_buf_u32(&buf, topic->empty);
    ppg_buf_puts(&buf, " errors=");
    ppg_buf_u32(&buf, topic->errors);
    ppg_buf_puts(&buf, " last_rc=");
    ppg_buf_i32(&buf, topic->last_read_rc);
    ppg_buf_puts(&buf, " busy=");
    ppg_buf_u32(&buf, topic->busy);
    ppg_buf_puts(&buf, " lost=");
    ppg_buf_u32(&buf, topic->lost);
    ppg_buf_puts(&buf, " dup=");
    ppg_buf_u32(&buf, topic->duplicates);
    ppg_buf_puts(&buf, " stopped=");
    ppg_buf_u32(&buf, stopped ? 1u : 0u);
    ppg_buf_puts(&buf, " continuous=");
    ppg_buf_u32(&buf, ppg_state.continuous ? 1u : 0u);
    (void)ppg_send_text(ctx, &buf);
}

void ppg_send_plan_done(const struct canopus_context_v1 *ctx,
                               int stopped, const char *reason)
{
    struct ppg_text_buf buf;
    uint32_t duplicates = 0u;
    uint32_t i;
    for (i = 0u; i < ppg_state.topic_count; i++) {
        duplicates += ppg_state.topics[i].duplicates;
    }
    ppg_buf_init(&buf);
    ppg_buf_puts(&buf, "CAPTURE_PLAN_DONE capture_id=");
    ppg_buf_u32(&buf, ppg_state.capture_id);
    ppg_buf_puts(&buf, " opened=");
    ppg_buf_u32(&buf, ppg_state.opened_count);
    ppg_buf_puts(&buf, " topics=");
    ppg_buf_u32(&buf, ppg_state.topic_count);
    ppg_buf_puts(&buf, " bytes=");
    ppg_buf_u32(&buf, ppg_state.plan_bytes);
    ppg_buf_puts(&buf, " frames=");
    ppg_buf_u32(&buf, ppg_state.plan_frames);
    ppg_buf_puts(&buf, " busy=");
    ppg_buf_u32(&buf, ppg_state.plan_busy);
    ppg_buf_puts(&buf, " lost=");
    ppg_buf_u32(&buf, ppg_state.plan_lost);
    ppg_buf_puts(&buf, " dup=");
    ppg_buf_u32(&buf, duplicates);
    ppg_buf_puts(&buf, " stopped=");
    ppg_buf_u32(&buf, stopped ? 1u : 0u);
    ppg_buf_puts(&buf, " continuous=");
    ppg_buf_u32(&buf, ppg_state.continuous ? 1u : 0u);
    ppg_buf_puts(&buf, " reason=");
    ppg_buf_puts(&buf, reason ? reason : "unknown");
    ppg_buf_puts(&buf, " wake=");
    ppg_buf_u32(&buf, ppg_state.hold_screen ? 1u : 0u);
    ppg_buf_puts(&buf, " bg=");
    ppg_buf_i32(&buf, ppg_state.bg_rc);
    (void)ppg_send_text(ctx, &buf);
}

void ppg_send_progress(const struct canopus_context_v1 *ctx)
{
    struct ppg_text_buf buf;
    uint32_t now = ctx->time->monotonic_ms(ctx);
    uint32_t battery = ppg_system_battery_level(ctx);
    int32_t charging = ppg_system_charging(ctx);
    uint32_t active = 0u;
    uint32_t duplicates = 0u;
    uint32_t i;
    if (ppg_state.recording) {
        ppg_record_send_progress(ctx);
        return;
    }
    if (battery == CANOPUS_SYSTEM_BATTERY_UNKNOWN && ppg_state.power_valid) {
        battery = ppg_state.power_level;
    }
    for (i = 0u; i < ppg_state.topic_count; i++) {
        if (ppg_state.topics[i].active) active++;
        duplicates += ppg_state.topics[i].duplicates;
    }
    ppg_buf_init(&buf);
    ppg_buf_puts(&buf, "CAPTURE_PROGRESS capture_id=");
    ppg_buf_u32(&buf, ppg_state.capture_id);
    ppg_buf_puts(&buf, " active=");
    ppg_buf_u32(&buf, active);
    ppg_buf_puts(&buf, " opened=");
    ppg_buf_u32(&buf, ppg_state.opened_count);
    ppg_buf_puts(&buf, " topics=");
    ppg_buf_u32(&buf, ppg_state.topic_count);
    ppg_buf_puts(&buf, " bytes=");
    ppg_buf_u32(&buf, ppg_state.plan_bytes);
    ppg_buf_puts(&buf, " frames=");
    ppg_buf_u32(&buf, ppg_state.plan_frames);
    ppg_buf_puts(&buf, " busy=");
    ppg_buf_u32(&buf, ppg_state.plan_busy);
    ppg_buf_puts(&buf, " lost=");
    ppg_buf_u32(&buf, ppg_state.plan_lost);
    ppg_buf_puts(&buf, " dup=");
    ppg_buf_u32(&buf, duplicates);
    ppg_buf_puts(&buf, " battery=");
    if (battery == CANOPUS_SYSTEM_BATTERY_UNKNOWN) {
        ppg_buf_puts(&buf, "unknown");
    } else {
        ppg_buf_u32(&buf, battery);
    }
    ppg_buf_puts(&buf, " charging=");
    ppg_buf_i32(&buf, charging);
    if (ppg_state.power_valid) {
        ppg_buf_puts(&buf, " battery_state=");
        ppg_buf_i32(&buf, ppg_state.power_state);
        ppg_buf_puts(&buf, " battery_online=");
        ppg_buf_i32(&buf, ppg_state.power_online);
        ppg_buf_puts(&buf, " battery_temp_c_x10=");
        ppg_buf_i32(&buf, ppg_state.power_temp_deci_c);
        ppg_buf_puts(&buf, " battery_current_raw=");
        ppg_buf_i32(&buf, ppg_state.power_current_raw);
        ppg_buf_puts(&buf, " battery_voltage_mv=");
        ppg_buf_i32(&buf, ppg_state.power_voltage_uv / 1000);
        ppg_buf_puts(&buf, " battery_age_ms=");
        ppg_buf_u32(&buf, now - ppg_state.power_seen_ms);
    } else {
        ppg_buf_puts(&buf, " battery_current_raw=unknown");
    }
    (void)ppg_send_text(ctx, &buf);
}

void ppg_send_capture_plan(const struct canopus_context_v1 *ctx)
{
    struct ppg_text_buf buf;
    uint32_t active = 0u;
    uint32_t stale = 0u;
    uint32_t i;
    for (i = 0u; i < ppg_state.topic_count; i++) {
        if (ppg_state.topics[i].active) active++;
        stale += ppg_state.topics[i].stale_bytes;
    }
    ppg_buf_init(&buf);
    ppg_buf_puts(&buf, "CAPTURE_PLAN capture_id=");
    ppg_buf_u32(&buf, ppg_state.capture_id);
    ppg_buf_puts(&buf, " opened=");
    ppg_buf_u32(&buf, ppg_state.opened_count);
    ppg_buf_puts(&buf, " topics=");
    ppg_buf_u32(&buf, ppg_state.topic_count);
    ppg_buf_puts(&buf, " active=");
    ppg_buf_u32(&buf, active);
    ppg_buf_puts(&buf, " stale=");
    ppg_buf_u32(&buf, stale);
    ppg_buf_puts(&buf, " wake=");
    ppg_buf_u32(&buf, ppg_state.hold_screen ? 1u : 0u);
    ppg_buf_puts(&buf, " bg=");
    ppg_buf_i32(&buf, ppg_state.bg_rc);
    ppg_buf_puts(&buf, " continuous=");
    ppg_buf_u32(&buf, ppg_state.continuous ? 1u : 0u);
    (void)ppg_send_text(ctx, &buf);
}

void ppg_send_topic_error(const struct canopus_context_v1 *ctx,
                                 const struct ppg_topic *topic, int32_t rc)
{
    struct ppg_text_buf buf;
    ppg_buf_init(&buf);
    ppg_buf_puts(&buf, "CAPTURE_ERROR capture_id=");
    ppg_buf_u32(&buf, ppg_state.capture_id);
    ppg_buf_puts(&buf, " topic=");
    ppg_buf_puts(&buf, topic->name);
    ppg_buf_puts(&buf, " id=");
    ppg_buf_u32(&buf, topic->id);
    ppg_buf_puts(&buf, " path=");
    ppg_buf_puts(&buf, topic->path);
    ppg_buf_puts(&buf, " open_rc=");
    ppg_buf_i32(&buf, rc);
    (void)ppg_send_text(ctx, &buf);
}

void ppg_send_started(const struct canopus_context_v1 *ctx,
                             const struct ppg_topic *topic)
{
    struct ppg_text_buf buf;
    ppg_buf_init(&buf);
    ppg_buf_puts(&buf, "CAPTURE_STARTED capture_id=");
    ppg_buf_u32(&buf, ppg_state.capture_id);
    ppg_buf_puts(&buf, " topic=");
    ppg_buf_puts(&buf, topic->name);
    ppg_buf_puts(&buf, " id=");
    ppg_buf_u32(&buf, topic->id);
    ppg_buf_puts(&buf, " path=");
    ppg_buf_puts(&buf, topic->path);
    ppg_buf_puts(&buf, " duration_ms=");
    ppg_buf_u32(&buf, ppg_state.duration_ms);
    ppg_buf_puts(&buf, " continuous=");
    ppg_buf_u32(&buf, ppg_state.continuous ? 1u : 0u);
    ppg_buf_puts(&buf, " stale=");
    ppg_buf_u32(&buf, topic->stale_bytes);
    ppg_buf_puts(&buf, " wake=");
    ppg_buf_u32(&buf, ppg_state.hold_screen ? 1u : 0u);
    (void)ppg_send_text(ctx, &buf);
}
