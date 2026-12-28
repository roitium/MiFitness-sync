import { Text, View, type JSX } from "nsh";
import {
  colors,
  groupStyle,
  sectionHeaderStyle,
  sectionStyle,
  sectionTitleStyle,
} from "../styles";

export function Section(props: {
  title?: string;
  subtitle?: string;
  meta?: string;
  children: JSX.Element;
}) {
  return (
    <View style={sectionStyle}>
      <If when={props.title || props.meta}>
        <View style={sectionHeaderStyle}>
          <If when={props.title}>
            <Text style={sectionTitleStyle}>{props.title}</Text>
          </If>
          <If when={props.meta}>
            <Text style={{ fontSize: 13, color: colors.textMuted }}>
              {props.meta}
            </Text>
          </If>
        </View>
      </If>
      <View style={{ gap: 6 }}>
        {props.children}
        <If when={props.subtitle}>
          <Text
            style={{
              paddingHorizontal: 2,
              fontSize: 13,
              lineHeight: 18,
              color: colors.textMuted,
            }}
          >
            {props.subtitle}
          </Text>
        </If>
      </View>
    </View>
  );
}

/** Borderless inset group that holds rows, fields or controls. */
export function Group(props: {
  style?: Record<string, unknown>;
  children: JSX.Element;
}) {
  return <View style={{ ...groupStyle, ...(props.style ?? {}) }}>{props.children}</View>;
}

export function Divider() {
  return <View style={{ width: "100%", height: 1, backgroundColor: colors.separator }} />;
}

export function ListSeparator() {
  return (
    <View
      style={{
        height: 1,
        marginLeft: 16,
        marginRight: 16,
        backgroundColor: colors.separator,
      }}
    />
  );
}

export function EmptyHint(props: { children: string }) {
  return (
    <View style={{ paddingHorizontal: 16, paddingVertical: 16 }}>
      <Text style={{ fontSize: 15, lineHeight: 21, color: colors.textMuted }}>
        {props.children}
      </Text>
    </View>
  );
}

/** Inline footnote only. Action feedback is delivered by the toast system. */
export function Notice(props: {
  children: string;
  tone?: "error" | "success" | "warning";
}) {
  return (
    <View style={{ paddingHorizontal: 2, paddingVertical: 2 }}>
      <Text
        style={{
          fontSize: 13,
          lineHeight: 18,
          color:
            props.tone === "error"
              ? colors.danger
              : props.tone === "warning"
                ? colors.textMuted
                : colors.textSecondary,
        }}
      >
        {props.children}
      </Text>
    </View>
  );
}
