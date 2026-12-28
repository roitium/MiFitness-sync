import { Canvas, signal, Text, View } from "nsh";
import { Group, Section } from "../components/Section";
import { colors } from "../styles";
import type { Cap1Chart } from "../types";
import {
  chartSeriesColor,
  drawSensorChart,
  formatChartTime,
} from "./chartDraw";

export function AnalysisChartSection(props: {
  chart: () => Cap1Chart;
  index: () => number;
}) {
  const hidden = signal<Record<string, boolean>>({});
  const chart = () => props.chart();

  const toggleSeries = (name: string) => {
    const next = { ...hidden() };
    next[name] = !next[name];
    hidden.set(next);
  };

  return (
    <Section
      title={chart().title}
      subtitle={chart().subtitle}
      meta={`${chart().step ? "阶梯 · " : ""}${formatChartTime(chart().durationSec)}`}
    >
      <Group>
        <View
          style={{
            width: "100%",
            flexDirection: "row",
            flexWrap: "wrap",
            gap: 7,
          }}
        >
          <Each of={chart().series} key={(series) => series.name}>
            {(series, index) => (
              <View
                role="button"
                onPress={() => toggleSeries(series().name)}
                activeStyle={{ opacity: 0.66 }}
                style={{
                  flexDirection: "row",
                  alignItems: "center",
                  gap: 6,
                  paddingHorizontal: 9,
                  paddingVertical: 5,
                  borderRadius: 999,
                  borderWidth: 1,
                  borderColor: colors.border,
                  backgroundColor: colors.surfaceTint,
                  opacity: hidden()[series().name] ? 0.42 : 1,
                }}
              >
                <View
                  style={{
                    width: 7,
                    height: 7,
                    borderRadius: 4,
                    backgroundColor: chartSeriesColor(index()),
                  }}
                />
                <Text
                  style={{
                    fontSize: 11,
                    fontWeight: "600",
                    color: colors.textSecondary,
                  }}
                >
                  {series().name}
                </Text>
              </View>
            )}
          </Each>
        </View>
        <View
          style={{
            width: "100%",
            height: 196,
            backgroundColor: "#f8fafc",
            borderWidth: 1,
            borderColor: colors.separator,
            borderRadius: 10,
            overflow: "hidden",
          }}
        >
          <Canvas
            style={{ width: "100%", height: 196 }}
            draw={(cx, size) =>
              drawSensorChart(cx, size, chart(), hidden())
            }
          />
        </View>
        <Text style={{ fontSize: 11, lineHeight: 16, color: colors.textMuted }}>
          点按图例可隐藏或显示对应曲线。
        </Text>
      </Group>
    </Section>
  );
}
