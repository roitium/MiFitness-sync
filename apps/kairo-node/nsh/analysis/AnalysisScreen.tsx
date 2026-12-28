import { cleanup, Scroll, Text, View } from "nsh";
import { retryCap1Analysis, closeCap1AnalysisPage } from "../actions";
import { PressButton } from "../components/ui";
import { Group, Section } from "../components/Section";
import {
  cap1AnalysisBusy,
  cap1AnalysisError,
  cap1AnalysisResult,
  cap1AnalysisTarget,
} from "../store";
import { colors } from "../styles";
import { AnalysisChartSection } from "./AnalysisChartSection";
import { AnalysisSleepSection } from "./AnalysisSleepSection";
import { AnalysisSummarySection } from "./AnalysisSummarySection";

function AnalysisLoading() {
  const target = cap1AnalysisTarget;
  return (
    <Section title="正在分析">
      <Group>
        <Text style={{ fontSize: 14, lineHeight: 21, color: colors.text }}>
          正在本地解析 CAP1 文件并生成趋势图，文件较大时需要几秒钟。
        </Text>
        <Text
          style={{
            fontSize: 12,
            color: colors.textMuted,
            fontFamily: "monospace",
            numberOfLines: 1,
            textOverflow: "ellipsis",
          }}
        >
          {target()?.name ?? ""}
        </Text>
      </Group>
    </Section>
  );
}

function AnalysisError() {
  return (
    <Section title="分析失败">
      <Group>
        <Text style={{ fontSize: 13, lineHeight: 20, color: colors.danger }}>
          {cap1AnalysisError()}
        </Text>
        <PressButton label="重新分析" onPress={() => retryCap1Analysis()} />
      </Group>
    </Section>
  );
}

function AnalysisUnavailable(props: { labels: () => string[] }) {
  return (
    <If when={props.labels().length > 0}>
      <View
        style={{
          width: "100%",
          boxSizing: "border-box",
          paddingHorizontal: 18,
          paddingTop: 18,
          paddingBottom: 8,
        }}
      >
        <Text style={{ fontSize: 11, lineHeight: 16, color: colors.textMuted }}>
          {`暂无法分析的传感器：${props.labels().join("、")}`}
        </Text>
      </View>
    </If>
  );
}

export function AnalysisScreen() {
  cleanup(closeCap1AnalysisPage);

  const overview = () => {
    const result = cap1AnalysisResult();
    return result && result.summary.length > 0 ? result.summary[0] : undefined;
  };
  const detailSections = () => cap1AnalysisResult()?.summary.slice(1) ?? [];
  const charts = () => cap1AnalysisResult()?.charts ?? [];
  const sleep = () => cap1AnalysisResult()?.sleep;
  const unavailable = () => cap1AnalysisResult()?.unavailable ?? [];
  const ready = () =>
    !cap1AnalysisBusy() && !cap1AnalysisError() && cap1AnalysisResult() != null;

  return (
    <View
      style={{
        flex: 1,
        width: "100%",
        backgroundColor: colors.page,
        overflow: "hidden",
      }}
    >
      <Text style={{ paddingHorizontal: 16, paddingTop: 12, fontSize: 13, color: colors.textMuted }}>
        {cap1AnalysisTarget()?.name ?? ""}
      </Text>
      <Scroll
        style={{ flex: 1, width: "100%", backgroundColor: colors.page }}
        keyboardDismissMode="on-drag"
        keyboardShouldPersistTaps="handled"
      >
        <View
          style={{
            width: "100%",
            boxSizing: "border-box",
            alignSelf: "stretch",
            paddingBottom: "calc(env(safe-area-inset-bottom) + 24px)",
            gap: 0,
          }}
        >
          <If when={cap1AnalysisBusy()}>
            <AnalysisLoading />
          </If>
          <If when={!cap1AnalysisBusy() && Boolean(cap1AnalysisError())}>
            <AnalysisError />
          </If>
          <If when={ready()}>
            <View style={{ width: "100%" }}>
              <If when={overview()}>
                <AnalysisSummarySection section={() => overview()!} />
              </If>
              <If when={sleep()}>
                <AnalysisSleepSection sleep={() => sleep()!} />
              </If>
              <Each of={charts()} key={(chart) => chart.id}>
                {(chart, index) => (
                  <AnalysisChartSection chart={chart} index={index} />
                )}
              </Each>
              <Each of={detailSections()} key="index">
                {(section) => <AnalysisSummarySection section={section} />}
              </Each>
              <AnalysisUnavailable labels={unavailable} />
            </View>
          </If>
        </View>
      </Scroll>
    </View>
  );
}
