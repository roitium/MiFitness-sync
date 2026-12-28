import { View } from "nsh";
import { relayState } from "../../store";
import { RelayConfigForm } from "./RelayConfigForm";
import { RelayInfo } from "./RelayInfo";

export function RelayPanel() {
  return (
    <View style={{ width: "100%", gap: 0 }}>
      <RelayConfigForm />
      <RelayInfo />
    </View>
  );
}
