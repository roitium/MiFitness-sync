import { Text, View, type JSX } from "nsh";
import { buttonStyle, colors, inputStyle } from "../styles";

export function PressButton(props: {
  label: string;
  onPress: () => void | Promise<void>;
  quiet?: boolean;
  compact?: boolean;
  disabled?: boolean;
  full?: boolean;
  destructive?: boolean;
}) {
  return (
    <View
      role="button"
      accessibilityLabel={props.label}
      accessibilityState={{ disabled: Boolean(props.disabled) }}
      onPress={() => {
        if (!props.disabled) props.onPress();
      }}
      activeStyle={{ opacity: 0.55 }}
      style={{
        ...buttonStyle,
        backgroundColor: props.quiet ? colors.accentSoft : "#205DC6",
        ...(props.destructive ? { backgroundColor: props.quiet ? colors.dangerSoft : "#BA303C" } : null),
        ...(props.full ? { alignSelf: "stretch" } : null),
        ...(props.compact ? { paddingHorizontal: 11 } : null),
        opacity: props.disabled ? 0.55 : 1,
      }}
    >
      <Text
        style={{
          fontSize: props.compact ? 14 : 15,
          lineHeight: 20,
          fontWeight: "600",
          textAlign: "center",
          color: props.quiet
            ? props.destructive
              ? colors.danger
              : colors.accent
            : "#FFFFFF",
        }}
      >
        {props.label}
      </Text>
    </View>
  );
}

/** Quiet, borderless stat cell with a large rounded value. */
export function MetricTile(props: { label: string; value: string }) {
  return (
    <View
      style={{
        flexBasis: 92,
        flexGrow: 1,
        minWidth: 92,
        paddingVertical: 6,
        paddingRight: 8,
        gap: 2,
      }}
    >
      <Text
        style={{
          fontSize: 12,
          fontWeight: "500",
          color: colors.textMuted,
        }}
      >
        {props.label}
      </Text>
      <Text
        style={{ fontSize: 20, fontWeight: "600", color: colors.text }}
      >
        {props.value}
      </Text>
    </View>
  );
}

export function CaptureChip(props: {
  label: string;
  selected: boolean;
  disabled?: boolean;
  onPress: () => void;
}) {
  return (
    <View
      role="button"
      accessibilityState={{ selected: props.selected, disabled: Boolean(props.disabled) }}
      onPress={() => {
        if (!props.disabled) props.onPress();
      }}
      activeStyle={{ opacity: 0.6 }}
      style={{
        ...buttonStyle,
        paddingHorizontal: 12,
        backgroundColor: props.selected ? "#205DC6" : colors.surfaceTint,
        opacity: props.disabled ? 0.35 : 1,
      }}
    >
      <Text
        style={{
          fontSize: 14,
          fontWeight: "500",
          color: props.selected ? "#FFFFFF" : colors.text,
        }}
      >
        {props.label}
      </Text>
    </View>
  );
}

/** iOS-style switch: green when on, neutral gray when off. */
export function ToggleSwitch(props: {
  checked: boolean;
  disabled?: boolean;
  onPress: () => void;
}) {
  return (
    <View
      role="switch"
      accessibilityState={{ checked: props.checked, disabled: Boolean(props.disabled) }}
      onPress={() => {
        if (!props.disabled) props.onPress();
      }}
      activeStyle={{ opacity: 0.7 }}
      style={{
        width: 51,
        height: 31,
        borderRadius: 15.5,
        padding: 2,
        justifyContent: "center",
        backgroundColor: props.checked ? colors.accent : colors.border,
        opacity: props.disabled ? 0.35 : 1,
        flexShrink: 0,
      }}
    >
      <View
        style={{
          width: 27,
          height: 27,
          borderRadius: 13.5,
          backgroundColor: "#FFFFFF",
          alignSelf: props.checked ? "flex-end" : "flex-start",
        }}
      />
    </View>
  );
}

/** Compact status: colored dot plus quiet label, no enclosing box. */
export function StatusBadge(props: {
  label: string;
  tone: "neutral" | "success" | "warning" | "accent";
}) {
  const fg = () =>
    props.tone === "success"
      ? colors.success
      : props.tone === "warning"
        ? colors.warning
        : props.tone === "accent"
          ? colors.accent
          : colors.textMuted;
  return (
    <View style={{ flexDirection: "row", alignItems: "center", gap: 5 }}>
      <View
        style={{ width: 7, height: 7, borderRadius: 3.5, backgroundColor: fg() }}
      />
      <Text style={{ fontSize: 13, fontWeight: "500", color: fg() }}>
        {props.label}
      </Text>
    </View>
  );
}

/** Inset grouped text field with optional footnote. */
export function Field(props: { label: string; hint?: string; children: JSX.Element }) {
  return (
    <View style={{ width: "100%", gap: 6 }}>
      <Text style={{ fontSize: 13, fontWeight: "500", color: colors.textSecondary }}>
        {props.label}
      </Text>
      {props.children}
      <If when={props.hint}>
        <Text style={{ fontSize: 12, lineHeight: 17, color: colors.textMuted }}>
          {props.hint}
        </Text>
      </If>
    </View>
  );
}

/** Grouped list row with optional value and disclosure chevron. */
export function NavRow(props: {
  label: string;
  value?: string;
  onPress?: () => void;
  disabled?: boolean;
  destructive?: boolean;
}) {
  return (
    <View
      role={props.onPress ? "button" : "text"}
      accessibilityLabel={props.label}
      onPress={() => {
        if (props.onPress && !props.disabled) props.onPress();
      }}
      activeStyle={{ opacity: 0.65 }}
      style={{
        width: "100%",
        minHeight: 50,
        flexDirection: "row",
        alignItems: "center",
        gap: 10,
        paddingVertical: 12,
        opacity: props.disabled ? 0.35 : 1,
      }}
    >
      <Text
        style={{
          flex: 1,
          fontSize: 16,
          color: props.destructive ? colors.danger : colors.text,
        }}
      >
        {props.label}
      </Text>
      <If when={props.value}>
        <Text
          style={{
            maxWidth: "48%",
            fontSize: 16,
            color: colors.textMuted,
            textAlign: "right",
          }}
        >
          {props.value ?? ""}
        </Text>
      </If>
      <If when={props.onPress}>
        <Text style={{ fontSize: 20, lineHeight: 22, color: colors.textMuted, fontWeight: "400" }}>
          ›
        </Text>
      </If>
    </View>
  );
}

/** Title + description on the left, a control on the right. */
export function SettingRow(props: {
  title: string;
  hint?: string;
  children?: JSX.Element;
}) {
  return (
    <View
      style={{
        width: "100%",
        flexDirection: "row",
        alignItems: "center",
        justifyContent: "space-between",
        gap: 14,
        paddingVertical: 4,
      }}
    >
      <View style={{ flex: 1, gap: 3 }}>
        <Text style={{ fontSize: 16, color: colors.text }}>{props.title}</Text>
        <If when={props.hint}>
          <Text style={{ fontSize: 12, lineHeight: 17, color: colors.textMuted }}>
            {props.hint}
          </Text>
        </If>
      </View>
      {props.children}
    </View>
  );
}

export function ProgressBar(props: { progress: number; tint?: string }) {
  const value = Math.max(0, Math.min(100, props.progress));
  return (
    <View
      style={{
        width: "100%",
        height: 5,
        borderRadius: 2.5,
        backgroundColor: colors.surfaceTint,
        overflow: "hidden",
      }}
    >
      <View
        style={{
          width: `${value}%`,
          height: 5,
          borderRadius: 2.5,
          backgroundColor: props.tint ?? colors.accent,
        }}
      />
    </View>
  );
}

export const fieldInputStyle = inputStyle;
