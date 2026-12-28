import { View } from "nsh";
import { ModuleBootSection } from "./modules/ModuleBootSection";
import { ModuleDeviceInfo } from "./modules/ModuleDeviceInfo";
import { ModuleHeader } from "./modules/ModuleHeader";
import { ModuleFileUpload } from "./modules/ModuleFileUpload";
import { ModuleInstallProgress } from "./modules/ModuleInstallProgress";
import { ModuleList } from "./modules/ModuleList";

export function ModulePanel() {
  return (
    <View style={{ width: "100%" }}>
      <ModuleHeader />
      <ModuleInstallProgress />
      <ModuleFileUpload />
      <ModuleList />
      <ModuleBootSection />
      <ModuleDeviceInfo />
    </View>
  );
}
