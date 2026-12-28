import { Scroll, View, type JSX } from "nsh";
import { colors } from "../styles";
export function TabScreen(props: {
  visible?: boolean;
  insetBottom?: boolean;
  children: JSX.Element;
}) {
  return (
    <Scroll
      style={{
        flex: 1,
        marginBottom: props.insetBottom ? "env(safe-area-inset-bottom)" : 0,
        width: "100%",
        display: props.visible === false ? "none" : "flex",
        backgroundColor: colors.page,
      }}
      keyboardDismissMode="on-drag"
      keyboardShouldPersistTaps="handled"
    >
      <View
        style={{
          width: "100%",
          boxSizing: "border-box",
          alignSelf: "stretch",
          paddingTop: 4,
          paddingBottom: 24,
          gap: 0,
        }}
      >
        {props.children}
      </View>
    </Scroll>
  );
}
