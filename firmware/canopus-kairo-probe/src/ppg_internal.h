#ifndef PPG_INTERNAL_H
#define PPG_INTERNAL_H

#include "canopus_module_entry.h"

/* Shared constants */
#define PPG_MODULE_ID "kairo_probe"
#define PPG_MODULE_VERSION "0.9.0"

#define PPG_POLL_MS 10u
#define PPG_FRAME_HEADER_SIZE 32u
#define PPG_RAW_MAX (CANOPUS_CONNECT_DATA_MAX - PPG_FRAME_HEADER_SIZE)
#define PPG_CMD_MAX 480u
#define PPG_MSG_MAX 480u
#define PPG_DEFAULT_DURATION_MS 10000u
#define PPG_MIN_DURATION_MS 1000u
#define PPG_MAX_DURATION_MS 60000u
#define PPG_OPEN_FLAGS 65
#define PPG_ERR_AGAIN (-11)
#define PPG_ERR_NODATA (-61)
#define PPG_ERR_EMPTY (-1)
#define PPG_MAX_TOPICS 112u
#define PPG_MAX_SELECTABLE_TOPICS (PPG_MAX_TOPICS + 2u)
#define PPG_NAME_MAX 48u
#define PPG_PATH_MAX 96u
#define PPG_DYNAMIC_TOPIC_ID_BASE 16u
#define PPG_UORB_DIR "/dev/uorb"
#define PPG_UORB_PREFIX "sensor_"
#define PPG_UORB_PREFIX_LEN 7u
#define PPG_BATCH_TARGET 320u
#define PPG_BATCH_TIMEOUT_MS 300u
#define PPG_BATCH_MIN_SPACE 64u
#define PPG_DRAIN_MAX_READS 64u
/* Poll non-sensor uORB state nodes faster so live telemetry is not delayed
 * by the old 500 ms throttle. The owner timer already runs every 10 ms; this
 * only adds non-blocking reads/hash checks (dedup still suppresses unchanged
 * BLE frames). */
#define PPG_STATE_POLL_MS 50u
#define PPG_TX_QUEUE_LEN 24u
#define PPG_TX_RETRY_MS 5u
#define PPG_SNIOC_SET_INTERVAL UINT32_C(0x00000a81)
#define PPG_FW_NUTTX_IOCTL UINT32_C(0x0c1d01a5)
#define PPG_INTERVAL_MIN_US 1000u
#define PPG_INTERVAL_MAX_US 1000000u
#define PPG_INTERVAL_TOPIC_COUNT 4u
#define PPG_PROBE_MAX_NODES 128u
#define PPG_PROBE_OPEN_SLOTS 8u
#define PPG_PROBE_DEFAULT_MS 120000u
#define PPG_PROBE_MIN_MS 10000u
#define PPG_PROBE_MAX_MS 300000u
#define PPG_PROBE_DRAIN_MAX_READS 32u
#define PPG_PROBE_TOPIC_ID_BASE 128u
#define PPG_PROBE_FILE_NAME "probe_capture.bin"
#define PPG_PROBE_FILE_MAX_BYTES (24u * 1024u * 1024u)
#define PPG_PROBE_WRITE_BUF_SIZE 1440u
#define PPG_PROBE_REPLAY_PER_TICK 4u
#define PPG_PROBE_UNPROBED (-9999)
#define PPG_RECORD_VERSION 1u
#define PPG_RECORD_HEADER_SIZE 32u
#define PPG_RECORD_REC_HEADER_SIZE 18u
#define PPG_RECORD_FOOTER_SIZE 16u
#define PPG_RECORD_TRANSFER_HEADER_SIZE 32u
#define PPG_RECORD_TRANSFER_CHUNK (CANOPUS_CONNECT_DATA_MAX - PPG_RECORD_TRANSFER_HEADER_SIZE)
#define PPG_RECORD_DEFAULT_MS (30u * 60u * 1000u)
#define PPG_RECORD_MIN_MS 10000u
#define PPG_RECORD_MAX_MS (24u * 60u * 60u * 1000u)
#define PPG_RECORD_DEFAULT_MAX_BYTES (8u * 1024u * 1024u)
#define PPG_RECORD_MIN_MAX_BYTES (64u * 1024u)
#define PPG_RECORD_MAX_MAX_BYTES (16u * 1024u * 1024u)
#define PPG_RECORD_DEFAULT_SEGMENT_BYTES (512u * 1024u)
#define PPG_RECORD_MIN_SEGMENT_BYTES (64u * 1024u)
#define PPG_RECORD_MAX_SEGMENT_BYTES (1024u * 1024u)
#define PPG_RECORD_WRITE_BUF_SIZE 1440u
#define PPG_RECORD_SCRATCH_SIZE (PPG_RECORD_REC_HEADER_SIZE + PPG_RAW_MAX + 8u)
#define PPG_RECORD_HISTORY_SLOTS 16u
#define PPG_RECORD_NAME_MAX 32u
#define PPG_RECORD_LIST_MAX 256u
#define PPG_RECORD_REPLAY_PER_TICK 4u
#define PPG_RECORD_SYNC_INTERVAL_MS 5000u
#define PPG_RECORD_CODEC_RAW 0u
#define PPG_RECORD_CODEC_XOR_RLE 1u
#define PPG_RECORD_FAIL_NONE 0u
#define PPG_RECORD_FAIL_CAPACITY 1u
#define PPG_RECORD_FAIL_NOSPACE 2u
#define PPG_RECORD_FAIL_IO 3u

/* Canopus-generated sleep nodes. These are not kernel uORB topics: their
 * records enter the same capture queue and use MPP1 flags to select a separate
 * virtual id namespace. Layout: docs/reference/canopus-sleep-topics.md. */
#define PPG_MPP1_FLAG_CANOPUS_VIRTUAL 0x80u
#define PPG_SLEEP_RECORD_SIZE 40u
#define PPG_SLEEP_STAGE_TOPIC_ID 0xF0u
#define PPG_SLEEP_SUMMARY_TOPIC_ID 0xF1u
#define PPG_SLEEP_VIRTUAL_STAGE 1u
#define PPG_SLEEP_VIRTUAL_SUMMARY 2u

/* Live microphone streaming. Capture mono PCM16 at 16 kHz in the native
 * stream callback and let the module timer encode one 40 ms IMA ADPCM frame
 * (640 samples -> 320 bytes -> 352-byte KAU packet) at the full 16 kHz rate. */
#define PPG_AUDIO_CONFIG_RATE 16000u
#define PPG_AUDIO_SAMPLE_RATE 16000u
#define PPG_AUDIO_FRAME_MS 40u
#define PPG_AUDIO_FRAME_SAMPLES 640u
#define PPG_AUDIO_RAW_FRAME_SAMPLES 640u
#define PPG_AUDIO_ALG_CHUNK_SAMPLES 320u
#define PPG_AUDIO_PAYLOAD_SIZE 320u
#define PPG_AUDIO_HEADER_SIZE 32u
#define PPG_AUDIO_PACKET_SIZE (PPG_AUDIO_HEADER_SIZE + PPG_AUDIO_PAYLOAD_SIZE)
#define PPG_AUDIO_RING_SLOTS 24u
#define PPG_AUDIO_BACKLOG_LIMIT 12u
#define PPG_AUDIO_BACKLOG_KEEP 8u
/* Power-of-two SPSC PCM ring written by the capture callback. */
#define PPG_AUDIO_PCM_RING_SAMPLES 4096u
#define PPG_AUDIO_PCM_RING_MASK (PPG_AUDIO_PCM_RING_SAMPLES - 1u)
#define PPG_AUDIO_CODEC_IMA_ADPCM 1u

struct ppg_audio_config {
    uint16_t sample_rate;
    uint16_t frame_ms;
    uint16_t bits_per_sample;
    uint16_t channels;
    uint32_t buffer_count;
    uint8_t sample_bytes;
    uint8_t mode;
    uint8_t flag;
    uint8_t reserved0;
    uint32_t callback;
    uint32_t reserved[4];
};

struct ppg_audio_slot {
    uint8_t data[PPG_AUDIO_PACKET_SIZE];
};

/* Shared state types */
struct ppg_text_buf {
    char data[PPG_MSG_MAX];
    uint32_t len;
};

struct ppg_tx_slot {
    uint16_t len;
    uint8_t data[PPG_MSG_MAX];
};

struct ppg_topic {
    char name[PPG_NAME_MAX];
    char path[PPG_PATH_MAX];
    uint8_t id;
    uint8_t active;
    uint8_t selected;
    int32_t fd;
    int32_t last_read_rc;
    uint32_t frames;
    uint32_t bytes;
    uint32_t reads;
    uint32_t empty;
    uint32_t errors;
    uint32_t busy;
    uint32_t lost;
    uint32_t stale_bytes;
    uint16_t batch_len;
    uint16_t batch_target;
    uint16_t batch_timeout_ms;
    uint32_t batch_started_ms;
    uint8_t read_announced;
    uint32_t last_poll_ms;
    uint32_t dedup_hash_a;
    uint32_t dedup_hash_b;
    uint32_t duplicates;
    uint16_t poll_interval_ms;
    uint16_t dedup_len;
    uint8_t dedup_valid;
    uint8_t deduplicate;
    uint8_t virtual_kind;
    uint8_t batch[PPG_BATCH_TARGET];
};

struct ppg_probe_node {
    char name[PPG_NAME_MAX];
    uint8_t id;
    int32_t fd;
    int32_t open_rc;
    uint32_t reads;
    uint32_t bytes;
    uint32_t stale_bytes;
    uint32_t errors;
    uint8_t reported;
};

struct ppg_record_history {
    uint8_t valid;
    uint8_t len;
    uint8_t topic_id;
    uint8_t frame_flags;
    uint8_t data[PPG_RAW_MAX];
};

struct ppg_state {
    const struct canopus_context_v1 *ctx;
    struct ppg_topic topics[PPG_MAX_SELECTABLE_TOPICS];
    struct ppg_probe_node probe_nodes[PPG_PROBE_MAX_NODES];
    struct ppg_tx_slot txq[PPG_TX_QUEUE_LEN];
    uint32_t topic_count;
    uint32_t opened_count;
    uint32_t tx_head;
    uint32_t tx_tail;
    uint32_t tx_count;
    int32_t timer_id;
    int32_t wake_lock;
    int32_t device_wake_lock;
    int32_t audio_wake_lock;
    int32_t bg_rc;
    uint32_t seq;
    uint32_t capture_id;
    uint32_t duration_ms;
    uint32_t started_ms;
    uint32_t last_progress_ms;
    uint32_t next_topic;
    uint32_t pending_topic;
    uint32_t pending_payload_len;
    uint32_t pending_len;
    uint32_t plan_frames;
    uint32_t plan_bytes;
    uint32_t plan_busy;
    uint32_t plan_lost;
    uint32_t probe_node_count;
    uint32_t probe_started_ms;
    uint32_t probe_duration_ms;
    uint32_t probe_batch_ms;
    uint32_t probe_batch_deadline_ms;
    uint32_t probe_batch_index;
    uint32_t probe_total_batches;
    uint32_t probe_completed;
    uint32_t probe_opened_total;
    uint32_t probe_data_total;
    uint32_t probe_bytes_total;
    uint32_t probe_last_progress_ms;
    uint32_t probe_file_bytes;
    uint32_t probe_file_frames;
    uint32_t probe_replay_bytes;
    uint32_t probe_replay_frames;
    uint32_t probe_replay_last_progress_ms;
    uint32_t record_capture_id;
    uint32_t record_duration_ms;
    uint32_t record_max_bytes;
    uint32_t record_segment_bytes_limit;
    uint32_t record_started_ms;
    uint32_t record_total_bytes;
    uint32_t record_raw_bytes;
    uint32_t record_frames;
    uint32_t record_segment_index;
    uint32_t record_segment_bytes;
    uint32_t record_segment_frames;
    uint32_t record_segment_raw_bytes;
    uint32_t record_segment_start_ms;
    uint32_t record_last_frame_ms;
    uint32_t record_last_sync_ms;
    uint32_t record_replay_bytes;
    uint32_t record_replay_total_bytes;
    uint32_t record_replay_file_bytes;
    uint32_t record_replay_offset;
    uint32_t record_replay_files;
    uint32_t record_replay_last_progress_ms;
    uint32_t record_replay_capture_id;
    uint16_t record_replay_segment;
    uint16_t record_write_len;
    uint16_t record_replay_pending_len;
    int32_t probe_file_fd;
    int32_t probe_replay_fd;
    int32_t record_fd;
    int32_t record_replay_fd;
    uint16_t probe_write_len;
    uint16_t probe_replay_pending_len;
    char record_file[PPG_RECORD_NAME_MAX];
    char record_replay_file[PPG_RECORD_NAME_MAX];
    struct ppg_record_history record_history[PPG_RECORD_HISTORY_SLOTS];
    int32_t power_state;
    int32_t power_online;
    int32_t power_temp_deci_c;
    int32_t power_current_raw;
    int32_t power_voltage_uv;
    uint32_t power_level;
    uint32_t power_seen_ms;
    uint8_t pending_frame[PPG_MSG_MAX];
    uint8_t probe_write_buf[PPG_PROBE_WRITE_BUF_SIZE];
    uint8_t record_write_buf[PPG_RECORD_WRITE_BUF_SIZE];
    uint8_t record_scratch[PPG_RECORD_SCRATCH_SIZE];
    uint8_t capturing;
    uint8_t continuous;
    uint8_t power_valid;
    uint8_t hold_screen;
    uint8_t selected_only;
    uint8_t discovery_fallback;
    uint8_t pending_valid;
    uint8_t timer_running;
    uint8_t probing;
    uint8_t replaying;
    uint8_t recording;
    uint8_t record_replaying;
    uint8_t record_replay_by_capture;
    uint8_t record_failure;
    /* Live microphone stream. Keep ring indices naturally aligned so the
     * capture callback can publish samples without disabling interrupts. */
    struct ppg_audio_slot audio_ring[PPG_AUDIO_RING_SLOTS];
    int16_t audio_pcm_ring[PPG_AUDIO_PCM_RING_SAMPLES];
    int16_t audio_alg_buf[960];
    int16_t audio_frame_pcm[PPG_AUDIO_FRAME_SAMPLES];
    int32_t audio_handle;
    uint32_t audio_stream_id;
    uint32_t audio_seq;
    uint32_t audio_packets;
    uint32_t audio_bytes;
    uint32_t audio_dropped;
    uint32_t audio_cb_calls;
    uint32_t audio_cb_bytes;
    uint32_t audio_cb_max_bytes;
    uint32_t audio_tx_busy;
    uint32_t audio_pcm_dropped;
    int32_t audio_pred;
    int32_t audio_index;
    volatile uint32_t audio_pcm_head;
    volatile uint32_t audio_pcm_tail;
    uint32_t audio_head;
    uint32_t audio_tail;
    uint8_t audio_active;
};

int ppg_handle_device_command(const struct canopus_context_v1 *ctx, const char *cmd);
void ppg_device_activate(const struct canopus_context_v1 *ctx);
void ppg_device_tick(const struct canopus_context_v1 *ctx);
void ppg_device_cleanup(const struct canopus_context_v1 *ctx);
void ppg_device_send_ui_event(const struct canopus_context_v1 *ctx,
                              uint8_t template_id, uint32_t event_id);

/* ppg_ui_doc.c */
#define PPG_UI_DOC_MAX 2048u
#define PPG_UI_FILL_MAX 512u
#define PPG_UI_FILL_VALUE_MAX 255u
#define PPG_UI_FILL_KEY_MAX 24u
#define PPG_UI_MAX_PAGES 4u
#define PPG_UI_MAX_TOTAL_NODES 28u
#define PPG_UI_ACTION_BACK 0u
#define PPG_UI_ACTION_CLOSE 1u
#define PPG_UI_ACTION_VIBRATE 2u
#define PPG_UI_ACTION_PAGE 3u
#define PPG_UI_ACTION_EMIT 4u
#define PPG_UI_STATE_NONE 0u
#define PPG_UI_STATE_SWITCH 1u
#define PPG_UI_STATE_TILE 2u
#define PPG_UI_STATE_MAX 32u

struct ppg_ui_action_meta {
    uint8_t kind;
    uint8_t page;
    uint8_t vibrate;
    uint8_t state_kind;
    char state_key[PPG_UI_FILL_KEY_MAX + 1u];
    uint32_t emit_id;
};

struct ppg_ui_state_entry {
    uint8_t used;
    uint8_t id;
    uint8_t value;
    uint32_t used_at;
    char key[PPG_UI_FILL_KEY_MAX + 1u];
};

int ppg_ui_validate_document(const uint8_t *doc, uint32_t len,
                             uint32_t expected_id, uint8_t *out_persist,
                             uint8_t *out_pages);
int ppg_ui_validate_fill(const uint8_t *doc, uint32_t len);
/* Reads a boolean fill value by key. Returns 1 only for a boolean value. */
int ppg_ui_fill_bool_value(const uint8_t *doc, uint32_t len, const char *key,
                           uint8_t *out_value);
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
                               uint8_t *out_node_count);

/* ppg_notify_page.c */
void ppg_notify_page_activate(const struct canopus_context_v1 *ctx);
void ppg_notify_page_request(const struct canopus_context_v1 *ctx,
                             uint8_t template_id);
void ppg_notify_page_tick(const struct canopus_context_v1 *ctx);
void ppg_notify_page_cleanup(const struct canopus_context_v1 *ctx);
int ppg_notify_page_has_template(const struct canopus_context_v1 *ctx,
                                 uint32_t template_id);
int ppg_notify_page_on_connect(const struct canopus_context_v1 *ctx,
                               uint32_t kind, const void *data, uint32_t len);
int32_t ppg_notify_page_publish_stage(const struct canopus_context_v1 *ctx,
                                      uint32_t stage);

extern struct ppg_state ppg_state;
extern const char *const ppg_interval_keys[PPG_INTERVAL_TOPIC_COUNT];

/* ppg_util.c */
uint32_t ppg_strlen(const char *text);
int ppg_streq(const char *left, const char *right);
int ppg_strneq(const char *left, const char *right, uint32_t len);
int ppg_starts_with(const char *text, const char *prefix);
void ppg_copy_string(char *dst, uint32_t dst_size, const char *src);
void ppg_copy_bytes(void *dst, const void *src, uint32_t len);
void ppg_copy_printable(char *dst, uint32_t dst_size, const char *src);
void ppg_copy_token(char *dst, uint32_t dst_size, const char *src);
void ppg_buf_init(struct ppg_text_buf *buf);
void ppg_buf_char(struct ppg_text_buf *buf, char value);
void ppg_buf_puts(struct ppg_text_buf *buf, const char *text);
void ppg_buf_u32(struct ppg_text_buf *buf, uint32_t value);
void ppg_buf_i32(struct ppg_text_buf *buf, int32_t value);
int ppg_token_slice(const char *cmd,
                    const char *key,
                    uint32_t *start,
                    uint32_t *length);
int ppg_parse_u32(const char *cmd, const char *key, uint32_t *out);
int ppg_uorb_open(const char *path);
int ppg_uorb_set_interval(int fd, uint32_t interval_us);
void ppg_put_u16(uint8_t *target, uint16_t value);
void ppg_put_u32(uint8_t *target, uint32_t value);
uint16_t ppg_get_u16(const uint8_t *source);
uint32_t ppg_get_u32(const uint8_t *source);
uint64_t ppg_get_u64(const uint8_t *source);
int32_t ppg_get_i32(const uint8_t *source);
void ppg_put_u64(uint8_t *target, uint64_t value);
uint32_t ppg_crc32_update(uint32_t crc, const uint8_t *data, uint32_t len);
uint32_t ppg_crc32_bytes(const uint8_t *data, uint32_t len);

/* ppg_tx.c */
int32_t ppg_tx_drain(const struct canopus_context_v1 *ctx);
void ppg_tx_flush(const struct canopus_context_v1 *ctx, uint32_t attempts);
int32_t ppg_send_text(const struct canopus_context_v1 *ctx,
                      const struct ppg_text_buf *buf);
void ppg_send_error(const struct canopus_context_v1 *ctx, const char *code);
uint32_t ppg_time_service_version(const struct canopus_context_v1 *ctx);
void ppg_send_timer_error(const struct canopus_context_v1 *ctx,
                          const char *stage,
                          int32_t rc,
                          int32_t timer_id,
                          int32_t background_rc);
void ppg_send_ready(const struct canopus_context_v1 *ctx);

/* ppg_topics.c */
void ppg_topic_path_for(const char *name, char *path, uint32_t path_size);
int ppg_parse_topic_token(const char *cmd, char *out, uint32_t out_size);
uint32_t ppg_selected_count(void);
void ppg_select_all_topics(void);
int ppg_parse_topic_selection(const char *cmd, uint32_t *selected_count);
int ppg_parse_topic_mask(const char *cmd, uint32_t *selected_count);
void ppg_close_topics(void);
void ppg_reset_topics(void);
uint8_t ppg_known_id(const char *name, int *found);
void ppg_add_topic(const char *name, const char *path, uint8_t id);
int ppg_topic_exists(const char *name);
void ppg_add_known_fallback(void);
uint32_t ppg_service_version(const struct canopus_context_v1 *ctx, uint32_t group);
uint32_t ppg_system_battery_level(const struct canopus_context_v1 *ctx);
int32_t ppg_system_charging(const struct canopus_context_v1 *ctx);
int ppg_open_topic(const struct canopus_context_v1 *ctx, struct ppg_topic *topic);
void ppg_apply_intervals(const struct canopus_context_v1 *ctx,
                         const uint32_t intervals_us[PPG_INTERVAL_TOPIC_COUNT]);
int ppg_find_topic(const char *name);
uint8_t ppg_sleep_topic_kind(const char *name);
void ppg_sleep_add_topics(void);
void ppg_sleep_reset(void);
void ppg_sleep_open(const struct canopus_context_v1 *ctx, uint8_t kind);
int32_t ppg_sleep_read(const struct canopus_context_v1 *ctx,
                       uint8_t kind,
                       uint8_t *out,
                       uint32_t capacity);

/* ppg_discovery.c */
int ppg_is_aux_topic(const char *name);
int ppg_discover_topics(const struct canopus_context_v1 *ctx,
                        int announce,
                        int *used_fallback);
void ppg_announce_topics(const struct canopus_context_v1 *ctx);

/* ppg_report.c */
void ppg_send_topic_summary(const struct canopus_context_v1 *ctx,
                            const struct ppg_topic *topic,
                            int stopped);
void ppg_send_plan_done(const struct canopus_context_v1 *ctx,
                        int stopped,
                        const char *reason);
void ppg_send_progress(const struct canopus_context_v1 *ctx);
void ppg_send_capture_plan(const struct canopus_context_v1 *ctx);
void ppg_send_topic_error(const struct canopus_context_v1 *ctx,
                          const struct ppg_topic *topic,
                          int32_t rc);
void ppg_send_started(const struct canopus_context_v1 *ctx,
                      const struct ppg_topic *topic);

/* ppg_capture.c */
void ppg_build_frame_from(uint32_t seq,
                          uint32_t device_ms,
                          uint8_t topic_id,
                          const uint8_t *payload,
                          uint32_t payload_len);
void ppg_build_virtual_frame_from(uint32_t seq,
                                  uint32_t device_ms,
                                  uint8_t topic_id,
                                  const uint8_t *payload,
                                  uint32_t payload_len);
void ppg_release_wake_lock(void);
void ppg_acquire_wake_lock(void);
void ppg_stop_timer(void);
void ppg_finish_plan(const struct canopus_context_v1 *ctx,
                     int stopped,
                     const char *reason,
                     int notify);
int ppg_ensure_timer(const struct canopus_context_v1 *ctx,
                     const char **stage,
                     int32_t *background_rc);
void ppg_start_capture(const struct canopus_context_v1 *ctx,
                       int open_all,
                       uint32_t topic_index,
                       uint32_t duration_ms,
                       uint32_t capture_id,
                       const uint32_t intervals_us[PPG_INTERVAL_TOPIC_COUNT],
                       int continuous,
                       int hold_screen,
                       int record_mode);

/* ppg_probe_mode.c */
void ppg_probe_reset_nodes(void);
int ppg_probe_fs_read_exact(const struct canopus_context_v1 *ctx,
                            int32_t fd,
                            uint8_t *data,
                            uint32_t len,
                            int allow_eof);
void ppg_probe_finish_capture(const struct canopus_context_v1 *ctx,
                              int stopped,
                              const char *reason,
                              int notify);
void ppg_probe_tick(const struct canopus_context_v1 *ctx, uint32_t now);
void ppg_start_probe(const struct canopus_context_v1 *ctx,
                     uint32_t duration_ms,
                     uint32_t capture_id,
                     int hold_screen);

/* ppg_probe_replay.c */
void ppg_probe_stop_replay(const struct canopus_context_v1 *ctx, const char *reason);
int ppg_probe_start_replay(const struct canopus_context_v1 *ctx);
void ppg_probe_replay_tick(const struct canopus_context_v1 *ctx, uint32_t now);

/* ppg_record.c */
int ppg_record_fs_ready(const struct canopus_context_v1 *ctx);
const char *ppg_record_failure_reason(void);
void ppg_record_reset_history(void);
int ppg_record_header_valid(const uint8_t *header);
int ppg_record_footer_valid(const uint8_t *footer);
int32_t ppg_record_open_segment(const struct canopus_context_v1 *ctx,
                                uint32_t start_ms);
int ppg_record_store_frame(const struct canopus_context_v1 *ctx, uint32_t frame_ms);
int ppg_record_sync_if_due(const struct canopus_context_v1 *ctx, uint32_t now);
void ppg_record_send_progress(const struct canopus_context_v1 *ctx);
void ppg_record_finish(const struct canopus_context_v1 *ctx,
                       int stopped,
                       const char *reason,
                       int notify);
void ppg_start_record( const struct canopus_context_v1 *ctx,
                      uint32_t duration_ms,
                      uint32_t max_bytes,
                      uint32_t segment_bytes,
                      uint32_t capture_id,
                      const uint32_t intervals_us[PPG_INTERVAL_TOPIC_COUNT],
                      int hold_screen);

/* ppg_record_files.c */
void ppg_record_file_name(uint32_t capture_id,
                          uint32_t segment,
                          char *out,
                          uint32_t out_size);
int ppg_record_parse_name(const char *name, uint32_t *capture_id, uint32_t *segment);
void ppg_record_list(const struct canopus_context_v1 *ctx);
void ppg_record_delete(const struct canopus_context_v1 *ctx, const char *cmd);

/* ppg_record_replay.c */
void ppg_record_stop_replay(const struct canopus_context_v1 *ctx, const char *reason);
void ppg_record_start_replay(const struct canopus_context_v1 *ctx,
                             uint32_t capture_id,
                             const char *file_name);
void ppg_record_replay_tick(const struct canopus_context_v1 *ctx, uint32_t now);

/* ppg_audio.c */
void ppg_audio_reset(void);
void ppg_audio_cleanup(const struct canopus_context_v1 *ctx);
void ppg_audio_tick(const struct canopus_context_v1 *ctx);
int ppg_audio_command(const struct canopus_context_v1 *ctx, const char *cmd);
void ppg_audio_status_fields(struct ppg_text_buf *buf);

/* ppg_command.c */
void ppg_on_connect(const struct canopus_context_v1 *ctx,
                    uint32_t kind,
                    const void *data,
                    uint32_t len,
                    void *user_data);

#endif /* PPG_INTERNAL_H */
