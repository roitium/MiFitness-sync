import { Overlay, Text, View } from "nsh";
import { Toast, ToastStack } from "nsh/base";
import { toastItems, type ToastTone } from "../toast";

function toneColor(tone: ToastTone) {
  if (tone === "success") return "#30D158";
  if (tone === "warning") return "#FF9F0A";
  if (tone === "error") return "#FF453A";
  return "#0A84FF";
}

function toneSymbol(tone: ToastTone) {
  if (tone === "success") return "✓";
  if (tone === "warning") return "!";
  if (tone === "error") return "✕";
  return "i";
}

/** System-style floating toast pill, rendered above everything at the bottom. */
export function ToastHost() {
  return (
    <If when={toastItems().length > 0}>
      <Overlay style={{ left: 0, right: 0, bottom: 78, alignItems: "center" }} margin={14}>
        <ToastStack placement="bottomCenter" style={{ width: "100%", alignItems: "center" }}>
          <Each of={toastItems()} key={(item) => item.id}>
            {(item) => (
              <Toast
                transitionStatus="present"
                role={item().tone === "error" ? "alert" : "status"}
                style={{ marginTop: 8, alignItems: "center" }}
              >
                <View
                  style={{
                    flexDirection: "row",
                    alignItems: "center",
                    gap: 8,
                    paddingHorizontal: 16,
                    paddingVertical: 11,
                    borderRadius: 22,
                    backgroundColor: "rgba(28,28,30,0.94)",
                    maxWidth: 360,
                  }}
                >
                  <View
                    style={{
                      width: 18,
                      height: 18,
                      borderRadius: 9,
                      alignItems: "center",
                      justifyContent: "center",
                      backgroundColor: toneColor(item().tone),
                    }}
                  >
                    <Text style={{ fontSize: 11, fontWeight: "800", color: "#FFFFFF" }}>
                      {toneSymbol(item().tone)}
                    </Text>
                  </View>
                  <Text
                    style={{
                      flexShrink: 1,
                      fontSize: 14,
                      lineHeight: 19,
                      fontWeight: "600",
                      color: "#FFFFFF",
                    }}
                  >
                    {item().message}
                  </Text>
                </View>
              </Toast>
            )}
          </Each>
        </ToastStack>
      </Overlay>
    </If>
  );
}
