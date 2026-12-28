import { Group, Section } from "../components/Section";
import { InfoList, type InfoItem } from "../components/InfoList";
import type { Cap1SummarySection as SummarySectionData } from "../types";

/** One flat summary block. Every value stays an accessor so rows update only
 * when the analysed result itself changes. */
export function AnalysisSummarySection(props: {
  section: () => SummarySectionData;
}) {
  const rows = () =>
    props.section().items.map((item, index) => {
      const row: InfoItem = {
        key: String(index),
        label: item.label,
        value: () => props.section().items[index].value,
      };
      return row;
    });

  return (
    <Section
      title={props.section().title}
      meta={`${props.section().items.length} 项`}
    >
      <Group style={{ paddingHorizontal: 0, paddingVertical: 0, gap: 0 }}>
        <InfoList items={rows()} />
      </Group>
    </Section>
  );
}
