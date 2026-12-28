import { Icon, TabBar, type TabBarItem } from "nsh/mobile";
import { captureActive } from "../store";
import { colors } from "../styles";

function icon(path: string) {
  return (
    <Icon
      svg={`<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path stroke="#738198" stroke-width="2" stroke-linejoin="round" stroke-linecap="round" fill="none" d="${path}"/></svg>`}
    />
  );
}

const home = icon("M3 10L12 3L21 10V21H15V14H9V21H3Z");
const records = icon("M5 3H19V21H5ZM9 8H15M9 12H15M9 16H12");
const tools = icon("M3 3H10V10H3ZM14 3H21V10H14ZM3 14H10V21H3ZM14 14H21V21H14Z");
const settings = icon("M3 7H6M10 7H21M3 17H14M18 17H21M6 4H10V10H6ZM14 14H18V20H14Z");

function tabItems(): TabBarItem[] {
  return [
    { title: "首页", icon: home, badge: captureActive() ? "" : undefined },
    { title: "记录", icon: records },
    { title: "工具", icon: tools },
    { title: "设置", icon: settings },
  ];
}

export function BottomNav(props: { selected: number; onChange: (index: number) => void }) {
  return (
    <TabBar
      items={tabItems()}
      selectedIndex={props.selected}
      onChange={(event) => props.onChange(event.index)}
      style={{
        backgroundColor: colors.surface,
        accentColor: colors.accent,
        borderTopWidth: 1,
        borderTopColor: colors.border,
      }}
    />
  );
}
