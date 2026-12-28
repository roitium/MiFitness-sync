import { List, Text, View } from "nsh";
import { colors, radius, rowStyle } from "../styles";
import { ListSeparator } from "./Section";

export interface InfoItem {
  key: string;
  label: string;
  /** Accessor so a row reads the signal inside its own reactive binding. */
  value: () => string;
}

function InfoRow(props: { item: () => InfoItem }) {
  return (
    <View style={rowStyle}>
      <Text style={{ fontSize: 14, color: colors.textSecondary }}>
        {props.item().label}
      </Text>
      <Text
        style={{
          fontSize: 14,
          fontWeight: "500",
          color: colors.text,
          flexShrink: 1,
          textAlign: "right",
        }}
      >
        {props.item().value()}
      </Text>
    </View>
  );
}

/** Key/value rows rendered by a native recycling List in the page's own
 * scroll viewport. */
export function InfoList(props: { items: readonly InfoItem[] }) {
  return (
    <List
      viewport="parent"
      each={props.items}
      keyExtractor={(item) => item.key}
      estimatedItemSize={48}
      style={{ width: "100%", backgroundColor: colors.surface, borderRadius: radius.panel, overflow: "hidden" }}
      separator={<ListSeparator />}
    >
      {(item) => <InfoRow item={item} />}
    </List>
  );
}
