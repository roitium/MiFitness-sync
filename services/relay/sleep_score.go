package main

import (
	"context"
	"encoding/json"
	"fmt"
	"math"
	"sort"
)

const (
	sleepScoreAlgorithm      = "kairo_sleep_v1"
	sleepScoreMinMainMinutes = 180.0
	sleepScoreDefaultTarget  = 480.0
	sleepScoreMinHistory     = 14
)

type sleepSummaryPayload struct {
	SessionID       string
	Revision        int64
	StartUnixMs     int64
	EndUnixMs       int64
	SleepDurationMs int64
	TotalSpanMs     int64
	StageDurations  [4]int64 // awake, light, deep, rem
	HasStageData    bool
}

type sleepReportPayload struct {
	SleepStartTs        int64
	SleepEndTs          int64
	EfficiencyPct       float64
	HasEfficiency       bool
	SleepLatencyMinutes float64
	HasLatency          bool
	LightMinutes        float64
	DeepMinutes         float64
	RemMinutes          float64
	HasStageData        bool
}

func sleepSummaryStageIndex(stage string) (int, bool) {
	switch stage {
	case "awake":
		return 0, true
	case "light":
		return 1, true
	case "deep":
		return 2, true
	case "rem":
		return 3, true
	default:
		return 0, false
	}
}

func readInt64(value any) (int64, bool) {
	f, ok := toFloat(value)
	if !ok || math.IsNaN(f) || math.IsInf(f, 0) {
		return 0, false
	}
	return int64(math.Round(f)), true
}

func parseSleepSummaryPayload(value any) (sleepSummaryPayload, bool) {
	raw, ok := value.(map[string]any)
	if !ok {
		return sleepSummaryPayload{}, false
	}
	// Health history stores the record envelope; latest metrics store the
	// summary object directly. Accept both forms for computations/backtests.
	if data, ok := raw["data"].(map[string]any); ok {
		if _, isRecord := raw["kind"]; isRecord {
			raw = data
		}
	}
	sessionID, _ := raw["sessionId"].(string)
	revision, okRevision := readInt64(raw["revision"])
	start, okStart := readInt64(raw["startUnixMs"])
	end, okEnd := readInt64(raw["endUnixMs"])
	if sessionID == "" || !okRevision || revision < 1 || !okStart || !okEnd || end <= start {
		return sleepSummaryPayload{}, false
	}
	summary := sleepSummaryPayload{
		SessionID:   sessionID,
		Revision:    revision,
		StartUnixMs: start,
		EndUnixMs:   end,
		TotalSpanMs: end - start,
	}
	if stats, ok := raw["stats"].(map[string]any); ok {
		if duration, ok := readInt64(stats["sleepDurationMs"]); ok && duration > 0 {
			summary.SleepDurationMs = duration
		}
		if span, ok := readInt64(stats["totalSpanMs"]); ok && span > 0 {
			summary.TotalSpanMs = span
		}
		if stages, ok := stats["stageDurationsMs"].([]any); ok && len(stages) >= 4 {
			parsed := true
			var total int64
			for i := 0; i < 4; i++ {
				ms, ok := readInt64(stages[i])
				if !ok || ms < 0 {
					parsed = false
					break
				}
				summary.StageDurations[i] = ms
				if i > 0 {
					total += ms
				}
			}
			if parsed && (total > 0 || raw["intervals"] == nil) {
				summary.HasStageData = true
			}
		}
	}
	if !summary.HasStageData {
		if intervals, ok := raw["intervals"].([]any); ok && len(intervals) > 0 {
			var total int64
			parsedAny := false
			for _, item := range intervals {
				interval, ok := item.(map[string]any)
				if !ok {
					continue
				}
				stageName, _ := interval["stage"].(string)
				stage, okStage := sleepSummaryStageIndex(stageName)
				stageStart, okIS := readInt64(interval["startUnixMs"])
				stageEnd, okIE := readInt64(interval["endUnixMs"])
				if !okStage || !okIS || !okIE || stageEnd <= stageStart {
					continue
				}
				summary.StageDurations[stage] += stageEnd - stageStart
				if stage > 0 {
					total += stageEnd - stageStart
				}
				parsedAny = true
			}
			if parsedAny {
				summary.HasStageData = true
				if summary.SleepDurationMs <= 0 {
					summary.SleepDurationMs = total
				}
			}
		}
	}
	if !summary.HasStageData {
		for i := 1; i < 4; i++ {
			summary.StageDurations[i] = 0
		}
	}
	if summary.SleepDurationMs <= 0 {
		return sleepSummaryPayload{}, false
	}
	return summary, true
}

func parseSleepReportPayload(value any) (sleepReportPayload, bool) {
	raw, ok := value.(map[string]any)
	if !ok {
		return sleepReportPayload{}, false
	}
	start, okStart := readInt64(raw["sleepStartTs"])
	end, okEnd := readInt64(raw["sleepEndTs"])
	if !okStart || !okEnd || end <= start {
		return sleepReportPayload{}, false
	}
	report := sleepReportPayload{SleepStartTs: start, SleepEndTs: end}
	if efficiency, ok := toFloat(raw["efficiencyPct"]); ok && efficiency > 0 && efficiency <= 100 {
		report.EfficiencyPct = efficiency
		report.HasEfficiency = true
	}
	if latency, ok := toFloat(raw["sleepLatencyMinutes"]); ok && latency >= 0 && latency <= 1440 {
		report.SleepLatencyMinutes = latency
		report.HasLatency = true
	}
	light, okLight := toFloat(raw["lightMinutes"])
	deep, okDeep := toFloat(raw["deepMinutes"])
	rem, okRem := toFloat(raw["remMinutes"])
	if okLight && okDeep && okRem && light >= 0 && deep >= 0 && rem >= 0 {
		report.LightMinutes = light
		report.DeepMinutes = deep
		report.RemMinutes = rem
		report.HasStageData = true
	}
	return report, true
}

func sleepReportMatchesSummary(report sleepReportPayload, summary sleepSummaryPayload) bool {
	const toleranceMS = int64(60_000)
	return absInt64(report.SleepStartTs-summary.StartUnixMs) <= toleranceMS &&
		absInt64(report.SleepEndTs-summary.EndUnixMs) <= toleranceMS
}

func absInt64(value int64) int64 {
	if value < 0 {
		return -value
	}
	return value
}

func clampSleepScore(value float64) float64 {
	if value < 0 {
		return 0
	}
	if value > 100 {
		return 100
	}
	return value
}

func roundSleepScore(value float64, places int) float64 {
	p := math.Pow(10, float64(places))
	return math.Round(value*p) / p
}

func medianFloat64(values []float64) float64 {
	if len(values) == 0 {
		return 0
	}
	ordered := append([]float64(nil), values...)
	sort.Float64s(ordered)
	mid := len(ordered) / 2
	if len(ordered)%2 == 1 {
		return ordered[mid]
	}
	return (ordered[mid-1] + ordered[mid]) / 2
}

// computeSleepScore operates on the inputs selected for one resolved session.
func computeSleepScore(summary sleepSummaryPayload, fields map[string]FieldValue, prior []sleepSummaryPayload, nap bool) (map[string]any, int64) {
	summaryField := fields["sleep_summary"]
	computedAt := summary.EndUnixMs
	if summaryField.SourceTS > computedAt {
		computedAt = summaryField.SourceTS
	}
	limitations := make([]string, 0, 4)
	if nap {
		computedAt = maxInt64(computedAt, summary.EndUnixMs)
		result := map[string]any{
			"algorithm":          sleepScoreAlgorithm,
			"status":             "nap",
			"score":              nil,
			"excluded":           true,
			"confidence":         "reference",
			"effectiveWeightPct": 0.0,
			"breakdown":          []map[string]any{},
			"durationMinutes":    roundSleepScore(float64(summary.SleepDurationMs)/60000, 1),
			"historyNights":      len(prior),
			"sessionId":          summary.SessionID,
			"revision":           summary.Revision,
			"startTs":            summary.StartUnixMs,
			"endTs":              summary.EndUnixMs,
			"computedAt":         computedAt,
			"limitations":        []string{"睡眠不足 3 小时或处于当地白天，按小睡排除，不参与睡眠评分"},
		}
		return result, computedAt
	}

	durationMin := float64(summary.SleepDurationMs) / 60000
	durationHistory := prior
	if len(durationHistory) > 28 {
		durationHistory = durationHistory[len(durationHistory)-28:]
	}
	targetMin := sleepScoreDefaultTarget
	if len(durationHistory) >= sleepScoreMinHistory {
		durations := make([]float64, 0, len(durationHistory))
		for _, night := range durationHistory {
			durations = append(durations, float64(night.SleepDurationMs)/60000)
		}
		targetMin = medianFloat64(durations)
		if targetMin < 420 {
			targetMin = 420
		}
		if targetMin > 540 {
			targetMin = 540
		}
	} else {
		limitations = append(limitations, "参考历史不足 14 晚，时长目标使用 8 小时")
	}
	if len(prior) < sleepScoreMinHistory {
		limitations = append(limitations, "参考历史不足 14 晚，规律性暂不参与评分")
	}

	ratio := durationMin / targetMin
	durationScore := 100.0
	switch {
	case ratio < 0.90:
		durationScore = clampSleepScore((ratio - 0.50) / 0.40 * 100)
	case ratio > 1.15:
		durationScore = math.Max(75, 100-(ratio-1.15)*50)
	}

	var matchingReport sleepReportPayload
	hasReport := false
	if reportField, ok := fields["sleep_report"]; ok && !reportField.Stale {
		if report, ok := parseSleepReportPayload(reportField.Value); ok && sleepReportMatchesSummary(report, summary) {
			matchingReport = report
			hasReport = true
			if reportField.SourceTS > computedAt {
				computedAt = reportField.SourceTS
			}
		}
	}
	efficiencyPct := 0.0
	if hasReport && matchingReport.HasEfficiency {
		efficiencyPct = matchingReport.EfficiencyPct
	} else if summary.TotalSpanMs > 0 {
		efficiencyPct = clampSleepScore(float64(summary.SleepDurationMs) / float64(summary.TotalSpanMs) * 100)
	}
	efficiencyScore := clampSleepScore((efficiencyPct - 55) / 35 * 100)
	continuityScore := efficiencyScore
	continuityDetail := fmt.Sprintf("睡眠效率 %.0f%%", efficiencyPct)
	if hasReport && matchingReport.HasLatency {
		latency := matchingReport.SleepLatencyMinutes
		latencyScore := clampSleepScore((120 - latency) / 100 * 100)
		continuityScore = 0.8*efficiencyScore + 0.2*latencyScore
		continuityDetail = fmt.Sprintf("睡眠效率 %.0f%% · 入睡潜伏期 %.0f 分钟", efficiencyPct, latency)
	} else {
		limitations = append(limitations, "未找到匹配的扩展报告，连续性仅按睡眠效率估算，入睡潜伏期未参与")
	}

	hasStructure := summary.HasStageData
	deepMS := float64(summary.StageDurations[2])
	remMS := float64(summary.StageDurations[3])
	if !hasStructure && hasReport && matchingReport.HasStageData {
		deepMS = matchingReport.DeepMinutes * 60000
		remMS = matchingReport.RemMinutes * 60000
		hasStructure = true
	}
	structureScore := 0.0
	deepPct := 0.0
	remPct := 0.0
	if hasStructure {
		totalMS := float64(summary.SleepDurationMs)
		deepPct = deepMS / totalMS * 100
		remPct = remMS / totalMS * 100
		deepScore := 100.0
		if deepPct < 15 {
			deepScore = clampSleepScore(deepPct / 15 * 100)
		} else if deepPct > 25 {
			deepScore = math.Max(60, 100-(deepPct-25)*2)
		}
		remScore := 100.0
		if remPct < 20 {
			remScore = clampSleepScore(remPct / 20 * 100)
		} else if remPct > 30 {
			remScore = math.Max(60, 100-(remPct-30)*2)
		}
		structureScore = (deepScore + remScore) / 2
	} else {
		limitations = append(limitations, "缺少最终分期阶段时长，睡眠结构项未参与")
	}

	type component struct {
		key    string
		label  string
		score  float64
		weight float64
		detail string
	}
	components := []component{
		{key: "duration", label: "睡眠时长", score: durationScore, weight: 30, detail: fmt.Sprintf("%.0f 分钟 / 目标 %.0f 分钟", durationMin, targetMin)},
		{key: "continuity", label: "睡眠连续性", score: continuityScore, weight: 25, detail: continuityDetail},
	}
	if hasStructure {
		components = append(components, component{key: "structure", label: "睡眠结构", score: structureScore, weight: 20, detail: fmt.Sprintf("深睡 %.1f%% · REM %.1f%%", deepPct, remPct)})
	}

	var hrvMs, hrvLower, hrvUpper float64
	hasHRV := false
	if night, ok := fields["hrv_night"]; ok {
		if baseline, ok := fields["hrv_baseline"]; ok {
			hrvMs, _ = toFloat(night.Value.(map[string]any)["averageMs"])
			bounds := baseline.Value.(map[string]any)
			hrvLower, _ = toFloat(bounds["lowerMs"])
			hrvUpper, _ = toFloat(bounds["upperMs"])
			computedAt = max(computedAt, night.SourceTS, baseline.SourceTS)
			hasHRV = true
		}
	}
	if hasHRV {
		hrvScore := 0.0
		switch {
		case hrvMs > hrvUpper:
			hrvScore = 100
		case hrvMs < hrvLower:
			hrvScore = clampSleepScore(70 * hrvMs / hrvLower)
		case hrvUpper > hrvLower:
			hrvScore = 70 + 30*(hrvMs-hrvLower)/(hrvUpper-hrvLower)
		default:
			hrvScore = 100
		}
		components = append(components, component{key: "hrv", label: "恢复（HRV）", score: hrvScore, weight: 15, detail: fmt.Sprintf("平均 %.1f ms · 基线 %.0f–%.0f ms", hrvMs, hrvLower, hrvUpper)})
	} else {
		limitations = append(limitations, "缺少有效的夜间 HRV 或基线，恢复项未参与评分")
	}

	rhythmScore := 0.0
	hasRhythm := false
	rhythmDeviationMin := 0.0
	if len(prior) >= sleepScoreMinHistory {
		recent := prior[len(prior)-sleepScoreMinHistory:]
		targetMid := (float64(summary.StartUnixMs) + float64(summary.EndUnixMs)) / 2
		const dayMillis = 1440.0 * 60000.0
		diffs := make([]float64, 0, len(recent))
		for _, night := range recent {
			mid := (float64(night.StartUnixMs) + float64(night.EndUnixMs)) / 2
			diff := math.Mod(mid-targetMid+dayMillis/2, dayMillis)
			if diff < 0 {
				diff += dayMillis
			}
			diff -= dayMillis / 2
			diffs = append(diffs, diff/60000)
		}
		rhythmDeviationMin = math.Abs(medianFloat64(diffs))
		if rhythmDeviationMin <= 30 {
			rhythmScore = 100
		} else if rhythmDeviationMin >= 120 {
			rhythmScore = 0
		} else {
			rhythmScore = clampSleepScore((120 - rhythmDeviationMin) / 90 * 100)
		}
		hasRhythm = true
		components = append(components, component{key: "rhythm", label: "作息规律", score: rhythmScore, weight: 10, detail: fmt.Sprintf("入睡中点偏离平日 %.0f 分钟", rhythmDeviationMin)})
	}

	effectiveWeight := 0.0
	weightedSum := 0.0
	breakdown := make([]map[string]any, 0, len(components))
	for _, item := range components {
		effectiveWeight += item.weight
		weightedSum += item.score * item.weight / 100
		breakdown = append(breakdown, map[string]any{
			"key":      item.key,
			"label":    item.label,
			"score":    roundSleepScore(item.score, 1),
			"weight":   item.weight,
			"weighted": roundSleepScore(item.score*item.weight/100, 1),
			"detail":   item.detail,
		})
	}
	status := "insufficient"
	confidence := "reference"
	var scoreValue any // nil unless the score is sufficient
	if effectiveWeight >= 70 {
		finalScore := roundSleepScore(weightedSum/effectiveWeight*100, 1)
		scoreValue = finalScore
		if effectiveWeight >= 100 && hasRhythm && hasHRV && hasStructure {
			status = "ok"
			confidence = "full"
		} else {
			status = "partial"
		}
	}
	if status == "insufficient" {
		limitations = append(limitations, "有效权重不足 70%，暂不生成睡眠评分")
	}

	result := map[string]any{
		"algorithm":             sleepScoreAlgorithm,
		"status":                status,
		"score":                 scoreValue,
		"excluded":              false,
		"confidence":            confidence,
		"effectiveWeightPct":    roundSleepScore(effectiveWeight, 1),
		"breakdown":             breakdown,
		"durationMinutes":       roundSleepScore(durationMin, 1),
		"targetDurationMinutes": roundSleepScore(targetMin, 1),
		"historyNights":         len(prior),
		"deepPct":               roundSleepScore(deepPct, 1),
		"remPct":                roundSleepScore(remPct, 1),
		"sessionId":             summary.SessionID,
		"revision":              summary.Revision,
		"startTs":               summary.StartUnixMs,
		"endTs":                 summary.EndUnixMs,
		"computedAt":            computedAt,
		"limitations":           limitations,
	}
	if hasReport && matchingReport.HasEfficiency {
		result["efficiencyPct"] = roundSleepScore(efficiencyPct, 0)
	}
	if hasReport && matchingReport.HasLatency {
		result["latencyMinutes"] = roundSleepScore(matchingReport.SleepLatencyMinutes, 0)
	}
	if hasHRV {
		result["hrvMs"] = roundSleepScore(hrvMs, 1)
		result["hrvBaseline"] = map[string]any{"lowerMs": hrvLower, "upperMs": hrvUpper}
	}
	if hasRhythm {
		result["rhythmDeviationMinutes"] = roundSleepScore(rhythmDeviationMin, 1)
	}
	return result, computedAt
}

func maxInt64(a, b int64) int64 {
	if a > b {
		return a
	}
	return b
}

// backfillSleepScore computes metrics.sleep_score for an existing database
// after a relay upgrade, before it starts serving clients.
func (s *Store) backfillSleepScore(ctx context.Context) error {
	tx, err := s.db.BeginTx(ctx, nil)
	if err != nil {
		return err
	}
	defer tx.Rollback()
	rec, err := loadLatestRecord(ctx, tx)
	if err != nil {
		return err
	}
	changed, err := refreshLatestSleepTx(ctx, tx, rec, nowMillis())
	if err != nil || !changed {
		return err
	}
	rec.Version++
	metricsJSON, err := json.Marshal(rec.Metrics)
	if err != nil {
		return err
	}
	if _, err := tx.ExecContext(ctx, `UPDATE device_latest SET version = ?, metrics_json = ? WHERE id = 1`,
		rec.Version, string(metricsJSON)); err != nil {
		return err
	}
	return tx.Commit()
}
