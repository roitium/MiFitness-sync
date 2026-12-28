import { Text, View, type JSX } from "nsh";
import { Input, Slider } from "nsh/base";
import {
  cancelVibrate,
  deleteUiTemplate,
  fillUiTemplate,
  installWatchface,
  openUiTemplate,
  queryDeviceCaps,
  queryDisplayInfo,
  querySystemInfo,
  refreshDeviceState,
  sendNotification,
  setBrightness,
  setWakelock,
  uploadUiTemplate,
  vibrateDuration,
  vibratePattern,
  vibratePreset,
  wakeDisplay,
} from "../../actions";
import { emptyWatchfaceSnapshot } from "../../defaults";
import {
  deviceActionDisabled,
  deviceCapabilities,
  deviceSendingState,
  deviceState,
  form,
} from "../../store";
import { colors, inputStyle } from "../../styles";
import { Group, Section } from "../Section";
import {
  Field as FormField,
  MetricTile,
  PressButton,
  ProgressBar,
  SettingRow,
  StatusBadge,
  ToggleSwitch,
} from "../ui";

const input = { ...inputStyle, fontSize: 16, paddingVertical: 10 };

const PRESETS = [
  { id: "click", label: "轻点" },
  { id: "double_click", label: "双击" },
  { id: "heavy", label: "重击" },
  { id: "alert", label: "提醒" },
  { id: "tick", label: "滴答" },
] as const;

function FormFieldText(props: { label: string; hint?: string; children: JSX.Element }) {
  return <FormField label={props.label} hint={props.hint}>{props.children}</FormField>;
}

export function DeviceStatus() {
  const snapshot = deviceState;
  const caps = deviceCapabilities;
  return (
    <View style={{ width: "100%" }}>
      <Section title="手环状态">
        <Group>
          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
            <MetricTile
              label="会话"
              value={snapshot().authenticated ? "就绪" : "等待"}
            />
            <MetricTile label="通道" value={snapshot().busy ? "执行中" : "空闲"} />
            <MetricTile label="队列" value={String(snapshot().queued)} />
          </View>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 8 }}>
            <StatusBadge
              label={snapshot().authenticated ? "已认证" : "未认证"}
              tone={snapshot().authenticated ? "success" : "neutral"}
            />
            <StatusBadge
              label={caps().known ? "能力已同步" : "能力未知"}
              tone={caps().known ? "success" : "warning"}
            />
          </View>
          <If when={snapshot().activeAction}>
            <Text style={{ fontSize: 13, color: colors.textSecondary }}>
              正在执行：{snapshot().activeAction}
            </Text>
          </If>
          <View style={{ flexDirection: "row", gap: 16, alignItems: "center" }}>
            <PressButton
              label="刷新状态"
              quiet
              compact
              disabled={deviceSendingState()}
              onPress={refreshDeviceState}
            />
            <PressButton
              label="查询设备能力"
              quiet
              compact
              disabled={deviceActionDisabled()}
              onPress={queryDeviceCaps}
            />
          </View>
        </Group>
      </Section>

    </View>
  );
}

export function HapticsPage() {
  const snapshot = deviceState;
  const caps = deviceCapabilities;
  const disabled = deviceActionDisabled;
  return (
    <View style={{ width: "100%" }}>
      <Section title="预设触感">
        <Group>
          <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
            <Each of={PRESETS} key={(preset) => preset.id}>
              {(preset) => (
                <PressButton
                  label={preset().label}
                  quiet
                  compact
                  disabled={disabled() || !caps().known || !caps().haptics}
                  onPress={() => vibratePreset(preset().id)}
                />
              )}
            </Each>
          </View>
          <Text style={{ fontSize: 13, color: colors.textMuted }}>
            最大 {caps().maxVibrateMs} ms · 最多 {caps().maxPatternSteps} 段图案
          </Text>
        </Group>
      </Section>
      <If when={!caps().known || !caps().haptics}>
        <Text style={{ paddingHorizontal: 32, paddingTop: 8, fontSize: 13, color: colors.textMuted }}>
          当前手环未声明振动能力，请连接后查询设备能力。
        </Text>
      </If>
      <Section title="自定义振动">
        <Group>
          <FormFieldText label="时长（毫秒）" hint="范围 1 – 5000 ms">
            <Input
              value={form.vibrateDuration()}
              onChange={(event) => form.vibrateDuration.set(event.value)}
              style={input}
            />
          </FormFieldText>
          <PressButton
            label="振动指定时长"
            full
            disabled={disabled() || !caps().known || !caps().haptics}
            onPress={vibrateDuration}
          />
          <FormFieldText label="图案（毫秒，逗号分隔）" hint="例如 200,100,300">
            <Input
              value={form.vibratePattern()}
              onChange={(event) => form.vibratePattern.set(event.value)}
              style={input}
            />
          </FormFieldText>
          <PressButton
            label="播放振动图案"
            full
            disabled={disabled() || !caps().known || !caps().haptics}
            onPress={vibratePattern}
          />
          <PressButton
            label="停止振动"
            quiet
            destructive
            disabled={disabled() || !caps().known || !caps().haptics}
            onPress={cancelVibrate}
          />
        </Group>
      </Section>
      <Text style={{ paddingHorizontal: 32, paddingTop: 10, fontSize: 13, color: colors.textMuted }}>
        当前状态：{snapshot().busy ? "手环正在执行动作" : "空闲"}
      </Text>
    </View>
  );
}

export function NotificationPage() {
  const caps = deviceCapabilities;
  const disabled = deviceActionDisabled;
  return (
    <View style={{ width: "100%" }}>
      <Section title="通知内容">
        <Group>
          <FormFieldText label="标题" hint="UTF-8 最长 63 字节，可不填">
            <Input
              value={form.notifyTitle()}
              onChange={(event) => form.notifyTitle.set(event.value)}
              style={input}
            />
          </FormFieldText>
          <FormFieldText label="正文" hint="UTF-8 最长 255 字节">
            <Input
              value={form.notifyBody()}
              onChange={(event) => form.notifyBody.set(event.value)}
              style={input}
              multiline
            />
          </FormFieldText>
          <If when={!caps().known || caps().notificationIcons}>
            <FormFieldText
              label="图标路径（可选）"
              hint="留空使用 Kairo 默认图标；自定义需为模块可读的 LVGL .bin 绝对路径（不能引用 /data/canopus 下受保护文件）"
            >
              <Input
                value={form.notifyIcon()}
                onChange={(event) => form.notifyIcon.set(event.value)}
                autoCapitalize="none"
                autoCorrect={false}
                style={input}
              />
            </FormFieldText>
          </If>
          <FormFieldText label="来源" hint="通知卡片的来源标识，默认 kairo">
            <Input
              value={form.notifySource()}
              onChange={(event) => form.notifySource.set(event.value)}
              autoCapitalize="none"
              autoCorrect={false}
              style={input}
            />
          </FormFieldText>
        </Group>
      </Section>
      <Section title="行为">
        <Group>
          <SettingRow title="伴随振动" hint="通知到达时由手环提示一次">
            <ToggleSwitch
              checked={form.notifyVibrate()}
              disabled={disabled()}
              onPress={() => form.notifyVibrate.set(!form.notifyVibrate())}
            />
          </SettingRow>
          <SettingRow
            title="提醒标记"
            hint="请求手环直接亮屏展示通知；此路径不产生“已打开”事件"
          >
            <ToggleSwitch
              checked={form.notifyReminder()}
              disabled={disabled()}
              onPress={() => form.notifyReminder.set(!form.notifyReminder())}
            />
          </SettingRow>
          <SettingRow
            title="监听通知事件"
            hint="接收打开、动作按钮与销毁事件"
          >
            <ToggleSwitch
              checked={form.notifyEvents()}
              disabled={disabled() || (caps().known && !caps().notificationEvents)}
              onPress={() => form.notifyEvents.set(!form.notifyEvents())}
            />
          </SettingRow>
        </Group>
      </Section>
      <If when={form.notifyEvents()}>
        <Section title="动作按钮">
          <Group>
            <FormFieldText label="按钮文字" hint="最多 23 字节">
              <Input
                value={form.notifyActionLabel()}
                onChange={(event) => form.notifyActionLabel.set(event.value)}
                style={input}
              />
            </FormFieldText>
            <FormFieldText label="动作 ID" hint="0 – 4294967295，手环回传事件时携带">
              <Input
                value={form.notifyActionId()}
                onChange={(event) => form.notifyActionId.set(event.value)}
                autoCapitalize="none"
                autoCorrect={false}
                style={input}
              />
            </FormFieldText>
            <If when={!caps().known || caps().ui}>
              <FormFieldText label="绑定自定义页面模板 ID（可选）" hint="1 – 255；从动作按钮进入时跳转到对应页面">
                <Input
                  value={form.notifyUiId()}
                  onChange={(event) => form.notifyUiId.set(event.value)}
                  autoCapitalize="none"
                  autoCorrect={false}
                  style={input}
                />
              </FormFieldText>
            </If>
          </Group>
        </Section>
      </If>
      <View style={{ paddingHorizontal: 16, paddingTop: 24 }}>
        <PressButton
          label="发送通知到手环"
          full
          disabled={disabled() || !caps().known || !caps().notifications}
          onPress={sendNotification}
        />
      </View>
    </View>
  );
}

export function CustomUiPage() {
  const caps = deviceCapabilities;
  const disabled = deviceActionDisabled;
  const persistTemplates = () => caps().uiTemplates || 8;
  const volatileTemplates = () => caps().uiVolatile || 4;
  return (
    <View style={{ width: "100%" }}>
      <If when={!caps().known || !caps().ui}>
        <Text style={{ paddingHorizontal: 32, paddingTop: 14, fontSize: 13, lineHeight: 18, color: colors.textMuted }}>
          当前手环未声明自定义页面能力，请先更新固件并查询设备能力。
        </Text>
      </If>
      <Section title="模板">
        <Group>
          <FormFieldText
            label="模板 ID（1 – 255）"
            hint={`持久化 ${persistTemplates()} 个 · 临时 ${volatileTemplates()} 个 · 最长 ${caps().uiMaxBytes || 2048} 字节`}
          >
            <Input
              value={form.uiTemplateId()}
              onChange={(event) => form.uiTemplateId.set(event.value)}
              autoCapitalize="none"
              autoCorrect={false}
              style={input}
            />
          </FormFieldText>
          <SettingRow title="持久化保存" hint="关闭后仅本次开机有效，重启即清空">
            <ToggleSwitch
              checked={form.uiPersist()}
              disabled={disabled()}
              onPress={() => form.uiPersist.set(!form.uiPersist())}
            />
          </SettingRow>
          <FormFieldText label="标题" hint="最长 63 字节，可使用 {{key}}">
            <Input
              value={form.uiTitle()}
              onChange={(event) => form.uiTitle.set(event.value)}
              style={input}
            />
          </FormFieldText>
          <FormFieldText label="正文（可选）" hint="最长 255 字节，可使用 {{key}}">
            <Input
              value={form.uiText()}
              onChange={(event) => form.uiText.set(event.value)}
              style={input}
              multiline
            />
          </FormFieldText>
        </Group>
      </Section>
      <Section title="状态行与按钮">
        <Group>
          <FormFieldText label="状态行标签（可选）">
            <Input
              value={form.uiStatusLabel()}
              onChange={(event) => form.uiStatusLabel.set(event.value)}
              style={input}
            />
          </FormFieldText>
          <FormFieldText label="状态行值（可选）">
            <Input
              value={form.uiStatusValue()}
              onChange={(event) => form.uiStatusValue.set(event.value)}
              style={input}
            />
          </FormFieldText>
          <FormFieldText label="按钮文字" hint="最长 63 字节，可使用 {{key}}">
            <Input
              value={form.uiActionLabel()}
              onChange={(event) => form.uiActionLabel.set(event.value)}
              style={input}
            />
          </FormFieldText>
          <FormFieldText
            label="按钮动作"
            hint="必填：close 关闭 · back 返回 · vibrate 振动 · page:1 本页 · emit:<ID> 回传事件"
          >
            <Input
              value={form.uiAction()}
              onChange={(event) => form.uiAction.set(event.value)}
              autoCapitalize="none"
              autoCorrect={false}
              style={input}
            />
          </FormFieldText>
        </Group>
      </Section>
      <Section
        title="高级组件（可选）"
        subtitle="非空时覆盖上面的正文、状态行与按钮。支持 text、status、action、progress、switch、list、tile、tiles 节点组成的 JSON 数组；展开后总节点不超过 28 个。所有可交互组件（action、switch、tile、tiles 项以及带 action 的 list 项）都必须填写非空 action。可在 progress.value、switch.checked、tile/tiles.active 中写 {{key}} 实现实时状态绑定（需手环固件 ui_state）。节点及列表/方块项可加 foreground、background、border 颜色字段（#RRGGBB 或 {{key}}，需手环固件 ui_color）。"
      >
        <Group>
          <Input
            value={form.uiNodesJson()}
            onChange={(event) => form.uiNodesJson.set(event.value)}
            multiline
            autoCapitalize="none"
            autoCorrect={false}
            placeholder={'[{"type":"progress","label":"电量","value":72},{"type":"switch","label":"触感","checked":true,"action":"vibrate"}]'}
            style={input}
          />
        </Group>
      </Section>
      <Section
        title="实时填充值"
        subtitle={`JSON 对象，整体不超过 ${Math.min(512, caps().uiFillMaxBytes || 512)} 字节；值可为字符串、布尔值或 0–1000000 整数（类型化值需手环固件 ui_state）。字符串可直接填 #RRGGBB 颜色供颜色字段动态绑定。模板中用 {{key}} 引用。`}
      >
        <Group>
          <Input
            value={form.uiFillJson()}
            onChange={(event) => form.uiFillJson.set(event.value)}
            multiline
            autoCapitalize="none"
            autoCorrect={false}
            placeholder={'{"title":"Kairo","status":"直播中","progress":72,"dnd":true}'}
            style={input}
          />
        </Group>
      </Section>
      <View style={{ paddingHorizontal: 16, paddingTop: 24, gap: 12 }}>
        <PressButton
          label="上传自定义页面"
          full
          disabled={disabled() || (caps().known && !caps().ui)}
          onPress={uploadUiTemplate}
        />
        <PressButton
          label="填充并刷新"
          full
          disabled={disabled() || (caps().known && !caps().uiFill)}
          onPress={fillUiTemplate}
        />
        <PressButton
          label="打开模板页面"
          full
          disabled={disabled() || (caps().known && !caps().ui)}
          onPress={openUiTemplate}
        />
        <PressButton
          label="删除模板"
          quiet
          destructive
          disabled={disabled() || (caps().known && !caps().ui)}
          onPress={deleteUiTemplate}
        />
      </View>
    </View>
  );
}

function watchfaceStateLabel(state: string) {
  if (state === "preparing") return "准备中";
  if (state === "uploading") return "传输中";
  if (state === "installing") return "手环安装中";
  if (state === "success") return "安装成功";
  if (state === "failed") return "安装失败";
  return "尚未安装";
}

function watchfaceStateTone(state: string): "neutral" | "success" | "warning" | "accent" {
  if (state === "success") return "success";
  if (state === "failed") return "warning";
  if (state === "preparing" || state === "uploading" || state === "installing") return "accent";
  return "neutral";
}

export function WatchfacePage() {
  const disabled = deviceActionDisabled;
  const wf = () => deviceState().watchface || emptyWatchfaceSnapshot;
  const progress = () => {
    const current = wf();
    if (current.totalBytes <= 0) return 0;
    return Math.min(100, Math.floor((current.sentBytes * 100) / current.totalBytes));
  };
  return (
    <View style={{ width: "100%" }}>
      <Section title="安装进度">
        <Group>
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
            <Text style={{ fontSize: 15, color: colors.textSecondary }}>
              {currentLabel(wf())}
            </Text>
            <StatusBadge
              label={watchfaceStateLabel(wf().state)}
              tone={watchfaceStateTone(wf().state)}
            />
          </View>
          <ProgressBar progress={progress()} />
          <Text style={{ fontSize: 13, color: colors.textMuted }}>
            {`${wf().sentBytes} / ${wf().totalBytes} 字节`}
          </Text>
        </Group>
      </Section>
      <Section title="表盘文件" subtitle="仅支持普通小米 .bin 表盘；安装成功后手环会自动切换表盘。">
        <Group>
          <FormFieldText label="自定义表盘 ID（可留空）" hint="1–24 位字母或数字；留空时从文件头读取">
            <Input
              value={form.watchfaceId()}
              onChange={(event) => form.watchfaceId.set(event.value)}
              autoCapitalize="none"
              autoCorrect={false}
              placeholder="自动读取"
              style={input}
            />
          </FormFieldText>
          <FormFieldText label="自定义版本号（可留空）" hint="留空时读取文件头版本">
            <Input
              value={form.watchfaceVersion()}
              onChange={(event) => form.watchfaceVersion.set(event.value)}
              autoCapitalize="none"
              autoCorrect={false}
              placeholder="自动读取"
              style={input}
            />
          </FormFieldText>
          <SettingRow title="强制覆盖" hint="忽略重复校验，直接写入">
            <ToggleSwitch
              checked={form.watchfaceForceOverwrite()}
              onPress={() =>
                form.watchfaceForceOverwrite.set(!form.watchfaceForceOverwrite())
              }
            />
          </SettingRow>
        </Group>
      </Section>
      <View style={{ paddingHorizontal: 16, paddingTop: 24 }}>
        <PressButton
          label={wf().busy ? "正在安装表盘…" : "选择 .bin 并安装"}
          full
          disabled={disabled() || wf().busy}
          onPress={() => {
            installWatchface();
          }}
        />
      </View>
    </View>
  );
}

function currentLabel(wf: any) {
  if (wf.label) return wf.label;
  if (wf.name) return wf.name;
  return wf.busy ? "正在准备文件" : "等待选择表盘文件";
}

export function DisplayPage() {
  const caps = deviceCapabilities;
  const disabled = deviceActionDisabled;
  return (
    <View style={{ width: "100%" }}>
      <If when={!caps().known || !caps().display}>
        <Text style={{ paddingHorizontal: 32, paddingTop: 14, fontSize: 13, color: colors.textMuted }}>
          当前手环未声明显示控制能力。
        </Text>
      </If>
      <Section title="亮度" subtitle="拖动调整后点击“设置亮度”下发到手环。">
        <Group>
          <View style={{ flexDirection: "row", alignItems: "baseline", justifyContent: "space-between" }}>
            <Text style={{ fontSize: 15, color: colors.textSecondary }}>屏幕亮度</Text>
            <Text style={{ fontSize: 28, fontWeight: "600", color: colors.text }}>
              {form.brightness() || "0"}%
            </Text>
          </View>
          <Slider
            value={Number(form.brightness() || 0)}
            min={0}
            max={100}
            step={1}
            onChange={(event) => {
              const next = Array.isArray(event.value) ? event.value[0] : event.value;
              form.brightness.set(String(Math.round(next)));
            }}
            style={{ width: "100%" }}
          />
          <PressButton
            label="设置亮度"
            full
            disabled={disabled() || !caps().known || !caps().brightness}
            onPress={setBrightness}
          />
        </Group>
      </Section>
      <Section title="屏幕">
        <Group>
          <PressButton
            label="点亮屏幕"
            full
            disabled={disabled() || !caps().known || !caps().wake}
            onPress={wakeDisplay}
          />
          <PressButton
            label="开启屏幕常亮"
            full
            disabled={disabled() || !caps().known || !caps().wakelock}
            onPress={() => setWakelock(true)}
          />
          <PressButton
            label="关闭屏幕常亮"
            full
            disabled={disabled() || !caps().known || !caps().wakelock}
            onPress={() => setWakelock(false)}
          />
          <PressButton
            label="查询显示信息"
            quiet
            disabled={disabled() || !caps().known || !caps().display}
            onPress={queryDisplayInfo}
          />
        </Group>
      </Section>
    </View>
  );
}

export function SystemPage() {
  const caps = deviceCapabilities;
  const disabled = deviceActionDisabled;
  return (
    <View style={{ width: "100%" }}>
      <Section title="查询" subtitle="查询结果见下方运行日志。">
        <Group>
          <PressButton
            label="查询系统信息"
            full
            disabled={disabled() || !caps().known || !caps().system}
            onPress={querySystemInfo}
          />
          <PressButton
            label="查询设备能力"
            full
            quiet
            disabled={disabled()}
            onPress={queryDeviceCaps}
          />
        </Group>
      </Section>
    </View>
  );
}
