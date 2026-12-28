package com.kairo.node;

import java.io.BufferedInputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.Comparator;
import java.util.HashMap;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.TreeMap;
import java.util.zip.CRC32;

/**
 * Pure-Java reader for CAP1 offline captures. It extracts and summarizes only
 * sensor layouts that are already confirmed in docs/reference/uorb-node-catalog.md, and
 * keeps the chart payload small enough to cross the NSH bridge.
 */
public final class Cap1Analyzer {
    private static final int LOG_HEADER_SIZE = 16;
    private static final int FRAME_HEADER_SIZE = 32;
    private static final int MAX_MESSAGE = 480;
    private static final int CHART_BUCKETS = 160;
    private static final int FLAG_CANOPUS_VIRTUAL = 0x80;
    private static final int VIRTUAL_TOPIC_SLEEP_STAGE = 0xF0;
    private static final int VIRTUAL_TOPIC_SLEEP_SUMMARY = 0xF1;
    private static final int SLEEP_RECORD_SIZE = 40;
    private static final int SLEEP_RECORD_VERSION = 1;
    private static final int SLEEP_MAX_SLOTS = 1800;
    private static final int SLEEP_MAX_FINAL_INTERVALS = 120;
    private static final long SLEEP_SLOT_MS = 30_000L;
    private static final long SLEEP_MIN_UTC_MS = 1_577_836_800_000L;
    private static final long SLEEP_MAX_UTC_MS = 4_102_444_800_000L;

    private Cap1Analyzer() {}

    private static final class Frame {
        final long captureId;
        final long seq;
        final int topicId;
        final int flags;
        final long deviceMs;
        final long receivedUnixMs;
        final boolean crcOk;
        final byte[] payload;

        Frame(long captureId, long seq, int topicId, int flags, long deviceMs,
              long receivedUnixMs, boolean crcOk, byte[] payload) {
            this.captureId = captureId;
            this.seq = seq;
            this.topicId = topicId;
            this.flags = flags;
            this.deviceMs = deviceMs;
            this.receivedUnixMs = receivedUnixMs;
            this.crcOk = crcOk;
            this.payload = payload;
        }
    }

    private static final class Series {
        final String name;
        final List<double[]> points = new ArrayList<>();
        double min = Double.POSITIVE_INFINITY;
        double max = Double.NEGATIVE_INFINITY;
        boolean nonZero;

        Series(String name) { this.name = name; }

        void add(double timeMs, double value) {
            if (!Double.isFinite(timeMs) || !Double.isFinite(value)) return;
            points.add(new double[]{timeMs, value});
            if (value < min) min = value;
            if (value > max) max = value;
            if (value != 0) nonZero = true;
        }
    }

    private static final class Chart {
        final String id;
        final String title;
        final String subtitle;
        final boolean step;
        final List<Series> series; // source points, finalized in toMap

        Chart(String id, String title, String subtitle, boolean step, List<Series> series) {
            this.id = id;
            this.title = title;
            this.subtitle = subtitle;
            this.step = step;
            this.series = series;
        }
    }

    private static final class Timed {
        final double timeMs;
        final double[] values;
        Timed(double timeMs, double[] values) {
            this.timeMs = timeMs;
            this.values = values;
        }
    }

    private static final class Context {
        final List<Chart> charts = new ArrayList<>();
        final Map<String, List<String[]>> sections = new LinkedHashMap<>();
        final List<String[]> sensorStats = new ArrayList<>();
        final Set<String> supportedTopics = new HashSet<>();
        final SleepAnalysis sleep = new SleepAnalysis();

        void addChart(Chart chart) {
            boolean any = false;
            for (Series s : chart.series) if (!s.points.isEmpty()) any = true;
            if (any) charts.add(chart);
        }

        void section(String title) {
            if (!sections.containsKey(title)) sections.put(title, new ArrayList<>());
        }

        void item(String section, String label, String value) {
            section(section);
            sections.get(section).add(new String[]{label, value});
        }
    }

    public static Map<String, Object> analyze(File file) throws IOException {
        Context ctx = new Context();
        List<Frame> frames = new ArrayList<>();
        Map<Integer, String> nodes = new HashMap<>();
        long textRecords = 0;
        long binaryRecords = 0;
        long unparsedBinary = 0;
        long truncatedBytes = 0;
        long totalRecords = 0;
        long receivedFirst = 0;
        long receivedLast = 0;

        try (InputStream in = new BufferedInputStream(new FileInputStream(file), 64 * 1024)) {
            byte[] header = new byte[LOG_HEADER_SIZE];
            while (true) {
                int got = readUpTo(in, header, 0, header.length);
                if (got <= 0) break;
                if (got < header.length) {
                    truncatedBytes += got;
                    break;
                }
                if (header[0] != 'C' || header[1] != 'A' || header[2] != 'P' || header[3] != '1') {
                    throw new IllegalArgumentException("不是有效的 CAP1 文件：记录头魔数不匹配");
                }
                int kind = header[4] & 0xff;
                if (kind != 1 && kind != 2) {
                    throw new IllegalArgumentException("CAP1 记录类型无效：" + kind);
                }
                int deviceLen = header[5] & 0xff;
                int payloadLen = (header[6] & 0xff) | ((header[7] & 0xff) << 8);
                long receivedUnixMs = u64(header, 8);
                if (deviceLen > 0) skipFully(in, deviceLen);
                byte[] payload = new byte[payloadLen];
                int pg = readUpTo(in, payload, 0, payloadLen);
                if (pg < payloadLen) {
                    truncatedBytes += pg;
                    break;
                }
                totalRecords++;
                if (receivedFirst == 0) receivedFirst = receivedUnixMs;
                receivedLast = receivedUnixMs;
                if (kind == 1) {
                    textRecords++;
                    parseNodeText(new String(payload, StandardCharsets.UTF_8), nodes);
                } else {
                    binaryRecords++;
                    Frame frame = parseFrame(payload, receivedUnixMs);
                    if (frame == null) {
                        unparsedBinary++;
                    } else {
                        frames.add(frame);
                    }
                }
            }
        }

        if (frames.isEmpty()) {
            throw new IllegalArgumentException("文件中没有可识别的 MPP1 传感器帧");
        }

        // Resolve topic names after all text records are known.
        Map<String, List<Frame>> byTopic = new LinkedHashMap<>();
        for (Frame frame : frames) {
            String name = resolveTopicName(frame, nodes);
            List<Frame> list = byTopic.get(name);
            if (list == null) {
                list = new ArrayList<>();
                byTopic.put(name, list);
            }
            list.add(frame);
        }
        for (List<Frame> list : byTopic.values()) {
            Collections.sort(list, new Comparator<Frame>() {
                @Override public int compare(Frame a, Frame b) {
                    return Long.compare(a.seq, b.seq);
                }
            });
        }

        // Capture statistics.
        Map<Long, Long> captureCounts = new TreeMap<>();
        Map<Long, Set<Long>> captureSeqs = new LinkedHashMap<>();
        Map<Long, Long> captureMaxSeq = new HashMap<>();
        long crcErrors = 0;
        for (Frame frame : frames) {
            if (!frame.crcOk) crcErrors++;
            Long c = captureCounts.get(frame.captureId);
            captureCounts.put(frame.captureId, c == null ? 1L : c + 1L);
            Set<Long> seen = captureSeqs.get(frame.captureId);
            if (seen == null) {
                seen = new HashSet<>();
                captureSeqs.put(frame.captureId, seen);
            }
            seen.add(frame.seq);
            Long max = captureMaxSeq.get(frame.captureId);
            if (max == null || frame.seq > max) captureMaxSeq.put(frame.captureId, frame.seq);
        }
        long duplicateSeqs = 0;
        long missingSeqs = 0;
        for (Map.Entry<Long, Long> entry : captureCounts.entrySet()) {
            long captureId = entry.getKey();
            long distinct = captureSeqs.get(captureId).size();
            duplicateSeqs += entry.getValue() - distinct;
            long max = captureMaxSeq.get(captureId);
            missingSeqs += Math.max(0, max + 1 - distinct);
        }
        long totalSamples = 0;

        // Confirmed sensor decoders.
        totalSamples += parseSleepVirtual(ctx, byTopic);
        totalSamples += parseSleepEvents(ctx, byTopic.get("algo_sleep0"));
        totalSamples += parseHrv(ctx, byTopic.get("algo_hrv1"));
        totalSamples += parseAf(ctx, byTopic.get("algo_af0"));
        totalSamples += parseOsahs(ctx, byTopic.get("algo_osahs0"));
        totalSamples += parseActigraphy(ctx, byTopic.get("algo_actigraphy0"));
        totalSamples += parseVitality(ctx, byTopic.get("algo_vitality0"));
        totalSamples += parseDailyReport(ctx, byTopic.get("daily_report0"));
        totalSamples += parseWristTilt(ctx, byTopic.get("algo_wrist_tilt0"));
        totalSamples += parsePedometer(ctx, byTopic.get("algo_pedometer0"));
        totalSamples += parseStressResult(ctx, byTopic.get("algo_stress1"));
        totalSamples += parseHeartRateSummary(ctx, byTopic.get("topic_data_hr0"));
        totalSamples += parseVigor(ctx, byTopic.get("topic_data_vigor0"));
        totalSamples += parseSpo2(ctx, byTopic.get("topic_data_spo20"));
        totalSamples += parseStress(ctx, byTopic.get("topic_data_stress0"));
        totalSamples += parseHeartRate(ctx, byTopic);
        totalSamples += parseBattery(ctx, byTopic.get("battery_state0"));
        totalSamples += parseBoardTemp(ctx, byTopic.get("board_temp0"));
        totalSamples += parseScreen(ctx, byTopic.get("screen_status0"));
        totalSamples += parseOffBody(ctx, byTopic.get("algo_off_body0"));
        totalSamples += parseMag(ctx, byTopic.get("mag0"));
        totalSamples += parseAccelGyro(ctx, byTopic.get("accel0"), "accel0", "加速度计 accel0", "m/s²");
        totalSamples += parseAccelGyro(ctx, byTopic.get("gyro0"), "gyro0", "陀螺仪 gyro0", "rad/s");
        totalSamples += parseLight(ctx, byTopic.get("light0"));
        for (String ppgName : new String[]{"ppgq0", "ppgq1", "ppgq2", "ppgq3"}) {
            totalSamples += parsePpg(ctx, ppgName, byTopic.get(ppgName));
        }

        // Any present topic not decoded above is listed in one muted line.
        List<String> unavailable = new ArrayList<>();
        for (Map.Entry<String, List<Frame>> entry : byTopic.entrySet()) {
            String name = entry.getKey();
            if (ctx.supportedTopics.contains(name)) continue;
            unavailable.add(name + "（" + unavailableReason(name) + "）");
        }

        Map<String, Object> out = new LinkedHashMap<>();
        out.put("fileName", file.getName());
        out.put("fileSize", file.length());

        List<Object> summary = new ArrayList<>();
        List<String[]> overview = new ArrayList<>();
        overview.add(new String[]{"文件名", file.getName()});
        overview.add(new String[]{"大小", formatBytes(file.length())});
        List<String> captureIds = new ArrayList<>();
        for (Long id : captureCounts.keySet()) captureIds.add(String.valueOf(id));
        overview.add(new String[]{"捕获 ID", join(captureIds, "、")});
        overview.add(new String[]{"记录", formatCount(totalRecords) + "（文本 " + textRecords
                + " / 二进制 " + binaryRecords + "）"});
        overview.add(new String[]{"传感器帧", formatCount(frames.size())});
        overview.add(new String[]{"可解析样本", formatCount(totalSamples)});
        overview.add(new String[]{"CRC 错误", formatCount(crcErrors)});
        overview.add(new String[]{"丢失序号", formatCount(missingSeqs)});
        overview.add(new String[]{"重复序号", formatCount(duplicateSeqs)});
        overview.add(new String[]{"无法解析的二进制帧", formatCount(unparsedBinary)});
        if (truncatedBytes > 0) {
            overview.add(new String[]{"截断尾部", formatCount(truncatedBytes) + " B"});
        }
        if (receivedFirst > 0) {
            java.text.SimpleDateFormat fmt = new java.text.SimpleDateFormat(
                    "yyyy-MM-dd HH:mm:ss", Locale.getDefault());
            overview.add(new String[]{"保存时间", fmt.format(new java.util.Date(receivedFirst))});
        }
        summary.add(sectionMap("文件概览", overview));
        if (!ctx.sensorStats.isEmpty()) {
            summary.add(sectionMap("传感器采样", ctx.sensorStats));
        }
        for (Map.Entry<String, List<String[]>> entry : ctx.sections.entrySet()) {
            summary.add(sectionMap(entry.getKey(), entry.getValue()));
        }
        out.put("summary", summary);
        out.put("unavailable", unavailable);

        List<Object> charts = new ArrayList<>();
        for (Chart chart : ctx.charts) {
            Map<String, Object> cm = new LinkedHashMap<>();
            cm.put("id", chart.id);
            cm.put("title", chart.title);
            cm.put("subtitle", chart.subtitle);
            cm.put("step", chart.step);
            charts.add(cm);
            List<Object> seriesOut = new ArrayList<>();
            cm.put("series", seriesOut);
            double minT = Double.POSITIVE_INFINITY;
            double maxT = Double.NEGATIVE_INFINITY;
            List<Series> valid = new ArrayList<>();
            for (Series s : chart.series) {
                if (s.points.isEmpty()) continue;
                valid.add(s);
                for (double[] p : s.points) {
                    if (p[0] < minT) minT = p[0];
                    if (p[0] > maxT) maxT = p[0];
                }
            }
            if (minT == maxT) maxT = minT + 1000.0;
            double span = maxT - minT;
            for (Series s : valid) {
                List<double[]> reduced = decimate(s.points);
                Map<String, Object> sm = new LinkedHashMap<>();
                sm.put("name", s.name);
                sm.put("min", round(s.min, 4));
                sm.put("max", round(s.max, 4));
                List<double[]> points = new ArrayList<>(reduced.size());
                for (double[] p : reduced) {
                    points.add(new double[]{
                            round((p[0] - minT) / 1000.0, 3),
                            round(p[1], 4)
                    });
                }
                sm.put("points", points);
                seriesOut.add(sm);
            }
            cm.put("durationSec", round(span / 1000.0, 3));
        }
        out.put("charts", charts);
        out.put("sleep", sleepMap(ctx.sleep));
        return out;
    }

    private static Map<String, Object> sectionMap(String title, List<String[]> items) {
        Map<String, Object> m = new LinkedHashMap<>();
        m.put("title", title);
        List<Object> list = new ArrayList<>();
        for (String[] item : items) {
            Map<String, Object> im = new LinkedHashMap<>();
            im.put("label", item[0]);
            im.put("value", item[1]);
            list.add(im);
        }
        m.put("items", list);
        return m;
    }

    // ---- Sleep virtual-node state ---------------------------------------

    private static final class SleepInterval {
        final int stage;
        final long startMs;
        final long endMs;

        SleepInterval(int stage, long startMs, long endMs) {
            this.stage = stage;
            this.startMs = startMs;
            this.endMs = endMs;
        }
    }

    private static final class SleepStats {
        long totalSpanMs;
        long recordedDurationMs;
        long unrecordedDurationMs;
        long awakeDurationMs;
        long sleepSpanMs;
        long sleepDurationMs;
        long[] stageDurationsMs = new long[4];
        double[] stagePercentages = new double[4];
    }

    private static final class SleepSession {
        final long sessionId;
        final long revision;
        final long startMs;
        final long endMs;
        final List<SleepInterval> intervals;
        final SleepStats stats;

        SleepSession(long sessionId, long revision, long startMs, long endMs,
                     List<SleepInterval> intervals, SleepStats stats) {
            this.sessionId = sessionId;
            this.revision = revision;
            this.startMs = startMs;
            this.endMs = endMs;
            this.intervals = intervals;
            this.stats = stats;
        }
    }

    private static final class SleepCandidate {
        final long sessionId;
        final long revision;
        final int count;
        final long startMs;
        final long endMs;
        final List<SleepInterval> intervals = new ArrayList<>();

        SleepCandidate(long sessionId, long revision, int count, long startMs, long endMs) {
            this.sessionId = sessionId;
            this.revision = revision;
            this.count = count;
            this.startMs = startMs;
            this.endMs = endMs;
        }
    }

    private static final class SleepObservation {
        final long slotStartMs;
        int stage;
        int revisions;
        boolean backfill;
        long observedMs;

        SleepObservation(long slotStartMs, int stage, boolean backfill, long observedMs) {
            this.slotStartMs = slotStartMs;
            this.stage = stage;
            this.backfill = backfill;
            this.observedMs = observedMs;
        }
    }

    private static final class StageSession {
        final long sessionId;
        boolean active = true;
        final TreeMap<Long, SleepObservation> slots = new TreeMap<>();
        int revisions;
        long latestObservedMs;

        StageSession(long sessionId) {
            this.sessionId = sessionId;
        }
    }

    private static final class SleepAnalysis {
        final Map<Long, StageSession> realtime = new LinkedHashMap<>();
        final Map<Long, SleepSession> finalSessions = new HashMap<>();
        final Map<Long, Long> highestRevision = new HashMap<>();
        final Map<Long, Map<String, Object>> reports = new TreeMap<>();
        SleepCandidate candidate;
        int errors;
        String lastError;

        void fail(String message) {
            errors++;
            lastError = message;
        }
    }

    private static final class ParsedStageRecord {
        int kind;
        int stage;
        boolean backfill;
        long sessionId;
        int slotIndex;
        long slotStartMs;
        long observedMs;
    }

    private static final class ParsedSummaryRecord {
        int kind;
        int stage;
        int indexOrCount;
        long revision;
        long sessionId;
        long startMs;
        long endMs;
    }

    private static final class DailySample {
        long timeMs;
        int steps;
        int activeCalories;
        int totalCalories;
        int currentHr;
        int restingHr;
        long maxHrTs;
        long minHrTs;
        int avgHr;
        int maxHr;
        int minHr;
        int avgStress;
        int maxStress;
        int minStress;
        int standHours;
        int currentSpo2;
        int avgSpo2;
        long maxSpo2Ts;
        long minSpo2Ts;
        int maxSpo2;
        int minSpo2;
        int lowVitality;
        int moderateVitality;
        int highVitality;
        int sevenDayVitality;
        int adviceFlag;
        int adviceMinutes;
        int lowMinutes;
        int moderateMinutes;
        int highMinutes;
        int trainingDayRaw;
        int trainingWeekRaw;
        int trainingAdvanceRaw;
    }

    private static Map<String, Object> sleepMap(SleepAnalysis analysis) {
        Map<String, Object> out = new LinkedHashMap<>();
        List<StageSession> realtime = new ArrayList<>(analysis.realtime.values());
        Collections.sort(realtime, new Comparator<StageSession>() {
            @Override public int compare(StageSession a, StageSession b) {
                long aStart = a.slots.isEmpty() ? Long.MAX_VALUE : a.slots.firstKey();
                long bStart = b.slots.isEmpty() ? Long.MAX_VALUE : b.slots.firstKey();
                int byTime = Long.compare(aStart, bStart);
                return byTime != 0 ? byTime : Long.compareUnsigned(a.sessionId, b.sessionId);
            }
        });
        List<Object> realtimeOut = new ArrayList<>();
        for (StageSession session : realtime) {
            Map<String, Object> sm = new LinkedHashMap<>();
            sm.put("sessionId", sessionIdHex(session.sessionId));
            sm.put("active", session.active);
            sm.put("slotCount", session.slots.size());
            sm.put("revisionCount", session.revisions);
            if (!session.slots.isEmpty()) {
                sm.put("latestSlotStartMs", session.slots.lastKey());
                sm.put("latestStage", session.slots.lastEntry().getValue().stage);
            }
            if (session.latestObservedMs > 0) {
                sm.put("latestObservedMs", session.latestObservedMs);
            }
            List<Object> observations = new ArrayList<>();
            for (SleepObservation observation : session.slots.values()) {
                Map<String, Object> om = new LinkedHashMap<>();
                om.put("slotStartMs", observation.slotStartMs);
                om.put("stage", observation.stage);
                om.put("revisions", observation.revisions);
                om.put("backfill", observation.backfill);
                observations.add(om);
            }
            sm.put("observations", observations);
            realtimeOut.add(sm);
        }
        out.put("realtimeSessions", realtimeOut);

        List<SleepSession> finals = new ArrayList<>(analysis.finalSessions.values());
        Collections.sort(finals, new Comparator<SleepSession>() {
            @Override public int compare(SleepSession a, SleepSession b) {
                int byTime = Long.compare(a.startMs, b.startMs);
                return byTime != 0 ? byTime : Long.compareUnsigned(a.sessionId, b.sessionId);
            }
        });
        List<Object> finalsOut = new ArrayList<>();
        for (SleepSession session : finals) {
            Map<String, Object> sm = new LinkedHashMap<>();
            sm.put("sessionId", sessionIdHex(session.sessionId));
            sm.put("revision", session.revision);
            sm.put("startMs", session.startMs);
            sm.put("endMs", session.endMs);
            List<Object> intervalsOut = new ArrayList<>();
            for (SleepInterval interval : session.intervals) {
                Map<String, Object> im = new LinkedHashMap<>();
                im.put("stage", interval.stage);
                im.put("startMs", interval.startMs);
                im.put("endMs", interval.endMs);
                intervalsOut.add(im);
            }
            sm.put("intervals", intervalsOut);
            sm.put("stats", sleepStatsMap(session.stats));
            finalsOut.add(sm);
        }
        out.put("finalSessions", finalsOut);
        out.put("reports", new ArrayList<>(analysis.reports.values()));
        out.put("errors", analysis.errors);
        if (analysis.lastError != null) out.put("lastError", analysis.lastError);
        return out;
    }

    private static Map<String, Object> sleepStatsMap(SleepStats stats) {
        Map<String, Object> m = new LinkedHashMap<>();
        m.put("totalSpanMs", stats.totalSpanMs);
        m.put("recordedDurationMs", stats.recordedDurationMs);
        m.put("unrecordedDurationMs", stats.unrecordedDurationMs);
        m.put("awakeDurationMs", stats.awakeDurationMs);
        m.put("sleepSpanMs", stats.sleepSpanMs);
        m.put("sleepDurationMs", stats.sleepDurationMs);
        List<Object> durations = new ArrayList<>();
        List<Object> percentages = new ArrayList<>();
        for (int i = 0; i < 4; i++) {
            durations.add(stats.stageDurationsMs[i]);
            percentages.add(round(stats.stagePercentages[i], 3));
        }
        m.put("stageDurationsMs", durations);
        m.put("stagePercentages", percentages);
        return m;
    }

    private static String sessionIdHex(long value) {
        return String.format(Locale.US, "%016x", value);
    }

    // ---- Parsers ---------------------------------------------------------

    private static long parseSleepVirtual(Context ctx, Map<String, List<Frame>> byTopic) {
        long total = 0;
        List<Frame> stageFrames = byTopic.get("canopus_sleep_stage0");
        List<Frame> summaryFrames = byTopic.get("canopus_sleep_summary0");
        total += parseSleepStageFrames(ctx, stageFrames);
        total += parseSleepSummaryFrames(ctx, summaryFrames);
        addSleepSummary(ctx);
        return total;
    }

    private static long parseSleepStageFrames(Context ctx, List<Frame> frames) {
        if (frames == null || frames.isEmpty()) return 0;
        String topic = "canopus_sleep_stage0";
        ctx.supportedTopics.add(topic);
        long total = 0;
        for (Frame frame : frames) {
            if (!frame.crcOk) continue;
            byte[] p = frame.payload;
            int records = p.length / SLEEP_RECORD_SIZE;
            total += records;
            List<ParsedStageRecord> parsed = new ArrayList<>(records);
            boolean frameValid = true;
            for (int o = 0; o + SLEEP_RECORD_SIZE <= p.length; o += SLEEP_RECORD_SIZE) {
                ParsedStageRecord record = new ParsedStageRecord();
                String error = parseStageRecord(p, o, record);
                if (error != null) {
                    ctx.sleep.fail(topic + "：序号 " + frame.seq + "：" + error);
                    frameValid = false;
                    break;
                }
                parsed.add(record);
            }
            if (!frameValid) continue;
            for (ParsedStageRecord record : parsed) {
                String error = applyStageRecord(ctx.sleep, record);
                if (error != null) {
                    ctx.sleep.fail(topic + "：序号 " + frame.seq + "：" + error);
                    break;
                }
            }
        }
        ctx.sensorStats.add(new String[]{topic, formatCount(frames.size()) + " 帧 · "
                + formatCount(total) + " 条 40 B 记录"});
        return total;
    }

    private static long parseSleepSummaryFrames(Context ctx, List<Frame> frames) {
        if (frames == null || frames.isEmpty()) return 0;
        String topic = "canopus_sleep_summary0";
        ctx.supportedTopics.add(topic);
        long total = 0;
        for (Frame frame : frames) {
            if (!frame.crcOk) continue;
            byte[] p = frame.payload;
            int records = p.length / SLEEP_RECORD_SIZE;
            total += records;
            List<ParsedSummaryRecord> parsed = new ArrayList<>(records);
            boolean frameValid = true;
            for (int o = 0; o + SLEEP_RECORD_SIZE <= p.length; o += SLEEP_RECORD_SIZE) {
                ParsedSummaryRecord record = new ParsedSummaryRecord();
                String error = parseSummaryRecord(p, o, record);
                if (error != null) {
                    ctx.sleep.fail(topic + "：序号 " + frame.seq + "：" + error);
                    ctx.sleep.candidate = null;
                    frameValid = false;
                    break;
                }
                parsed.add(record);
            }
            if (!frameValid) continue;
            for (ParsedSummaryRecord record : parsed) {
                String error = applySummaryRecord(ctx.sleep, record);
                if (error != null) {
                    ctx.sleep.fail(topic + "：序号 " + frame.seq + "：" + error);
                    break;
                }
            }
        }
        ctx.sensorStats.add(new String[]{topic, formatCount(frames.size()) + " 帧 · "
                + formatCount(total) + " 条 40 B 记录"});
        return total;
    }

    private static String parseStageRecord(byte[] p, int o, ParsedStageRecord out) {
        if ((p[o] & 0xff) != SLEEP_RECORD_VERSION) {
            return "不支持的版本 " + (p[o] & 0xff);
        }
        out.kind = p[o + 1] & 0xff;
        out.stage = p[o + 2] & 0xff;
        int flags = p[o + 3] & 0xff;
        out.sessionId = u64(p, o + 8);
        out.slotIndex = (int) u16(p, o + 16);
        long reserved0 = u16(p, o + 18);
        long reserved1 = u32(p, o + 20);
        out.slotStartMs = u64(p, o + 24);
        out.observedMs = u64(p, o + 32);
        if (out.sessionId == 0) return "session_id 不能为 0";
        if (out.kind == 1) {
            if ((flags & ~1) != 0) return "STAGE flags 非法";
            if (out.stage < 0 || out.stage > 3) return "阶段码超出 0..3";
            if (out.slotIndex < 0 || out.slotIndex >= SLEEP_MAX_SLOTS) {
                return "slot_index 超出范围";
            }
            if (reserved0 != 0 || reserved1 != 0) return "保留字段非零";
            if (!validSleepRange(out.slotStartMs, out.slotStartMs + SLEEP_SLOT_MS)
                    || !validSleepUtc(out.observedMs)) {
                return "时间戳超出 v1 UTC 范围";
            }
            out.backfill = (flags & 1) != 0;
            return null;
        }
        if (out.kind == 2) {
            if (flags != 0 || out.stage != 0xff || out.slotIndex != 0
                    || reserved0 != 0 || reserved1 != 0 || out.slotStartMs != 0) {
                return "SESSION_END 字段非法";
            }
            if (!validSleepUtc(out.observedMs)) return "observed 时间戳非法";
            return null;
        }
        return "未知 STAGE kind " + out.kind;
    }

    private static String applyStageRecord(SleepAnalysis analysis, ParsedStageRecord record) {
        StageSession session = analysis.realtime.get(record.sessionId);
        if (record.kind == 1) {
            if (session == null) {
                session = new StageSession(record.sessionId);
                analysis.realtime.put(record.sessionId, session);
            } else if (!session.active) {
                return "SESSION_END 后又收到同会话 STAGE";
            }
            SleepObservation existing = session.slots.get(record.slotStartMs);
            if (existing == null) {
                session.slots.put(record.slotStartMs, new SleepObservation(
                        record.slotStartMs, record.stage, record.backfill, record.observedMs));
            } else if (existing.stage != record.stage) {
                existing.stage = record.stage;
                existing.backfill = record.backfill;
                existing.observedMs = record.observedMs;
                existing.revisions++;
                session.revisions++;
            } else if (record.observedMs >= existing.observedMs) {
                existing.backfill = existing.backfill && record.backfill;
                existing.observedMs = record.observedMs;
            }
            session.latestObservedMs = Math.max(session.latestObservedMs, record.observedMs);
            return null;
        }
        if (session == null) return "SESSION_END 对应未知会话";
        session.active = false;
        session.latestObservedMs = Math.max(session.latestObservedMs, record.observedMs);
        return null;
    }

    private static String parseSummaryRecord(byte[] p, int o, ParsedSummaryRecord out) {
        if ((p[o] & 0xff) != SLEEP_RECORD_VERSION) {
            return "不支持的版本 " + (p[o] & 0xff);
        }
        out.kind = p[o + 1] & 0xff;
        out.stage = p[o + 2] & 0xff;
        int flags = p[o + 3] & 0xff;
        out.sessionId = u64(p, o + 8);
        out.indexOrCount = (int) u16(p, o + 16);
        long reserved0 = u16(p, o + 18);
        long revision = u32(p, o + 20);
        out.startMs = u64(p, o + 24);
        out.endMs = u64(p, o + 32);
        if (flags != 0 || reserved0 != 0) return "flags 或保留字段非零";
        if (out.sessionId == 0) return "session_id 不能为 0";
        if (revision == 0) return "revision 非法";
        out.revision = revision;
        if (!validSleepRange(out.startMs, out.endMs)) return "起止时间非法";
        if (out.kind == 1 || out.kind == 3) {
            if (out.stage != 0xff) return "控制记录阶段码必须为 0xff";
            if (out.indexOrCount < 1 || out.indexOrCount > SLEEP_MAX_FINAL_INTERVALS) {
                return "区间总数超出 1..120";
            }
            return null;
        }
        if (out.kind == 2) {
            if (out.stage < 0 || out.stage > 3) return "区间阶段码超出 0..3";
            if (out.indexOrCount < 0 || out.indexOrCount >= SLEEP_MAX_FINAL_INTERVALS) {
                return "区间序号超出范围";
            }
            return null;
        }
        return "未知 summary kind " + out.kind;
    }

    private static String applySummaryRecord(SleepAnalysis analysis, ParsedSummaryRecord record) {
        if (record.kind == 1) {
            analysis.candidate = null;
            Long highest = analysis.highestRevision.get(record.sessionId);
            SleepSession committed = analysis.finalSessions.get(record.sessionId);
            if (committed != null && (highest == null || committed.revision > highest)) {
                highest = committed.revision;
            }
            if (highest != null && record.revision < highest) {
                return "旧 revision " + record.revision + " 低于已观察 " + highest;
            }
            if (committed != null && record.revision == committed.revision
                    && (record.indexOrCount != committed.intervals.size()
                    || record.startMs != committed.startMs
                    || record.endMs != committed.endMs)) {
                return "同 revision 内容冲突";
            }
            Long previous = analysis.highestRevision.get(record.sessionId);
            if (previous == null || record.revision > previous) {
                analysis.highestRevision.put(record.sessionId, record.revision);
            }
            analysis.candidate = new SleepCandidate(
                    record.sessionId, record.revision, record.indexOrCount,
                    record.startMs, record.endMs);
            return null;
        }
        if (record.kind == 2) {
            SleepCandidate candidate = analysis.candidate;
            if (candidate == null) {
                return "INTERVAL 前缺少有效 BEGIN";
            }
            String error = null;
            if (candidate.sessionId != record.sessionId || candidate.revision != record.revision) {
                error = "INTERVAL 与候选会话或版本不一致";
            } else if (record.indexOrCount != candidate.intervals.size()) {
                error = "INTERVAL 序号不连续";
            } else if (record.startMs < candidate.startMs || record.endMs > candidate.endMs
                    || record.startMs >= record.endMs) {
                error = "INTERVAL 超出会话范围";
            } else if (!candidate.intervals.isEmpty()
                    && record.startMs < candidate.intervals
                    .get(candidate.intervals.size() - 1).endMs) {
                error = "INTERVAL 乱序或重叠";
            }
            if (error != null) {
                analysis.candidate = null;
                return error;
            }
            candidate.intervals.add(new SleepInterval(
                    record.stage, record.startMs, record.endMs));
            return null;
        }
        if (record.kind == 3) {
            SleepCandidate candidate = analysis.candidate;
            analysis.candidate = null;
            if (candidate == null) return "COMMIT 前缺少有效 BEGIN";
            if (candidate.sessionId != record.sessionId) return "COMMIT 会话不一致";
            if (candidate.revision != record.revision) return "COMMIT 版本不一致";
            if (candidate.count != record.indexOrCount
                    || candidate.intervals.size() != record.indexOrCount) {
                return "COMMIT 区间数量不一致";
            }
            if (candidate.startMs != record.startMs || candidate.endMs != record.endMs) {
                return "COMMIT 起止时间不一致";
            }
            if (!validateSleepIntervals(candidate)) return "COMMIT 区间校验失败";
            SleepSession committed = analysis.finalSessions.get(candidate.sessionId);
            if (committed != null) {
                if (candidate.revision < committed.revision) {
                    return "COMMIT revision 倒退";
                }
                if (candidate.revision == committed.revision) {
                    if (committed.startMs == candidate.startMs
                            && committed.endMs == candidate.endMs
                            && sameIntervals(committed.intervals, candidate.intervals)) {
                        return null;
                    }
                    return "COMMIT 同 revision 内容冲突";
                }
            }
            SleepStats stats = calculateSleepStats(
                    candidate.startMs, candidate.endMs, candidate.intervals);
            analysis.finalSessions.put(candidate.sessionId, new SleepSession(
                    candidate.sessionId, candidate.revision,
                    candidate.startMs, candidate.endMs,
                    new ArrayList<>(candidate.intervals), stats));
            return null;
        }
        return "未知 summary kind";
    }

    private static boolean validateSleepIntervals(SleepCandidate candidate) {
        long previousEnd = Long.MIN_VALUE;
        for (SleepInterval interval : candidate.intervals) {
            if (interval.startMs < candidate.startMs || interval.endMs > candidate.endMs
                    || interval.startMs >= interval.endMs
                    || interval.startMs < previousEnd) {
                return false;
            }
            previousEnd = interval.endMs;
        }
        return true;
    }

    private static boolean sameIntervals(List<SleepInterval> a, List<SleepInterval> b) {
        if (a.size() != b.size()) return false;
        for (int i = 0; i < a.size(); i++) {
            SleepInterval left = a.get(i);
            SleepInterval right = b.get(i);
            if (left.stage != right.stage || left.startMs != right.startMs
                    || left.endMs != right.endMs) {
                return false;
            }
        }
        return true;
    }

    private static SleepStats calculateSleepStats(
            long startMs, long endMs, List<SleepInterval> intervals) {
        SleepStats stats = new SleepStats();
        for (SleepInterval interval : intervals) {
            stats.stageDurationsMs[interval.stage] += interval.endMs - interval.startMs;
        }
        stats.totalSpanMs = endMs - startMs;
        for (long duration : stats.stageDurationsMs) {
            stats.recordedDurationMs += duration;
        }
        stats.unrecordedDurationMs = Math.max(
                0L, stats.totalSpanMs - stats.recordedDurationMs);
        stats.awakeDurationMs = stats.stageDurationsMs[0];
        stats.sleepSpanMs = Math.max(0L, stats.totalSpanMs - stats.awakeDurationMs);
        stats.sleepDurationMs = stats.stageDurationsMs[1]
                + stats.stageDurationsMs[2] + stats.stageDurationsMs[3];
        stats.stagePercentages[0] = sleepPercent(
                stats.awakeDurationMs, stats.totalSpanMs);
        stats.stagePercentages[1] = sleepPercent(
                stats.stageDurationsMs[1], stats.sleepSpanMs);
        stats.stagePercentages[2] = sleepPercent(
                stats.stageDurationsMs[2], stats.sleepSpanMs);
        stats.stagePercentages[3] = sleepPercent(
                stats.stageDurationsMs[3], stats.sleepSpanMs);
        return stats;
    }

    private static double sleepPercent(long part, long total) {
        return total == 0 ? 0.0 : part * 100.0 / total;
    }

    private static void addSleepSummary(Context ctx) {
        SleepAnalysis analysis = ctx.sleep;
        if (analysis.realtime.isEmpty() && analysis.finalSessions.isEmpty()
                && analysis.errors == 0) {
            return;
        }
        if (!analysis.realtime.isEmpty()) {
            int ended = 0;
            int slots = 0;
            long revisions = 0;
            for (StageSession session : analysis.realtime.values()) {
                if (!session.active) ended++;
                slots += session.slots.size();
                revisions += session.revisions;
            }
            ctx.item("睡眠分期", "实时观察",
                    analysis.realtime.size() + " 个会话 · " + slots + " 个已记录槽 · "
                            + revisions + " 次修订 · " + (ended == analysis.realtime.size()
                            ? "均已结束" : "含活动会话"));
        }
        List<SleepSession> finals = new ArrayList<>(analysis.finalSessions.values());
        Collections.sort(finals, new Comparator<SleepSession>() {
            @Override public int compare(SleepSession a, SleepSession b) {
                int byTime = Long.compare(a.startMs, b.startMs);
                return byTime != 0 ? byTime : Long.compareUnsigned(a.sessionId, b.sessionId);
            }
        });
        for (int i = 0; i < finals.size(); i++) {
            SleepSession session = finals.get(i);
            SleepStats stats = session.stats;
            ctx.item("睡眠分期", "最终会话 " + (i + 1),
                    formatDuration(stats.sleepDurationMs) + " 睡眠 · "
                            + formatDuration(stats.awakeDurationMs) + " 清醒 · "
                            + session.intervals.size() + " 段 · rev " + session.revision);
            ctx.item("睡眠分期", "最终会话 " + (i + 1) + " 阶段占比",
                    "浅 " + fmtNum(stats.stagePercentages[1], 1) + "% · 深 "
                            + fmtNum(stats.stagePercentages[2], 1) + "% · REM "
                            + fmtNum(stats.stagePercentages[3], 1) + "%");
        }
        if (analysis.errors > 0) {
            ctx.item("睡眠分期", "解析错误", analysis.errors + " 条"
                    + (analysis.lastError == null ? "" : " · 最近：" + analysis.lastError));
        }
    }

    private static boolean validSleepUtc(long ms) {
        return ms >= SLEEP_MIN_UTC_MS && ms <= SLEEP_MAX_UTC_MS;
    }

    private static boolean validSleepRange(long startMs, long endMs) {
        return startMs < endMs && validSleepUtc(startMs) && validSleepUtc(endMs);
    }

    private static long parseSleepEvents(Context ctx, List<Frame> frames) {
        if (frames == null || frames.isEmpty()) return 0;
        String topic = "algo_sleep0";
        ctx.supportedTopics.add(topic);
        long total = 0;
        int[] counts = new int[7];
        TreeMap<Long, Integer> stateEvents = new TreeMap<>();
        long latestOnsetMs = 0;
        long latestStopMs = 0;
        for (Frame frame : frames) {
            if (!frame.crcOk) continue;
            byte[] p = frame.payload;
            for (int o = 0; o + 64 <= p.length; o += 64) {
                total++;
                int code = p[o] & 0xff;
                if (code >= 0 && code < counts.length) counts[code]++;
                if (code == 6) continue;
                if (code == 1) {
                    Map<String, Object> report = parseSleepReport(p, o);
                    if (report != null) {
                        ctx.sleep.reports.put((Long) report.get("sleepEndTs"), report);
                    } else {
                        ctx.sleep.fail("algo_sleep0 扩展报告时间或效率无效");
                    }
                    continue;
                }
                if (code != 0 && code != 2 && code != 3 && code != 4 && code != 5) continue;
                long tsSec = u32(p, o + 8);
                if (tsSec == 0) continue;
                long tsMs = tsSec * 1000L;
                stateEvents.put(tsMs, code);
                if (code == 0) latestOnsetMs = Math.max(latestOnsetMs, tsMs);
                if (code == 2) latestStopMs = Math.max(latestStopMs, tsMs);
            }
        }
        ctx.sensorStats.add(new String[]{topic, formatCount(frames.size()) + " 帧 · "
                + formatCount(total) + " 条 64 B 记录"});
        ctx.item("睡眠事件 algo_sleep0", "事件计数",
                "入睡 " + counts[0] + " / 停止 " + counts[2] + " / 睡眠 " + counts[3]
                        + " / 清醒 " + counts[4] + " / 睡眠确认 " + counts[5]
                        + " / 智能唤醒 " + counts[6] + " / 扩展报告 " + counts[1]);
        if (!stateEvents.isEmpty()) {
            Map.Entry<Long, Integer> last = stateEvents.lastEntry();
            ctx.item("睡眠事件 algo_sleep0", "最新状态事件",
                    sleepEventLabel(last.getValue()) + " · " + formatTimestampMs(last.getKey()));
        }
        if (latestOnsetMs > 0) {
            ctx.item("睡眠事件 algo_sleep0", "最近入睡起始标记", formatTimestampMs(latestOnsetMs));
        }
        if (latestStopMs > 0) {
            ctx.item("睡眠事件 algo_sleep0", "最近停止记录标记", formatTimestampMs(latestStopMs));
        }
        if (counts[6] > 0) {
            ctx.item("睡眠事件 algo_sleep0", "智能唤醒浅睡事件",
                    counts[6] + " 条（无载荷时间，仅计数）");
        }
        return total;
    }

    private static Map<String, Object> parseSleepReport(byte[] payload, int offset) {
        long sleepStart = u32(payload, offset + 16) * 1000L;
        long sleepEnd = u32(payload, offset + 20) * 1000L;
        long onBed = u64(payload, offset + 32) * 1000L;
        long offBed = u64(payload, offset + 40) * 1000L;
        int efficiency = payload[offset + 30] & 0xff;
        if (!validSleepRange(sleepStart, sleepEnd) || !validSleepRange(onBed, offBed)
                || onBed > sleepStart || sleepEnd > offBed || efficiency > 100) return null;
        Map<String, Object> report = new LinkedHashMap<>();
        report.put("reportFlag", payload[offset + 8] & 0xff);
        report.put("sleepDurationSec", u32(payload, offset + 12));
        report.put("sleepStartTs", sleepStart);
        report.put("sleepEndTs", sleepEnd);
        report.put("inBedMinutes", u16(payload, offset + 26));
        report.put("sleepLatencyMinutes", u16(payload, offset + 28));
        report.put("efficiencyPct", efficiency);
        report.put("onBedTs", onBed);
        report.put("offBedTs", offBed);
        report.put("lightMinutes", u16(payload, offset + 50));
        report.put("remMinutes", u16(payload, offset + 52));
        report.put("deepMinutes", u16(payload, offset + 54));
        return report;
    }

    private static long parseHrv(Context ctx, List<Frame> frames) {
        if (frames == null || frames.isEmpty()) return 0;
        String topic = "algo_hrv1";
        ctx.supportedTopics.add(topic);
        long total = 0;
        int validCycles = 0;
        int noResultCycles = 0;
        double sum = 0;
        int min = Integer.MAX_VALUE;
        int max = Integer.MIN_VALUE;
        long latestCycleTs = 0;
        int latestRmssd = 0;
        Series cycleSeries = new Series("RMSSD (ms)");

        int nightStatus = 0;
        long nightTs = -1;
        int[] nightValues = new int[]{-1, -1, -1, -1, -1, -1, -1};
        int baselineStatus = 0;
        int baselineLower = -1;
        int baselineUpper = -1;

        for (Frame frame : frames) {
            if (!frame.crcOk) continue;
            byte[] p = frame.payload;
            for (int o = 0; o + 56 <= p.length; o += 56) {
                total++;
                int cycleStatus = p[o] & 0xff;
                int rmssd = (int) u16(p, o + 2);
                long cycleTsSec = u64(p, o + 8);
                if (cycleStatus == 10 && rmssd >= 3 && rmssd <= 300 && cycleTsSec > 0) {
                    validCycles++;
                    sum += rmssd;
                    min = Math.min(min, rmssd);
                    max = Math.max(max, rmssd);
                    long tsMs = cycleTsSec * 1000L;
                    cycleSeries.add(tsMs, rmssd);
                    if (tsMs >= latestCycleTs) {
                        latestCycleTs = tsMs;
                        latestRmssd = rmssd;
                    }
                } else if (cycleStatus == 100) {
                    noResultCycles++;
                }

                int nextNightStatus = p[o + 16] & 0xff;
                long nextNightTsSec = u64(p, o + 32);
                if (nextNightStatus == 30 || nextNightStatus == 31) {
                    if (nightStatus == 0 || nextNightTsSec == 0
                            || nextNightTsSec * 1000L >= nightTs) {
                        nightStatus = nextNightStatus;
                        nightTs = nextNightTsSec > 0 ? nextNightTsSec * 1000L : -1;
                        if (nextNightStatus == 30) {
                            nightValues = new int[]{
                                    validHrvValue(u16(p, o + 18)),
                                    validHrvSmallSlot(u16(p, o + 20)),
                                    validHrvValue(u16(p, o + 22)),
                                    validHrvValue(u16(p, o + 24)),
                                    validHrvValue(u16(p, o + 26)),
                                    validHrvValue(u16(p, o + 40)),
                                    validHrvValue(u16(p, o + 42))
                            };
                        } else {
                            nightValues = new int[]{-1, -1, -1, -1, -1, -1, -1};
                        }
                    }
                }

                int nextBaselineStatus = p[o + 48] & 0xff;
                if (nextBaselineStatus == 50) {
                    int upper = (int) u16(p, o + 50);
                    int lower = (int) u16(p, o + 52);
                    if (upper >= 1 && upper <= 1000 && lower >= 1 && lower <= 1000) {
                        baselineStatus = 50;
                        baselineUpper = upper;
                        baselineLower = lower;
                    }
                } else if (nextBaselineStatus == 51 || nextBaselineStatus == 52) {
                    baselineStatus = nextBaselineStatus;
                    baselineUpper = -1;
                    baselineLower = -1;
                }
            }
        }

        ctx.sensorStats.add(new String[]{topic, formatCount(frames.size()) + " 帧 · "
                + formatCount(total) + " 条 56 B 记录"});
        if (validCycles > 0) {
            ctx.item("HRV algo_hrv1", "周期 RMSSD",
                    latestRmssd + " ms · " + formatTimestampMs(latestCycleTs));
            ctx.item("HRV algo_hrv1", "周期范围 / 平均",
                    min + " – " + max + " ms / " + fmtNum(sum / validCycles, 1) + " ms");
        } else {
            ctx.item("HRV algo_hrv1", "周期 RMSSD", "暂无有效结果");
        }
        ctx.item("HRV algo_hrv1", "周期状态计数",
                "有效 " + validCycles + " / 无结果(100) " + noResultCycles);
        if (nightStatus != 0) {
            String label = nightStatus == 30 ? "汇总成功(30)" : "样本不足(31)";
            String detail = nightStatus == 30
                    ? " · 均值 " + hrvValueText(nightValues[0])
                    + " / P50 " + hrvValueText(nightValues[2])
                    + " / P10 " + hrvValueText(nightValues[3])
                    + " / P90 " + hrvValueText(nightValues[4])
                    + " / 范围 " + hrvValueText(nightValues[5])
                    + "–" + hrvValueText(nightValues[6]) + " ms"
                    : "";
            ctx.item("HRV algo_hrv1", "夜间汇总",
                    label + detail + (nightTs > 0 ? " · " + formatTimestampMs(nightTs) : ""));
        }
        if (baselineStatus != 0) {
            String label = baselineStatus == 50 ? "基线成功(50)"
                    : baselineStatus == 51 ? "数据天数/睡眠分布不足(51)"
                    : "分位数样本不足(52)";
            String detail = baselineStatus == 50
                    ? " · " + baselineLower + "–" + baselineUpper + " ms" : "";
            ctx.item("HRV algo_hrv1", "基线", label + detail);
        }
        if (cycleSeries.points.size() >= 2) {
            ctx.addChart(new Chart("hrv_rmssd", "HRV RMSSD algo_hrv1",
                    "周期状态 10 · " + validCycles + " 个有效结果", false,
                    Collections.singletonList(cycleSeries)));
        }
        return total;
    }

    private static long parseAf(Context ctx, List<Frame> frames) {
        if (frames == null || frames.isEmpty()) return 0;
        String topic = "algo_af0";
        ctx.supportedTopics.add(topic);
        long total = 0;
        int[] counts = new int[3];
        long latestPubMs = 0;
        long latestStartMs = 0;
        long latestEndMs = 0;
        int monitoring = -1;
        for (Frame frame : frames) {
            if (!frame.crcOk) continue;
            byte[] p = frame.payload;
            for (int o = 0; o + 32 <= p.length; o += 32) {
                total++;
                int event = p[o + 24] & 0xff;
                if (event == 0) {
                    long pubUs = u64(p, o);
                    long startUs = u64(p, o + 8);
                    long endUs = u64(p, o + 16);
                    if (pubUs == 0 || startUs == 0 || endUs == 0 || endUs < startUs) continue;
                    counts[0]++;
                    long pubMs = pubUs / 1000L;
                    if (pubMs >= latestPubMs) {
                        latestPubMs = pubMs;
                        latestStartMs = startUs / 1000L;
                        latestEndMs = endUs / 1000L;
                    }
                } else if (event == 1 || event == 2) {
                    counts[event]++;
                    monitoring = event == 1 ? 1 : 0;
                }
            }
        }
        ctx.sensorStats.add(new String[]{topic, formatCount(frames.size()) + " 帧 · "
                + formatCount(total) + " 条 32 B 记录"});
        ctx.item("房颤 algo_af0", "事件计数",
                "AF 检出 " + counts[0] + " / 进入监测 " + counts[1]
                        + " / 退出监测 " + counts[2]);
        if (counts[0] > 0) {
            ctx.item("房颤 algo_af0", "最近 AF 区间",
                    formatTimestampMs(latestStartMs) + " – " + formatTimestampMs(latestEndMs));
            ctx.item("房颤 algo_af0", "发布时间", formatTimestampMs(latestPubMs));
        }
        if (monitoring >= 0) {
            ctx.item("房颤 algo_af0", "监测状态", monitoring == 1 ? "监测中" : "未监测");
        } else {
            ctx.item("房颤 algo_af0", "监测状态", "未观测到进入/退出事件");
        }
        return total;
    }

    private static long parseOsahs(Context ctx, List<Frame> frames) {
        if (frames == null || frames.isEmpty()) return 0;
        String topic = "algo_osahs0";
        ctx.supportedTopics.add(topic);
        long total = 0;
        int initCount = 0;
        int completeCount = 0;
        int pushCount = 0;
        long latestInitMs = 0;
        long latestStartMs = 0;
        long latestWakeMs = 0;
        int latestFlag = -1;
        for (Frame frame : frames) {
            if (!frame.crcOk) continue;
            byte[] p = frame.payload;
            for (int o = 0; o + 24 <= p.length; o += 24) {
                total++;
                int event = p[o] & 0xff;
                if (event == 0) {
                    long first = u32(p, o + 4);
                    long second = u32(p, o + 12);
                    if (first > 0 && first == second) {
                        initCount++;
                        latestInitMs = Math.max(latestInitMs, first * 1000L);
                    }
                } else if (event == 2) {
                    int flag = p[o + 4] & 0xff;
                    long start = u32(p, o + 12);
                    long wake = u32(p, o + 16);
                    if (flag <= 1 && start > 0 && wake >= start) {
                        long startMs = start * 1000L;
                        long wakeMs = wake * 1000L;
                        if (latestWakeMs == 0 || wakeMs >= latestWakeMs) {
                            completeCount++;
                            latestStartMs = startMs;
                            latestWakeMs = wakeMs;
                            latestFlag = flag;
                        }
                    }
                } else if (event == 4 && (p[o + 4] & 0xff) == 1) {
                    pushCount++;
                }
            }
        }
        ctx.sensorStats.add(new String[]{topic, formatCount(frames.size()) + " 帧 · "
                + formatCount(total) + " 条 24 B 记录"});
        ctx.item("OSAHS algo_osahs0", "事件计数",
                "初始化 " + initCount + " / 完成 " + completeCount
                        + " / App 推送完成 " + pushCount);
        if (latestInitMs > 0) {
            ctx.item("OSAHS algo_osahs0", "最近初始化时间", formatTimestampMs(latestInitMs));
        }
        if (latestWakeMs > 0) {
            ctx.item("OSAHS algo_osahs0", "最近入睡 – 醒来",
                    formatTimestampMs(latestStartMs) + " – " + formatTimestampMs(latestWakeMs));
            ctx.item("OSAHS algo_osahs0", "完成标志", String.valueOf(latestFlag));
        }
        ctx.item("OSAHS algo_osahs0", "医学结果字段",
                "AHI、次数及最终报告字段尚未恢复");
        return total;
    }

    private static int validHrvValue(long value) {
        return value >= 3 && value <= 300 ? (int) value : -1;
    }

    private static int validHrvSmallSlot(long value) {
        return value >= 1 && value <= 300 ? (int) value : -1;
    }

    private static String hrvValueText(int value) {
        return value < 0 ? "—" : String.valueOf(value);
    }

    private static long parseActigraphy(Context ctx, List<Frame> frames) {
        if (frames == null || frames.isEmpty()) return 0;
        String topic = "algo_actigraphy0";
        ctx.supportedTopics.add(topic);
        long total = 0;
        int validCount = 0;
        int lightMin = Integer.MAX_VALUE, lightMax = Integer.MIN_VALUE;
        int motionMin = Integer.MAX_VALUE, motionMax = Integer.MIN_VALUE;
        int latestLight = -1, latestMotion = -1;
        long latestTsMs = 0;
        Series lightSeries = new Series("光照原始值");
        Series motionSeries = new Series("体动原始值");
        for (Frame frame : frames) {
            if (!frame.crcOk) continue;
            byte[] p = frame.payload;
            for (int o = 0; o + 16 <= p.length; o += 16) {
                total++;
                long tsNs = u64(p, o);
                double timeMs = tsNs > 0
                        ? tsNs / 1_000_000.0 : (double) frame.deviceMs;
                int lightRaw = (int) u16(p, o + 8);
                int motionRaw = (int) u16(p, o + 10);
                boolean lightValid = lightRaw != 0xffff;
                boolean motionValid = motionRaw != 0xffff;
                boolean valid = (p[o + 12] & 0xff) == 1 && (lightValid || motionValid);
                if (valid) validCount++;
                if (lightValid) {
                    lightMin = Math.min(lightMin, lightRaw);
                    lightMax = Math.max(lightMax, lightRaw);
                    latestLight = lightRaw;
                    lightSeries.add(timeMs, lightRaw);
                }
                if (motionValid) {
                    motionMin = Math.min(motionMin, motionRaw);
                    motionMax = Math.max(motionMax, motionRaw);
                    latestMotion = motionRaw;
                    motionSeries.add(timeMs, motionRaw);
                }
                if (tsNs > 0 && tsNs / 1_000_000L >= latestTsMs) {
                    latestTsMs = tsNs / 1_000_000L;
                }
            }
        }
        ctx.sensorStats.add(new String[]{topic, formatCount(frames.size()) + " 帧 · "
                + formatCount(total) + " 条 16 B 记录 · 有效标志 " + validCount});
        if (total > 0) {
            ctx.item("体动 algo_actigraphy0", "最新光照",
                    latestLight >= 0 ? String.valueOf(latestLight) : "无有效值（0xffff）");
            ctx.item("体动 algo_actigraphy0", "最新体动",
                    latestMotion >= 0 ? String.valueOf(latestMotion) : "无有效值（0xffff）");
            if (latestLight >= 0) {
                ctx.item("体动 algo_actigraphy0", "光照范围",
                        lightMin + " – " + lightMax);
            }
            if (latestMotion >= 0) {
                ctx.item("体动 algo_actigraphy0", "体动范围",
                        motionMin + " – " + motionMax);
            }
            if (latestTsMs > 0) {
                ctx.item("体动 algo_actigraphy0", "最新时间",
                        formatTimestampMs(latestTsMs));
            }
        }
        if (lightSeries.points.size() + motionSeries.points.size() >= 2) {
            List<Series> series = new ArrayList<>();
            if (!lightSeries.points.isEmpty()) series.add(lightSeries);
            if (!motionSeries.points.isEmpty()) series.add(motionSeries);
            ctx.addChart(new Chart("actigraphy", "体动与光照 algo_actigraphy0",
                    "标定单位未确认 · 0xffff 已过滤", false, series));
        }
        return total;
    }

    private static long parseVitality(Context ctx, List<Frame> frames) {
        if (frames == null || frames.isEmpty()) return 0;
        String topic = "algo_vitality0";
        ctx.supportedTopics.add(topic);
        long total = 0;
        int validCount = 0;
        long dayStartSec = 0;
        float lowScore = 0, moderateScore = 0, highScore = 0;
        float sevenDay = 0, today = 0;
        float lowMin = 0, moderateMin = 0, highMin = 0;
        int adviceMinutes = 0;
        int targetStage = 0;
        int updateFlag = 0;
        int resetFlag = 0;
        for (Frame frame : frames) {
            if (!frame.crcOk) continue;
            byte[] p = frame.payload;
            for (int o = 0; o + 56 <= p.length; o += 56) {
                total++;
                float ls = f32(p, o + 8);
                float ms = f32(p, o + 12);
                float hs = f32(p, o + 16);
                float seven = f32(p, o + 20);
                float todayScore = f32(p, o + 24);
                int advice = (int) u16(p, o + 28);
                int stage = p[o + 30] & 0xff;
                float lm = f32(p, o + 32);
                float mm = f32(p, o + 36);
                float hm = f32(p, o + 40);
                if (!finiteInRange(ls, 0, 1000) || !finiteInRange(ms, 0, 1000)
                        || !finiteInRange(hs, 0, 1000) || !finiteInRange(seven, 0, 1000)
                        || !finiteInRange(todayScore, 0, 1000)
                        || !finiteInRange(lm, 0, 1440) || !finiteInRange(mm, 0, 1440)
                        || !finiteInRange(hm, 0, 1440)
                        || advice > 1440 || stage > 3) {
                    continue;
                }
                validCount++;
                dayStartSec = u64(p, o);
                lowScore = ls; moderateScore = ms; highScore = hs;
                sevenDay = seven; today = todayScore;
                adviceMinutes = advice; targetStage = stage;
                lowMin = lm; moderateMin = mm; highMin = hm;
                updateFlag = p[o + 44] & 0xff;
                resetFlag = p[o + 53] & 0xff;
            }
        }
        ctx.sensorStats.add(new String[]{topic, formatCount(frames.size()) + " 帧 · "
                + formatCount(total) + " 条 56 B 记录 · 有效 " + validCount});
        if (validCount > 0) {
            ctx.item("活力 algo_vitality0", "7 日分 / 当日分",
                    fmtNum(sevenDay, 2) + " / " + fmtNum(today, 2));
            ctx.item("活力 algo_vitality0", "低 / 中 / 高强度分",
                    fmtNum(lowScore, 2) + " / " + fmtNum(moderateScore, 2)
                            + " / " + fmtNum(highScore, 2));
            ctx.item("活力 algo_vitality0", "建议活动",
                    adviceMinutes + " 分钟 · " + vitalityStageLabel(targetStage));
            ctx.item("活力 algo_vitality0", "分类活动分钟",
                    fmtNum(lowMin, 1) + " / " + fmtNum(moderateMin, 1)
                            + " / " + fmtNum(highMin, 1));
            ctx.item("活力 algo_vitality0", "更新 / 重置标志",
                    updateFlag + " / " + resetFlag);
            if (dayStartSec > 0) {
                ctx.item("活力 algo_vitality0", "本地日界",
                        formatTimestampMs(dayStartSec * 1000L));
            }
        }
        return total;
    }

    private static long parseWristTilt(Context ctx, List<Frame> frames) {
        if (frames == null || frames.isEmpty()) return 0;
        String topic = "algo_wrist_tilt0";
        ctx.supportedTopics.add(topic);
        long total = 0;
        int[] counts = new int[3];
        TreeMap<Long, Integer> states = new TreeMap<>();
        for (Frame frame : frames) {
            if (!frame.crcOk) continue;
            byte[] p = frame.payload;
            for (int o = 0; o + 16 <= p.length; o += 16) {
                total++;
                long tsUs = u64(p, o);
                int code = (int) u32(p, o + 8);
                if (tsUs == 0 || code < 0 || code > 2) continue;
                counts[code]++;
                states.put(tsUs / 1000L, code);
            }
        }
        ctx.sensorStats.add(new String[]{topic, formatCount(frames.size()) + " 帧 · "
                + formatCount(total) + " 条 16 B 记录"});
        ctx.item("抬腕 algo_wrist_tilt0", "事件计数",
                "空闲 " + counts[0] + " / 抬腕 " + counts[1] + " / 放腕 " + counts[2]);
        if (!states.isEmpty()) {
            Map.Entry<Long, Integer> last = states.lastEntry();
            ctx.item("抬腕 algo_wrist_tilt0", "最新事件",
                    wristTiltLabel(last.getValue()) + " · " + formatTimestampMs(last.getKey()));
            if (states.size() >= 2) {
                Series series = new Series("事件码（0=空闲 / 1=抬腕 / 2=放腕）");
                for (Map.Entry<Long, Integer> entry : states.entrySet()) {
                    series.add(entry.getKey(), entry.getValue());
                }
                ctx.addChart(new Chart("wrist_tilt", "抬腕事件 algo_wrist_tilt0",
                        "0=空闲 · 1=UP · 2=DOWN", true,
                        Collections.singletonList(series)));
            }
        }
        return total;
    }

    private static long parsePedometer(Context ctx, List<Frame> frames) {
        if (frames == null || frames.isEmpty()) return 0;
        String topic = "algo_pedometer0";
        ctx.supportedTopics.add(topic);
        long total = 0;
        int validCadence = 0;
        long latestTsUs = 0;
        int primary = 0, second = 0, primaryDelta = 0, secondDelta = 0, cadence = 0;
        Series cadenceSeries = new Series("步频（步/分）");
        for (Frame frame : frames) {
            if (!frame.crcOk) continue;
            byte[] p = frame.payload;
            for (int o = 0; o + 32 <= p.length; o += 32) {
                total++;
                long tsUs = u64(p, o);
                int nextCadence = (int) u32(p, o + 20);
                if (tsUs >= latestTsUs) {
                    latestTsUs = tsUs;
                    primary = (int) u32(p, o + 8);
                    second = (int) u32(p, o + 12);
                    primaryDelta = (int) u16(p, o + 16);
                    secondDelta = (int) u16(p, o + 18);
                    cadence = nextCadence;
                }
                if (nextCadence <= 300) {
                    validCadence++;
                    if (tsUs > 0) cadenceSeries.add(tsUs / 1000.0, nextCadence);
                }
            }
        }
        ctx.sensorStats.add(new String[]{topic, formatCount(frames.size()) + " 帧 · "
                + formatCount(total) + " 条 32 B 记录"});
        if (total > 0) {
            ctx.item("计步 algo_pedometer0", "主 / 第二计数",
                    primary + " / " + second);
            ctx.item("计步 algo_pedometer0", "主 / 第二增量",
                    primaryDelta + " / " + secondDelta);
            ctx.item("计步 algo_pedometer0", "步频",
                    cadence <= 300 ? cadence + " 步/分" : "无效值 " + cadence);
        }
        if (cadenceSeries.points.size() >= 2) {
            ctx.addChart(new Chart("pedometer", "实时步频 algo_pedometer0",
                    "主计数增量 ×60 · " + validCadence + " 条有效样本", false,
                    Collections.singletonList(cadenceSeries)));
        }
        return total;
    }

    private static long parseDailyReport(Context ctx, List<Frame> frames) {
        if (frames == null || frames.isEmpty()) return 0;
        String topic = "daily_report0";
        ctx.supportedTopics.add(topic);
        long total = 0;
        TreeMap<Long, DailySample> byTime = new TreeMap<>();
        for (Frame frame : frames) {
            if (!frame.crcOk) continue;
            byte[] p = frame.payload;
            for (int o = 0; o + 64 <= p.length; o += 64) {
                total++;
                long minuteSec = u32(p, o);
                if (minuteSec == 0) continue;
                DailySample sample = parseDailySample(p, o, minuteSec * 1000L);
                byTime.put(sample.timeMs, sample);
            }
        }
        ctx.sensorStats.add(new String[]{topic, formatCount(frames.size()) + " 帧 · "
                + formatCount(total) + " 条 64 B 记录"});
        if (byTime.isEmpty()) return total;

        DailySample last = byTime.lastEntry().getValue();
        ctx.item("每日报告 daily_report0", "报告分钟",
                formatTimestampMs(last.timeMs));
        ctx.item("每日报告 daily_report0", "步数 / 热量",
                last.steps + " 步 · 活动 " + last.activeCalories + " kcal · 总 "
                        + last.totalCalories + " kcal");
        ctx.item("每日报告 daily_report0", "心率",
                "静息 " + bpmText(last.restingHr) + " · 本次 " + bpmText(last.currentHr)
                        + " · 平均 " + bpmText(last.avgHr)
                        + " · 范围 " + bpmText(last.minHr) + " – " + bpmText(last.maxHr));
        ctx.item("每日报告 daily_report0", "极值心率时间",
                "最大 " + formatTimestampMsIfPresent(last.maxHrTs)
                        + " · 最小 " + formatTimestampMsIfPresent(last.minHrTs));
        ctx.item("每日报告 daily_report0", "压力",
                "平均 " + stressText(last.avgStress) + " · 最大 " + stressText(last.maxStress)
                        + " · 最小 " + stressText(last.minStress));
        ctx.item("每日报告 daily_report0", "血氧",
                "平均 " + percentText(last.avgSpo2) + " · 本次 " + percentText(last.currentSpo2)
                        + " · 范围 " + percentText(last.minSpo2) + " – "
                        + percentText(last.maxSpo2));
        ctx.item("每日报告 daily_report0", "极值血氧时间",
                "最大 " + formatTimestampMsIfPresent(last.maxSpo2Ts)
                        + " · 最小 " + formatTimestampMsIfPresent(last.minSpo2Ts));
        ctx.item("每日报告 daily_report0", "站立小时桶",
                last.standHours + " / 24 个置位");
        ctx.item("每日报告 daily_report0", "活力",
                "低/中/高 " + last.lowVitality + "/" + last.moderateVitality + "/"
                        + last.highVitality + " · 7 日 " + last.sevenDayVitality
                        + " · 建议标志 " + last.adviceFlag
                        + " · 建议时间 " + last.adviceMinutes + " 分钟");
        ctx.item("每日报告 daily_report0", "活动分钟",
                "低 " + last.lowMinutes + " / 中 " + last.moderateMinutes
                        + " / 高 " + last.highMinutes);
        ctx.item("每日报告 daily_report0", "训练系统原始字段",
                "day " + last.trainingDayRaw + " · week " + last.trainingWeekRaw
                        + " · adv " + last.trainingAdvanceRaw);

        if (byTime.size() >= 2) {
            Series steps = new Series("步数");
            Series restingHr = new Series("静息心率");
            Series avgHr = new Series("平均心率");
            Series maxHr = new Series("最大心率");
            Series minHr = new Series("最小心率");
            Series avgStress = new Series("平均压力");
            Series maxStress = new Series("最大压力");
            Series minStress = new Series("最小压力");
            Series avgSpo2 = new Series("平均血氧");
            Series maxSpo2 = new Series("最大血氧");
            Series minSpo2 = new Series("最小血氧");
            for (DailySample s : byTime.values()) {
                steps.add(s.timeMs, s.steps);
                if (validBpm(s.restingHr)) restingHr.add(s.timeMs, s.restingHr);
                if (validBpm(s.avgHr)) avgHr.add(s.timeMs, s.avgHr);
                if (validBpm(s.maxHr)) maxHr.add(s.timeMs, s.maxHr);
                if (validBpm(s.minHr)) minHr.add(s.timeMs, s.minHr);
                if (validStress(s.avgStress)) avgStress.add(s.timeMs, s.avgStress);
                if (validStress(s.maxStress)) maxStress.add(s.timeMs, s.maxStress);
                if (validStress(s.minStress)) minStress.add(s.timeMs, s.minStress);
                if (validPercent(s.avgSpo2)) avgSpo2.add(s.timeMs, s.avgSpo2);
                if (validPercent(s.maxSpo2)) maxSpo2.add(s.timeMs, s.maxSpo2);
                if (validPercent(s.minSpo2)) minSpo2.add(s.timeMs, s.minSpo2);
            }
            ctx.addChart(new Chart("daily_steps", "每日步数 daily_report0",
                    byTime.size() + " 个报告分钟", true,
                    Collections.singletonList(steps)));
            List<Series> hrSeries = new ArrayList<>();
            if (!restingHr.points.isEmpty()) hrSeries.add(restingHr);
            if (!avgHr.points.isEmpty()) hrSeries.add(avgHr);
            if (!maxHr.points.isEmpty()) hrSeries.add(maxHr);
            if (!minHr.points.isEmpty()) hrSeries.add(minHr);
            if (!hrSeries.isEmpty()) {
                ctx.addChart(new Chart("daily_hr", "每日心率 daily_report0",
                        "静息 / 平均 / 最大 / 最小", false, hrSeries));
            }
            List<Series> stressSeries = new ArrayList<>();
            if (!avgStress.points.isEmpty()) stressSeries.add(avgStress);
            if (!maxStress.points.isEmpty()) stressSeries.add(maxStress);
            if (!minStress.points.isEmpty()) stressSeries.add(minStress);
            if (!stressSeries.isEmpty()) {
                ctx.addChart(new Chart("daily_stress", "每日压力 daily_report0",
                        "平均 / 最大 / 最小", false, stressSeries));
            }
            List<Series> spo2Series = new ArrayList<>();
            if (!avgSpo2.points.isEmpty()) spo2Series.add(avgSpo2);
            if (!maxSpo2.points.isEmpty()) spo2Series.add(maxSpo2);
            if (!minSpo2.points.isEmpty()) spo2Series.add(minSpo2);
            if (!spo2Series.isEmpty()) {
                ctx.addChart(new Chart("daily_spo2", "每日血氧 daily_report0",
                        "平均 / 最大 / 最小 · %", false, spo2Series));
            }
        }
        return total;
    }

    private static DailySample parseDailySample(byte[] p, int o, long timeMs) {
        DailySample s = new DailySample();
        s.timeMs = timeMs;
        s.steps = (int) u32(p, o + 4);
        s.activeCalories = (int) u16(p, o + 8);
        s.currentHr = p[o + 10] & 0xff;
        s.restingHr = p[o + 11] & 0xff;
        s.maxHrTs = u32(p, o + 12) * 1000L;
        s.minHrTs = u32(p, o + 16) * 1000L;
        s.maxHr = p[o + 20] & 0xff;
        s.minHr = p[o + 21] & 0xff;
        s.avgHr = p[o + 22] & 0xff;
        s.avgStress = p[o + 23] & 0xff;
        s.maxStress = p[o + 24] & 0xff;
        s.minStress = p[o + 25] & 0xff;
        int bitmap = (p[o + 26] & 0xff) | ((p[o + 27] & 0xff) << 8)
                | ((p[o + 28] & 0xff) << 16);
        s.standHours = Integer.bitCount(bitmap);
        s.totalCalories = (int) u16(p, o + 30);
        s.currentSpo2 = p[o + 34] & 0xff;
        s.avgSpo2 = p[o + 35] & 0xff;
        s.maxSpo2Ts = u32(p, o + 36) * 1000L;
        s.minSpo2Ts = u32(p, o + 40) * 1000L;
        s.maxSpo2 = p[o + 44] & 0xff;
        s.minSpo2 = p[o + 45] & 0xff;
        s.trainingDayRaw = (int) u16(p, o + 46);
        s.trainingWeekRaw = (int) u16(p, o + 48);
        s.trainingAdvanceRaw = p[o + 50] & 0xff;
        s.lowVitality = p[o + 51] & 0xff;
        s.moderateVitality = p[o + 52] & 0xff;
        s.highVitality = p[o + 53] & 0xff;
        s.sevenDayVitality = (int) u16(p, o + 54);
        s.adviceFlag = p[o + 56] & 0xff;
        s.adviceMinutes = p[o + 57] & 0xff;
        s.lowMinutes = p[o + 58] & 0xff;
        s.moderateMinutes = p[o + 59] & 0xff;
        s.highMinutes = p[o + 60] & 0xff;
        return s;
    }

    private static long parseStressResult(Context ctx, List<Frame> frames) {
        if (frames == null || frames.isEmpty()) return 0;
        String topic = "algo_stress1";
        ctx.supportedTopics.add(topic);
        long total = 0;
        TreeMap<Long, Integer> results = new TreeMap<>();
        int invalid = 0;
        for (Frame frame : frames) {
            if (!frame.crcOk) continue;
            byte[] p = frame.payload;
            for (int o = 0; o + 16 <= p.length; o += 16) {
                total++;
                long tsUs = u64(p, o);
                int score = p[o + 8] & 0xff;
                int status = p[o + 9] & 0xff;
                if (tsUs == 0 || status != 0 || !validStress(score)) {
                    invalid++;
                    continue;
                }
                results.put(tsUs / 1000L, score);
            }
        }
        ctx.sensorStats.add(new String[]{topic, formatCount(frames.size()) + " 帧 · "
                + formatCount(total) + " 条 16 B 记录"});
        if (!results.isEmpty()) {
            int min = Integer.MAX_VALUE, max = Integer.MIN_VALUE;
            double sum = 0;
            Series series = new Series("压力分");
            for (Map.Entry<Long, Integer> entry : results.entrySet()) {
                int score = entry.getValue();
                min = Math.min(min, score);
                max = Math.max(max, score);
                sum += score;
                series.add(entry.getKey(), score);
            }
            ctx.item("压力结果 algo_stress1", "最新结果",
                    results.lastEntry().getValue() + " 分 · "
                            + formatTimestampMs(results.lastKey()));
            ctx.item("压力结果 algo_stress1", "范围 / 平均",
                    min + "–" + max + " / " + fmtNum(sum / results.size(), 1));
            ctx.item("压力结果 algo_stress1", "有效 / 非结果状态",
                    results.size() + " / " + invalid);
            if (results.size() >= 2) {
                ctx.addChart(new Chart("stress_result", "自动压力结果 algo_stress1",
                        "状态 0 · " + results.size() + " 条有效结果", true,
                        Collections.singletonList(series)));
            }
        } else {
            ctx.item("压力结果 algo_stress1", "有效结果", "暂无（过滤记录 " + invalid + "）");
        }
        return total;
    }

    private static long parseHeartRateSummary(Context ctx, List<Frame> frames) {
        if (frames == null || frames.isEmpty()) return 0;
        String topic = "topic_data_hr0";
        ctx.supportedTopics.add(topic);
        long total = 0;
        TreeMap<Long, int[]> byTime = new TreeMap<>();
        for (Frame frame : frames) {
            if (!frame.crcOk) continue;
            byte[] p = frame.payload;
            for (int o = 0; o + 28 <= p.length; o += 28) {
                total++;
                long tsSec = Math.max(u32(p, o), Math.max(u32(p, o + 4), u32(p, o + 8)));
                if (tsSec == 0) continue;
                byTime.put(tsSec * 1000L, new int[]{
                        p[o + 12] & 0xff, p[o + 13] & 0xff, p[o + 14] & 0xff,
                        p[o + 15] & 0xff, (int) u16(p, o + 16), (int) u16(p, o + 18),
                        (int) u16(p, o + 20), (int) u16(p, o + 22), (int) u16(p, o + 24)
                });
            }
        }
        ctx.sensorStats.add(new String[]{topic, formatCount(frames.size()) + " 帧 · "
                + formatCount(total) + " 条 28 B 记录"});
        if (!byTime.isEmpty()) {
            Map.Entry<Long, int[]> last = byTime.lastEntry();
            int[] v = last.getValue();
            ctx.item("心率汇总 topic_data_hr0", "最新 / 最大 / 最小",
                    bpmText(v[0]) + " / " + bpmText(v[1]) + " / " + bpmText(v[2]));
            ctx.item("心率汇总 topic_data_hr0", "UI 区间",
                    v[3] + " · " + hrZoneLabel(v[3]));
            ctx.item("心率汇总 topic_data_hr0", "五类区间计数",
                    "极限 " + v[4] + " / 无氧 " + v[5] + " / 有氧 " + v[6]
                            + " / 燃脂 " + v[7] + " / 热身 " + v[8]);
            ctx.item("心率汇总 topic_data_hr0", "汇总时间",
                    formatTimestampMs(last.getKey()));
            if (byTime.size() >= 2) {
                Series latest = new Series("最新心率");
                Series max = new Series("最大心率");
                Series min = new Series("最小心率");
                for (Map.Entry<Long, int[]> entry : byTime.entrySet()) {
                    int[] row = entry.getValue();
                    if (validBpm(row[0])) latest.add(entry.getKey(), row[0]);
                    if (validBpm(row[1])) max.add(entry.getKey(), row[1]);
                    if (validBpm(row[2])) min.add(entry.getKey(), row[2]);
                }
                List<Series> series = new ArrayList<>();
                if (!latest.points.isEmpty()) series.add(latest);
                if (!max.points.isEmpty()) series.add(max);
                if (!min.points.isEmpty()) series.add(min);
                if (!series.isEmpty()) {
                    ctx.addChart(new Chart("hr_summary", "心率汇总 topic_data_hr0",
                            "最新 / 最大 / 最小 · " + byTime.size() + " 条记录", true, series));
                }
            }
        }
        return total;
    }

    private static long parsePpg(Context ctx, String name, List<Frame> frames) {
        if (frames == null || frames.isEmpty()) return 0;
        ctx.supportedTopics.add(name);
        Series[] ch = new Series[]{
                new Series("CH0"), new Series("CH1"), new Series("CH2"), new Series("CH3")
        };
        long samples = 0;
        for (Frame frame : frames) {
            if (!frame.crcOk) continue;
            byte[] p = frame.payload;
            for (int o = 0; o + 40 <= p.length; o += 40) {
                long tsUs = u64(p, o);
                double timeMs = tsUs > 0 ? tsUs / 1000.0 : frame.deviceMs;
                ch[0].add(timeMs, u32(p, o + 8));
                ch[1].add(timeMs, u32(p, o + 12));
                ch[2].add(timeMs, u32(p, o + 16));
                ch[3].add(timeMs, u32(p, o + 20));
                samples++;
            }
        }
        int active = 0;
        List<Series> activeSeries = new ArrayList<>();
        for (Series s : ch) {
            if (s.nonZero) {
                active++;
                activeSeries.add(s);
            }
        }
        ctx.sensorStats.add(new String[]{name, formatCount(frames.size()) + " 帧 · "
                + formatCount(samples) + " 样本 · " + active + "/4 通道非零"});
        if (samples > 0 && !activeSeries.isEmpty()) {
            String sub = (active < 4 ? active + "/4 通道非零" : "4 通道") + "原始 ADC · "
                    + formatCount(samples) + " 样本";
            ctx.addChart(new Chart(name, "PPG 原始波形 " + name, sub, false, activeSeries));
        }
        return samples;
    }

    private static long parseAccelGyro(Context ctx, List<Frame> frames, String name,
                                       String title, String unit) {
        if (frames == null || frames.isEmpty()) return 0;
        ctx.supportedTopics.add(name);
        Series x = new Series("X"), y = new Series("Y"), z = new Series("Z");
        long samples = 0;
        for (Frame frame : frames) {
            if (!frame.crcOk) continue;
            byte[] p = frame.payload;
            for (int o = 0; o + 24 <= p.length; o += 24) {
                long tsUs = u64(p, o);
                double timeMs = tsUs > 0 ? tsUs / 1000.0 : frame.deviceMs;
                x.add(timeMs, f32(p, o + 8));
                y.add(timeMs, f32(p, o + 12));
                z.add(timeMs, f32(p, o + 16));
                samples++;
            }
        }
        ctx.sensorStats.add(new String[]{name, formatCount(frames.size()) + " 帧 · "
                + formatCount(samples) + " 样本 · X/Y/Z"});
        if (samples > 0) {
            ctx.addChart(new Chart(name, title, "X / Y / Z · 单位 " + unit + " · "
                    + formatCount(samples) + " 样本", false, Arrays.asList(x, y, z)));
        }
        return samples;
    }

    private static long parseLight(Context ctx, List<Frame> frames) {
        if (frames == null || frames.isEmpty()) return 0;
        ctx.supportedTopics.add("light0");
        Series visible = new Series("可见光 Lux"), ir = new Series("红外 Lux");
        long samples = 0;
        for (Frame frame : frames) {
            if (!frame.crcOk) continue;
            byte[] p = frame.payload;
            for (int o = 0; o + 16 <= p.length; o += 16) {
                long tsUs = u64(p, o);
                double timeMs = tsUs > 0 ? tsUs / 1000.0 : frame.deviceMs;
                visible.add(timeMs, f32(p, o + 8));
                ir.add(timeMs, f32(p, o + 12));
                samples++;
            }
        }
        ctx.sensorStats.add(new String[]{"light0", formatCount(frames.size()) + " 帧 · "
                + formatCount(samples) + " 样本 · 环境光 / 红外"});
        if (samples > 0) {
            ctx.addChart(new Chart("light0", "环境光 light0", "可见光 / 红外 · lux · "
                    + formatCount(samples) + " 样本", false, Arrays.asList(visible, ir)));
        }
        return samples;
    }

    private static long parseMag(Context ctx, List<Frame> frames) {
        if (frames == null || frames.isEmpty()) return 0;
        ctx.supportedTopics.add("mag0");
        Series x = new Series("X"), y = new Series("Y"), z = new Series("Z");
        long samples = 0;
        for (Frame frame : frames) {
            if (!frame.crcOk) continue;
            byte[] p = frame.payload;
            for (int o = 0; o + 32 <= p.length; o += 32) {
                long tsUs = u64(p, o);
                double timeMs = tsUs > 0 ? tsUs / 1000.0 : frame.deviceMs;
                x.add(timeMs, f32(p, o + 8));
                y.add(timeMs, f32(p, o + 12));
                z.add(timeMs, f32(p, o + 16));
                samples++;
            }
        }
        ctx.sensorStats.add(new String[]{"mag0", formatCount(frames.size()) + " 帧 · "
                + formatCount(samples) + " 样本 · X/Y/Z"});
        if (samples > 0) {
            ctx.item("磁力计 mag0", "X 范围", fmtRange(x.min, x.max));
            ctx.item("磁力计 mag0", "Y 范围", fmtRange(y.min, y.max));
            ctx.item("磁力计 mag0", "Z 范围", fmtRange(z.min, z.max));
            ctx.item("磁力计 mag0", "单位", "原始读数（Gauss / µT 尚未确认）");
            ctx.addChart(new Chart("mag0", "磁力计 mag0", "X / Y / Z 原始读数 · "
                    + formatCount(samples) + " 样本", false, Arrays.asList(x, y, z)));
        }
        return samples;
    }

    private static long parseBattery(Context ctx, List<Frame> frames) {
        if (frames == null || frames.isEmpty()) return 0;
        ctx.supportedTopics.add("battery_state0");
        List<Timed> samples = new ArrayList<>();
        for (Frame frame : frames) {
            if (!frame.crcOk) continue;
            byte[] p = frame.payload;
            for (int o = 0; o + 32 <= p.length; o += 32) {
                long tsUs = u64(p, o);
                double tMs = tsUs > 0 ? tsUs / 1000.0 : frame.deviceMs;
                int state = i32(p, o + 8);
                int online = i32(p, o + 12);
                int level = i32(p, o + 16);
                double tempC = i32(p, o + 20) / 10.0;
                double voltageMv = i32(p, o + 28) / 1000.0;
                samples.add(new Timed(tMs, new double[]{
                        state, online, level, tempC, voltageMv, i32(p, o + 24)
                }));
            }
        }
        Collections.sort(samples, new Comparator<Timed>() {
            @Override public int compare(Timed a, Timed b) { return Double.compare(a.timeMs, b.timeMs); }
        });
        ctx.sensorStats.add(new String[]{"battery_state0", formatCount(frames.size()) + " 帧 · "
                + formatCount(samples.size()) + " 样本"});
        if (!samples.isEmpty()) {
            Timed last = samples.get(samples.size() - 1);
            int state = (int) last.values[0];
            String stateText = state == 1 ? "充电中"
                    : state == 0 ? "未充电" : "未知状态 " + state;
            ctx.item("电池状态", "电量",
                    last.values[2] >= 0 && last.values[2] <= 100
                            ? fmtNum(last.values[2], 0) + "%" : "—");
            ctx.item("电池状态", "电池温度",
                    last.values[3] >= -50 && last.values[3] <= 100
                            ? fmtNum(last.values[3], 1) + "℃" : "—");
            ctx.item("电池状态", "电压",
                    last.values[4] > 0 ? fmtNum(last.values[4], 1) + " mV" : "—");
            ctx.item("电池状态", "充电状态", stateText);
            ctx.item("电池状态", "充电线在线", last.values[1] != 0 ? "是" : "否");
            ctx.item("电池状态", "电流原值",
                    fmtNum(last.values[5], 0) + "（单位未确认）");
            Series levelSeries = new Series("电量 %");
            for (Timed s : samples) {
                if (s.values[2] >= 0 && s.values[2] <= 100) {
                    levelSeries.add(s.timeMs, s.values[2]);
                }
            }
            ctx.addChart(new Chart("battery", "电池电量", "百分比 · " + samples.size() + " 个样本", true,
                    Collections.singletonList(levelSeries)));
        }
        return samples.size();
    }

    private static long parseBoardTemp(Context ctx, List<Frame> frames) {
        if (frames == null || frames.isEmpty()) return 0;
        ctx.supportedTopics.add("board_temp0");
        List<Timed> samples = new ArrayList<>();
        for (Frame frame : frames) {
            if (!frame.crcOk) continue;
            byte[] p = frame.payload;
            for (int o = 0; o + 32 <= p.length; o += 32) {
                samples.add(new Timed(frame.deviceMs, new double[]{f32(p, o + 16)}));
            }
        }
        Collections.sort(samples, new Comparator<Timed>() {
            @Override public int compare(Timed a, Timed b) { return Double.compare(a.timeMs, b.timeMs); }
        });
        ctx.sensorStats.add(new String[]{"board_temp0", formatCount(frames.size()) + " 帧 · "
                + formatCount(samples.size()) + " 样本"});
        if (!samples.isEmpty()) {
            double min = Double.POSITIVE_INFINITY, max = Double.NEGATIVE_INFINITY, sum = 0;
            Series series = new Series("板载温度 ℃");
            for (Timed s : samples) {
                double v = s.values[0];
                min = Math.min(min, v);
                max = Math.max(max, v);
                sum += v;
                series.add(s.timeMs, v);
            }
            ctx.item("板载温度 board_temp0", "最新", fmtNum(samples.get(samples.size() - 1).values[0], 2) + "℃");
            ctx.item("板载温度 board_temp0", "范围", fmtNum(min, 2) + " – " + fmtNum(max, 2) + "℃");
            ctx.item("板载温度 board_temp0", "平均", fmtNum(sum / samples.size(), 2) + "℃");
            ctx.addChart(new Chart("board_temp", "板载温度 board_temp0", "摄氏度 · " + samples.size() + " 个样本", false,
                    Collections.singletonList(series)));
        }
        return samples.size();
    }

    private static long parseScreen(Context ctx, List<Frame> frames) {
        if (frames == null || frames.isEmpty()) return 0;
        ctx.supportedTopics.add("screen_status0");
        TreeMap<Long, Integer> byTime = new TreeMap<>();
        long total = 0;
        for (Frame frame : frames) {
            if (!frame.crcOk) continue;
            byte[] p = frame.payload;
            for (int o = 0; o + 16 <= p.length; o += 16) {
                long tsUs = u64(p, o);
                long tMs = tsUs > 0 ? tsUs / 1000 : frame.deviceMs;
                int status = p[o + 8] & 0xff;
                byTime.put(tMs, status);
                total++;
            }
        }
        ctx.sensorStats.add(new String[]{"screen_status0", formatCount(frames.size()) + " 帧 · "
                + formatCount(total) + " 样本"});
        if (!byTime.isEmpty()) {
            int bright = 0, off = 0, transitions = 0;
            Integer prev = null;
            Series series = new Series("屏幕状态（2=亮 / 0=熄）");
            for (Map.Entry<Long, Integer> entry : byTime.entrySet()) {
                int status = entry.getValue();
                if (status == 2) bright++;
                else if (status == 0) off++;
                if (prev != null && prev != status) transitions++;
                prev = status;
                series.add(entry.getKey(), status);
            }
            int last = byTime.lastEntry().getValue();
            ctx.item("屏幕状态 screen_status0", "最新状态", last == 2 ? "亮屏" : last == 0 ? "熄屏" : "状态码 " + last);
            ctx.item("屏幕状态 screen_status0", "样本", "亮屏 " + bright + " / 熄屏 " + off);
            ctx.item("屏幕状态 screen_status0", "状态切换", formatCount(transitions) + " 次");
            ctx.item("屏幕状态 screen_status0", "状态语义", "2=亮屏 / 0=熄屏（人工对照，非固件符号）");
            ctx.addChart(new Chart("screen", "屏幕状态 screen_status0", "2=亮屏 / 0=熄屏 · "
                    + byTime.size() + " 个状态点", true, Collections.singletonList(series)));
        }
        return total;
    }

    private static long parseSpo2(Context ctx, List<Frame> frames) {
        if (frames == null || frames.isEmpty()) return 0;
        ctx.supportedTopics.add("topic_data_spo20");
        TreeMap<Long, Integer> byTime = new TreeMap<>();
        long total = 0;
        for (Frame frame : frames) {
            if (!frame.crcOk) continue;
            byte[] p = frame.payload;
            for (int o = 0; o + 8 <= p.length; o += 8) {
                long unixS = u32(p, o);
                int value = p[o + 4] & 0xff;
                total++;
                if (unixS == 0 || value < 1 || value > 100) continue;
                byTime.put(unixS * 1000L, value);
            }
        }
        ctx.sensorStats.add(new String[]{"topic_data_spo20", formatCount(frames.size()) + " 帧 · "
                + formatCount(total) + " 记录 · 有效 " + byTime.size()});
        if (!byTime.isEmpty()) {
            int min = Integer.MAX_VALUE, max = Integer.MIN_VALUE;
            double sum = 0;
            Series series = new Series("血氧 %");
            for (Map.Entry<Long, Integer> entry : byTime.entrySet()) {
                int v = entry.getValue();
                min = Math.min(min, v);
                max = Math.max(max, v);
                sum += v;
                series.add(entry.getKey(), v);
            }
            int latest = byTime.lastEntry().getValue();
            ctx.item("血氧 topic_data_spo20", "最新", latest + "%");
            ctx.item("血氧 topic_data_spo20", "范围", min + " – " + max + "%");
            ctx.item("血氧 topic_data_spo20", "平均", fmtNum(sum / byTime.size(), 1) + "%");
            ctx.item("血氧 topic_data_spo20", "有效结果", byTime.size() + " 个（已按时间排序去重）");
            if (byTime.size() >= 2) {
                ctx.addChart(new Chart("spo2", "血氧 topic_data_spo20", "最终血氧结果 · "
                        + byTime.size() + " 个结果", true, Collections.singletonList(series)));
            }
        }
        return total;
    }

    private static long parseStress(Context ctx, List<Frame> frames) {
        if (frames == null || frames.isEmpty()) return 0;
        ctx.supportedTopics.add("topic_data_stress0");
        TreeMap<Long, int[]> byTime = new TreeMap<>();
        long total = 0;
        int noData = 0;
        int invalid = 0;
        for (Frame frame : frames) {
            if (!frame.crcOk) continue;
            byte[] p = frame.payload;
            for (int o = 0; o + 16 <= p.length; o += 16) {
                total++;
                long unixS = u32(p, o);
                int score = p[o + 4] & 0xff;
                int level = p[o + 5] & 0xff;
                if (unixS == 0 && score == 0 && level == 3) {
                    noData++;
                    continue;
                }
                if (unixS == 0 || !validStress(score)
                        || !stressLevelMatches(level, score)) {
                    invalid++;
                    continue;
                }
                int[] v = new int[]{score, level, (int) u16(p, o + 6),
                        (int) u16(p, o + 8), (int) u16(p, o + 10),
                        (int) u16(p, o + 12)};
                byTime.put(unixS * 1000L, v);
            }
        }
        ctx.sensorStats.add(new String[]{"topic_data_stress0", formatCount(frames.size()) + " 帧 · "
                + formatCount(total) + " 记录 · 有效 " + byTime.size()});
        if (!byTime.isEmpty()) {
            int[] last = byTime.lastEntry().getValue();
            ctx.item("压力 topic_data_stress0", "最新结果",
                    last[0] + " 分 · " + stressLevelLabel(last[1]));
            ctx.item("压力 topic_data_stress0", "等级计数",
                    "重度 " + last[2] + " / 中度 " + last[3] + " / 轻度 " + last[4]
                            + " / 放松 " + last[5]);
            if (byTime.size() >= 2) {
                Series series = new Series("压力分");
                for (Map.Entry<Long, int[]> entry : byTime.entrySet()) {
                    series.add(entry.getKey(), entry.getValue()[0]);
                }
                ctx.addChart(new Chart("stress", "压力 topic_data_stress0", "官方压力分 · "
                        + byTime.size() + " 条有效记录", true, Collections.singletonList(series)));
            }
        }
        ctx.item("压力 topic_data_stress0", "特殊记录",
                "无数据组合 " + noData + " / 非法或非结果 " + invalid);
        return total;
    }

    private static long parseVigor(Context ctx, List<Frame> frames) {
        if (frames == null || frames.isEmpty()) return 0;
        ctx.supportedTopics.add("topic_data_vigor0");
        TreeMap<Long, double[]> byTime = new TreeMap<>();
        long total = 0;
        int valid = 0;
        double[] last = null;
        for (Frame frame : frames) {
            if (!frame.crcOk) continue;
            byte[] p = frame.payload;
            for (int o = 0; o + 24 <= p.length; o += 24) {
                total++;
                long tsUs = u64(p, o);
                long timeMs = tsUs > 0 ? tsUs / 1000L : frame.deviceMs;
                int steps = (int) u32(p, o + 8);
                double distance = f32(p, o + 12);
                double calories = f32(p, o + 16);
                int exercise = (int) u16(p, o + 20);
                int stand = (int) u16(p, o + 22);
                if (steps > 1_000_000 || exercise > 1440
                        || !finiteInRange(distance, 0, Double.MAX_VALUE)
                        || !finiteInRange(calories, 0, Double.MAX_VALUE)) {
                    continue;
                }
                double[] v = new double[]{steps, distance, calories, exercise, stand};
                last = v;
                byTime.put(timeMs, v);
                valid++;
            }
        }
        ctx.sensorStats.add(new String[]{"topic_data_vigor0", formatCount(frames.size()) + " 帧 · "
                + formatCount(total) + " 条 24 B 记录 · " + formatCount(valid) + " 条有效"});
        if (last != null) {
            ctx.item("活力三环 topic_data_vigor0", "步数", fmtNum(last[0], 0));
            ctx.item("活力三环 topic_data_vigor0", "距离", fmtNum(last[1], 1) + " m");
            ctx.item("活力三环 topic_data_vigor0", "热量", fmtNum(last[2], 1) + " kcal");
            ctx.item("活力三环 topic_data_vigor0", "运动分钟", fmtNum(last[3], 0) + " 分钟");
            ctx.item("活力三环 topic_data_vigor0", "达标站立小时桶", fmtNum(last[4], 0));
            if (byTime.size() >= 2) {
                Series series = new Series("热量 kcal");
                for (Map.Entry<Long, double[]> entry : byTime.entrySet()) {
                    series.add(entry.getKey(), entry.getValue()[2]);
                }
                ctx.addChart(new Chart("vigor", "热量累计 topic_data_vigor0", "今日热量 · "
                        + byTime.size() + " 条记录", true, Collections.singletonList(series)));
            }
        }
        return total;
    }

    private static long parseOffBody(Context ctx, List<Frame> frames) {
        if (frames == null || frames.isEmpty()) return 0;
        ctx.supportedTopics.add("algo_off_body0");
        TreeMap<Long, Integer> byTime = new TreeMap<>();
        long total = 0;
        for (Frame frame : frames) {
            if (!frame.crcOk) continue;
            byte[] p = frame.payload;
            for (int o = 0; o + 16 <= p.length; o += 16) {
                long tsMs = u64(p, o);
                int state = p[o + 8] & 0xff;
                if (state != 0 && state != 1) continue;
                int worn = state;
                byTime.put(tsMs, worn);
                total++;
            }
        }
        ctx.sensorStats.add(new String[]{"algo_off_body0", formatCount(frames.size()) + " 帧 · "
                + formatCount(total) + " 样本"});
        if (!byTime.isEmpty()) {
            int wornCount = 0, offCount = 0, transitions = 0;
            Integer prev = null;
            Series series = new Series("佩戴状态（1=佩戴 / 0=摘下）");
            for (Map.Entry<Long, Integer> entry : byTime.entrySet()) {
                int worn = entry.getValue();
                if (worn == 1) wornCount++; else offCount++;
                if (prev != null && prev != worn) transitions++;
                prev = worn;
                series.add(entry.getKey(), worn);
            }
            int last = byTime.lastEntry().getValue();
            ctx.item("佩戴状态 algo_off_body0", "最新状态", last == 1 ? "已佩戴" : "已摘下");
            ctx.item("佩戴状态 algo_off_body0", "样本", "佩戴 " + wornCount + " / 摘下 " + offCount);
            ctx.item("佩戴状态 algo_off_body0", "状态切换", formatCount(transitions) + " 次");
            if (byTime.size() >= 2) {
                // Offline files can start with an old cached result hours before
                // the actual capture; keep it in summary statistics, but plot
                // the recent contiguous state session.
                List<Map.Entry<Long, Integer>> entries = new ArrayList<>(byTime.entrySet());
                int startIndex = 0;
                while (startIndex + 1 < entries.size()
                        && entries.get(startIndex + 1).getKey() - entries.get(startIndex).getKey() > 3600_000L
                        && entries.size() - startIndex > 2) {
                    startIndex++;
                }
                Series plotSeries = new Series("佩戴状态（1=佩戴 / 0=摘下）");
                for (int i = startIndex; i < entries.size(); i++) {
                    plotSeries.add(entries.get(i).getKey(), entries.get(i).getValue());
                }
                ctx.addChart(new Chart("off_body", "佩戴状态 algo_off_body0", "1=佩戴 / 0=摘下 · "
                        + entries.size() + " 个状态点（图中保留最近时段）", true,
                        Collections.singletonList(plotSeries)));
            }
        }
        return total;
    }

    private static long parseHeartRate(Context ctx, Map<String, List<Frame>> byTopic) {
        TreeMap<Long, Integer> byTime = new TreeMap<>();
        long total = 0;
        boolean any = false;
        for (int i = 0; i < 7; i++) {
            String name = "algo_heartrate" + i;
            List<Frame> frames = byTopic.get(name);
            if (frames == null || frames.isEmpty()) continue;
            ctx.supportedTopics.add(name);
            any = true;
            long count = 0;
            for (Frame frame : frames) {
                if (!frame.crcOk) continue;
                byte[] p = frame.payload;
                for (int o = 0; o + 24 <= p.length; o += 24) {
                    long tsUs = u64(p, o);
                    int bpm = (int) u32(p, o + 8);
                    count++;
                    total++;
                    if (tsUs > 0 && validBpm(bpm)) byTime.put(tsUs / 1000L, bpm);
                }
            }
            ctx.sensorStats.add(new String[]{name, formatCount(frames.size()) + " 帧 · "
                    + formatCount(count) + " 样本"});
        }
        if (!any) return 0;
        if (!byTime.isEmpty()) {
            int min = Integer.MAX_VALUE, max = Integer.MIN_VALUE;
            double sum = 0;
            Series series = new Series("心率 BPM");
            for (Map.Entry<Long, Integer> entry : byTime.entrySet()) {
                int v = entry.getValue();
                min = Math.min(min, v);
                max = Math.max(max, v);
                sum += v;
                series.add(entry.getKey(), v);
            }
            ctx.item("心率（7 路去重）", "最新", byTime.lastEntry().getValue() + " BPM");
            ctx.item("心率（7 路去重）", "范围", min + " – " + max + " BPM");
            ctx.item("心率（7 路去重）", "平均", fmtNum(sum / byTime.size(), 1) + " BPM");
            ctx.item("心率（7 路去重）", "有效结果", byTime.size() + " 个（按时间戳去重）");
            if (byTime.size() >= 2) {
                ctx.addChart(new Chart("heart_rate", "心率", "7 路 algo_heartrate 去重 · "
                        + byTime.size() + " 个结果", true, Collections.singletonList(series)));
            }
        }
        return total;
    }

    // ---- CAP1 / topic plumbing ------------------------------------------

    private static Frame parseFrame(byte[] p, long receivedUnixMs) {
        if (p.length < FRAME_HEADER_SIZE) return null;
        if (p[0] != 'M' || p[1] != 'P' || p[2] != 'P' || p[3] != '1') return null;
        if ((p[4] & 0xff) != 1 || (p[7] & 0xff) != FRAME_HEADER_SIZE) return null;
        int topicId = p[5] & 0xff;
        int flags = p[6] & 0xff;
        if ((flags & ~FLAG_CANOPUS_VIRTUAL) != 0) return null;
        long captureId = u32(p, 8);
        long seq = u32(p, 12);
        // Offline exports can carry overlay bits in the high 32 bits; the
        // low 32 bits stay on the capture's monotonic millisecond timeline.
        long deviceMs = u32(p, 16);
        int payloadLen = (int) u16(p, 24);
        if (payloadLen > MAX_MESSAGE - FRAME_HEADER_SIZE) return null;
        if (p.length != FRAME_HEADER_SIZE + payloadLen) return null;
        byte[] payload = Arrays.copyOfRange(p, FRAME_HEADER_SIZE, p.length);
        CRC32 crc = new CRC32();
        crc.update(p, 0, 28);
        crc.update(payload);
        boolean crcOk = (crc.getValue() & 0xffffffffL) == u32(p, 28);
        return new Frame(captureId, seq, topicId, flags, deviceMs, receivedUnixMs, crcOk, payload);
    }

    private static void parseNodeText(String text, Map<Integer, String> nodes) {
        for (String rawLine : text.split("\\r?\\n")) {
            String line = rawLine.trim();
            if (line.startsWith("UORB_NODE ")) {
                Map<String, String> tokens = tokens(line);
                Integer id = parseInt(tokens.get("id"));
                String name = normalizeName(tokens.get("name"));
                if (id != null && !name.isEmpty()) nodes.put(id, name);
            } else if (line.startsWith("UORB_NODES ") || line.startsWith("PROBE_NODES ")) {
                Map<String, String> tokens = tokens(line);
                String entries = tokens.get("entries");
                if (entries == null) continue;
                for (String entry : entries.split(",")) {
                    int colon = entry.indexOf(':');
                    if (colon <= 0) continue;
                    Integer id = parseInt(entry.substring(0, colon).trim());
                    String name = normalizeName(entry.substring(colon + 1));
                    if (id != null && !name.isEmpty()) nodes.put(id, name);
                }
            }
        }
    }

    private static Map<String, String> tokens(String line) {
        Map<String, String> out = new HashMap<>();
        String[] parts = line.split("\\s+");
        for (int i = 1; i < parts.length; i++) {
            int eq = parts[i].indexOf('=');
            if (eq > 0) out.put(parts[i].substring(0, eq), parts[i].substring(eq + 1));
        }
        return out;
    }

    private static Integer parseInt(String text) {
        if (text == null) return null;
        try { return Integer.parseInt(text.trim()); } catch (NumberFormatException e) { return null; }
    }

    private static String normalizeName(String name) {
        if (name == null) return "";
        String n = name.trim();
        if (n.startsWith("sensor_")) n = n.substring("sensor_".length());
        return n;
    }

    private static final Map<String, Integer> EXPECTED_SIZE = new HashMap<>();
    private static final Map<Integer, String> DYNAMIC = new HashMap<>();
    private static final Map<Integer, String> LEGACY = new HashMap<>();
    static {
        String[] dynamicNames = {
                "a2dp_state0", "activity_manager0", "algo_actigraphy0", "algo_af0",
                "algo_all_day_event0", "algo_blood_oxygen0", "algo_blood_oxygen1",
                "algo_calories0", "algo_capture0", "algo_gnss_sport0", "algo_gps1",
                "algo_hai0", "algo_har0", "algo_heartrate0", "algo_heartrate1",
                "algo_heartrate2", "algo_heartrate3", "algo_heartrate4",
                "algo_heartrate5", "algo_heartrate6", "algo_high_lvl0", "algo_high_lvl1",
                "algo_hrv0", "algo_hrv1", "algo_hrv2", "algo_manager0", "algo_off_body0",
                "algo_osahs0", "algo_osahs_mem0", "algo_pedometer0", "algo_sleep0",
                "algo_sport_feature2", "algo_stand0", "algo_stress0", "algo_stress1",
                "algo_track_para_t0", "algo_vitality0", "algo_wear_angle0",
                "algo_wrist_tilt0", "app_data_update0", "at_ios_quick_status0",
                "at_language_status0", "battery_state0", "board_temp0"
        };
        for (int i = 0; i < dynamicNames.length; i++) DYNAMIC.put(16 + i, dynamicNames[i]);
        DYNAMIC.put(91, "screen_status0");
        DYNAMIC.put(101, "light0");
        DYNAMIC.put(102, "mag0");
        DYNAMIC.put(105, "ppgq1");
        DYNAMIC.put(106, "ppgq2");
        DYNAMIC.put(107, "ppgq3");
        DYNAMIC.put(120, "topic_data_hr0");
        DYNAMIC.put(121, "topic_data_spo20");
        DYNAMIC.put(122, "topic_data_stress0");
        DYNAMIC.put(123, "topic_data_vigor0");
        LEGACY.put(1, "ppgd0"); LEGACY.put(2, "ppgd"); LEGACY.put(3, "ppgq0");
        LEGACY.put(4, "ppgq"); LEGACY.put(7, "accel0"); LEGACY.put(8, "gyro0");
        LEGACY.put(48, "ppgq1"); LEGACY.put(49, "ppgq2"); LEGACY.put(50, "ppgq3");

        for (String n : new String[]{"ppgq0", "ppgq1", "ppgq2", "ppgq3"}) EXPECTED_SIZE.put(n, 40);
        EXPECTED_SIZE.put("accel0", 24); EXPECTED_SIZE.put("gyro0", 24);
        EXPECTED_SIZE.put("mag0", 32); EXPECTED_SIZE.put("light0", 16);
        EXPECTED_SIZE.put("battery_state0", 32); EXPECTED_SIZE.put("board_temp0", 32);
        EXPECTED_SIZE.put("screen_status0", 16);
        for (int i = 0; i < 7; i++) EXPECTED_SIZE.put("algo_heartrate" + i, 24);
        EXPECTED_SIZE.put("algo_off_body0", 16);
        EXPECTED_SIZE.put("algo_blood_oxygen0", 16); EXPECTED_SIZE.put("algo_blood_oxygen1", 16);
        EXPECTED_SIZE.put("algo_pedometer0", 32);
        EXPECTED_SIZE.put("algo_sleep0", 64);
        EXPECTED_SIZE.put("algo_hrv0", 56); EXPECTED_SIZE.put("algo_hrv1", 56);
        EXPECTED_SIZE.put("algo_hrv2", 56);
        EXPECTED_SIZE.put("algo_af0", 32); EXPECTED_SIZE.put("algo_osahs0", 24);
        EXPECTED_SIZE.put("algo_actigraphy0", 16);
        EXPECTED_SIZE.put("algo_vitality0", 56);
        EXPECTED_SIZE.put("daily_report0", 64);
        EXPECTED_SIZE.put("topic_data_hr0", 28);
        EXPECTED_SIZE.put("topic_data_spo20", 8);
        EXPECTED_SIZE.put("topic_data_stress0", 16);
        EXPECTED_SIZE.put("topic_data_vigor0", 24);
        EXPECTED_SIZE.put("algo_stress0", 16); EXPECTED_SIZE.put("algo_stress1", 16);
        EXPECTED_SIZE.put("algo_wear_angle0", 16); EXPECTED_SIZE.put("algo_wrist_tilt0", 16);
        EXPECTED_SIZE.put("canopus_sleep_stage0", SLEEP_RECORD_SIZE);
        EXPECTED_SIZE.put("canopus_sleep_summary0", SLEEP_RECORD_SIZE);
    }

    private static boolean compatible(String name, byte[] payload) {
        if (payload.length == 0) return false;
        Integer size = EXPECTED_SIZE.get(name);
        return size == null || payload.length % size == 0;
    }

    private static String resolveTopicName(Frame frame, Map<Integer, String> nodes) {
        if ((frame.flags & FLAG_CANOPUS_VIRTUAL) != 0) {
            if (frame.topicId == VIRTUAL_TOPIC_SLEEP_STAGE) return "canopus_sleep_stage0";
            if (frame.topicId == VIRTUAL_TOPIC_SLEEP_SUMMARY) return "canopus_sleep_summary0";
            return "virtual_" + frame.topicId;
        }
        String declared = nodes.get(frame.topicId);
        String dynamic = DYNAMIC.get(frame.topicId);
        if (declared != null && compatible(declared, frame.payload)) return declared;
        if (dynamic != null && compatible(dynamic, frame.payload)) return dynamic;
        if (declared != null) return declared;
        if (dynamic != null) return dynamic;
        String legacy = LEGACY.get(frame.topicId);
        return legacy != null ? legacy : "topic_" + frame.topicId;
    }

    private static String unavailableReason(String name) {
        switch (name) {
            case "algo_all_day_event0": return "56B 事件结构尚未确认";
            case "algo_stress0": return "压力过程节点保持禁用，结果见 algo_stress1";
            case "algo_hrv0":
            case "algo_hrv2": return "实例 0/2 输出布局尚未确认";
            case "algo_wear_angle0": return "角度编码尚未确认";
            case "algo_blood_oxygen0":
            case "algo_blood_oxygen1": return "候选中间值，最终血氧见 topic_data_spo20";
            case "compass0": return "融合数据含义尚未确认";
            case "gnss0":
            case "gnss_satellite0": return "定位字段尚未确认";
            default: return "尚未确认解析格式";
        }
    }

    // ---- Charts ----------------------------------------------------------

    private static List<double[]> decimate(List<double[]> source) {
        List<double[]> sorted = new ArrayList<>(source);
        Collections.sort(sorted, new Comparator<double[]>() {
            @Override public int compare(double[] a, double[] b) { return Double.compare(a[0], b[0]); }
        });
        if (sorted.size() <= 280) return sorted;
        double minT = sorted.get(0)[0];
        double maxT = sorted.get(sorted.size() - 1)[0];
        if (maxT <= minT) maxT = minT + 1;
        double[][] minP = new double[CHART_BUCKETS][];
        double[][] maxP = new double[CHART_BUCKETS][];
        for (double[] p : sorted) {
            int b = (int) Math.floor((p[0] - minT) / (maxT - minT) * (CHART_BUCKETS - 1));
            if (b < 0) b = 0;
            if (b >= CHART_BUCKETS) b = CHART_BUCKETS - 1;
            if (minP[b] == null || p[1] < minP[b][1]) minP[b] = p;
            if (maxP[b] == null || p[1] > maxP[b][1]) maxP[b] = p;
        }
        List<double[]> out = new ArrayList<>();
        for (int b = 0; b < CHART_BUCKETS; b++) {
            double[] lo = minP[b], hi = maxP[b];
            if (lo == null) continue;
            if (hi == null || hi == lo) {
                out.add(lo);
            } else if (lo[0] <= hi[0]) {
                out.add(lo); out.add(hi);
            } else {
                out.add(hi); out.add(lo);
            }
        }
        return out;
    }

    // ---- Binary helpers --------------------------------------------------

    private static int readUpTo(InputStream in, byte[] buf, int off, int len) throws IOException {
        int total = 0;
        while (total < len) {
            int n = in.read(buf, off + total, len - total);
            if (n < 0) break;
            total += n;
        }
        return total;
    }

    private static void skipFully(InputStream in, long count) throws IOException {
        long left = count;
        while (left > 0) {
            long skipped = in.skip(left);
            if (skipped <= 0) {
                if (in.read() < 0) return;
                skipped = 1;
            }
            left -= skipped;
        }
    }

    private static long u16(byte[] b, int o) {
        return (b[o] & 0xffL) | ((b[o + 1] & 0xffL) << 8);
    }
    private static long u32(byte[] b, int o) {
        return (b[o] & 0xffL) | ((b[o + 1] & 0xffL) << 8)
                | ((b[o + 2] & 0xffL) << 16) | ((b[o + 3] & 0xffL) << 24);
    }
    private static int i32(byte[] b, int o) {
        return (int) u32(b, o);
    }
    private static long u64(byte[] b, int o) {
        return u32(b, o) | (u32(b, o + 4) << 32);
    }
    private static float f32(byte[] b, int o) {
        return Float.intBitsToFloat(i32(b, o));
    }

    // ---- Formatting ------------------------------------------------------

    private static boolean finiteInRange(double value, double min, double max) {
        return Double.isFinite(value) && value >= min && value <= max;
    }
    private static boolean validBpm(int value) {
        return value >= 1 && value <= 250;
    }
    private static boolean validStress(int value) {
        return value >= 1 && value <= 100;
    }
    private static boolean validPercent(int value) {
        return value >= 1 && value <= 100;
    }
    private static boolean stressLevelMatches(int level, int score) {
        if (level == 0) return score >= 81 && score <= 100;
        if (level == 1) return score >= 51 && score <= 80;
        if (level == 2) return score >= 26 && score <= 50;
        if (level == 3) return score >= 1 && score <= 25;
        return false;
    }
    private static String bpmText(int value) {
        return validBpm(value) ? value + " BPM" : "—";
    }
    private static String stressText(int value) {
        return validStress(value) ? value + " 分" : "—";
    }
    private static String percentText(int value) {
        return validPercent(value) ? value + "%" : "—";
    }
    private static String stressLevelLabel(int level) {
        switch (level) {
            case 0: return "重度";
            case 1: return "中度";
            case 2: return "轻度";
            case 3: return "放松";
            default: return "未知等级 " + level;
        }
    }
    private static String sleepEventLabel(int code) {
        switch (code) {
            case 0: return "入睡起始标记";
            case 1: return "扩展汇总报告";
            case 2: return "睡眠记录停止";
            case 3: return "SLEEPING";
            case 4: return "AWAKE";
            case 5: return "SLEEPING_REAL";
            case 6: return "智能唤醒浅睡";
            default: return "未知事件 " + code;
        }
    }
    private static String vitalityStageLabel(int stage) {
        switch (stage) {
            case 0: return "目标已达成/无建议";
            case 1: return "下一目标 30";
            case 2: return "下一目标 60";
            case 3: return "下一目标 100";
            default: return "未知阶段 " + stage;
        }
    }
    private static String wristTiltLabel(int code) {
        switch (code) {
            case 0: return "空闲/复位";
            case 1: return "抬腕（UP）";
            case 2: return "放腕（DOWN）";
            default: return "未知事件 " + code;
        }
    }
    private static String hrZoneLabel(int zone) {
        switch (zone) {
            case 0: return "<50%";
            case 1: return "50–60%";
            case 2: return ">60–70%";
            case 3: return ">70–80%";
            case 4: return ">80–90%";
            case 5: return ">90%";
            case 6: return "参考最大心率缺失";
            default: return "未知区间";
        }
    }
    private static String formatTimestampMs(long ms) {
        if (ms <= 0) return "—";
        java.text.SimpleDateFormat fmt = new java.text.SimpleDateFormat(
                "yyyy-MM-dd HH:mm:ss", Locale.getDefault());
        return fmt.format(new java.util.Date(ms));
    }
    private static String formatTimestampMsIfPresent(long ms) {
        return ms > 0 ? formatTimestampMs(ms) : "—";
    }
    private static String formatDuration(long ms) {
        if (ms <= 0) return "0m";
        long totalSeconds = Math.round(ms / 1000.0);
        long hours = totalSeconds / 3600;
        long minutes = (totalSeconds % 3600) / 60;
        long seconds = totalSeconds % 60;
        if (hours > 0) {
            return hours + "h" + String.format(Locale.US, "%02dm", minutes);
        }
        if (minutes > 0) {
            return minutes + "m" + String.format(Locale.US, "%02ds", seconds);
        }
        return totalSeconds + "s";
    }
    private static double round(double v, int places) {
        double factor = Math.pow(10, places);
        return Math.round(v * factor) / factor;
    }
    private static String formatCount(long v) { return String.format(Locale.US, "%,d", v); }
    private static String fmtNum(double v, int places) {
        return String.format(Locale.US, "%." + places + "f", v);
    }
    private static String fmtRange(double a, double b) {
        return fmtNum(a, 1) + " – " + fmtNum(b, 1);
    }
    private static String join(List<String> list, String sep) {
        StringBuilder sb = new StringBuilder();
        for (int i = 0; i < list.size(); i++) {
            if (i > 0) sb.append(sep);
            sb.append(list.get(i));
        }
        return sb.toString();
    }
    private static String formatBytes(long bytes) {
        if (bytes < 1024) return bytes + " B";
        if (bytes < 1024 * 1024) return fmtNum(bytes / 1024.0, 1) + " KiB";
        return fmtNum(bytes / (1024.0 * 1024.0), 2) + " MiB";
    }
}
