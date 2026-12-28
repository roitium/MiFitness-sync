// Builds KUI (Kairo custom UI) pages for OpenCode forms so a form can be
// answered from the watch. The page only uses supported KUI node types and
// stays within the watch's document/node limits.

export const KUI_DOC_MAX_BYTES = 2048;
export const KUI_MAX_NODES = 28;
export const KUI_FILL_MAX_BYTES = 512;
export const KUI_TEMPLATE_ID_MIN = 240;
export const KUI_TEMPLATE_ID_MAX = 255;

function valueText(value) {
  return typeof value === "string" ? value.trim() : "";
}

export function sanitizeUiText(value, capacity) {
  const raw = typeof value === "string" ? value : String(value ?? "");
  // Placeholder expansion treats {{key}} specially; keep user-provided text
  // literal by separating adjacent braces. KUI's validator treats capacities as
  // exclusive (bytes must be < capacity), so reserve one byte.
  const maxBytes = Math.max(0, capacity - 1);
  const safe = raw
    .replace(/\0/g, "")
    .replace(/\{\{/g, "{ {")
    .replace(/\}\}/g, "} }")
    .trim();
  if (Buffer.byteLength(safe, "utf8") <= maxBytes) return safe;
  let used = 0;
  let out = "";
  for (const char of safe) {
    const size = Buffer.byteLength(char, "utf8");
    if (used + size > maxBytes) break;
    used += size;
    out += char;
  }
  return out;
}

function normalizeOptions(field) {
  if (!Array.isArray(field?.options)) return [];
  const result = [];
  const seen = new Set();
  for (const option of field.options) {
    if (!option || typeof option !== "object") continue;
    const value = typeof option.value === "string" ? option.value : "";
    if (!value || seen.has(value)) continue;
    seen.add(value);
    result.push({
      value,
      label: valueText(option.label) || value,
      description: valueText(option.description),
    });
  }
  return result;
}

function normalizeField(field) {
  if (!field || typeof field !== "object" || Array.isArray(field)) return null;
  if (field.hidden === true) return null;
  // Conditional fields depend on answers; keep them on the OpenCode client.
  if (Array.isArray(field.when) && field.when.length > 0) return { unsupported: true };
  const key = valueText(field.key);
  if (!key) return { unsupported: true };
  const title = valueText(field.title) || key;
  const description = valueText(field.description);
  const required = field.required === true;
  if (field.type === "boolean") {
    return {
      key,
      type: "boolean",
      title,
      description,
      required,
      options: [
        { value: true, label: "是", description: "" },
        { value: false, label: "否", description: "" },
      ],
      minItems: 0,
      maxItems: 1,
      defaultValue: typeof field.default === "boolean" ? field.default : undefined,
    };
  }
  if (field.type === "string") {
    const options = normalizeOptions(field);
    if (options.length === 0 || options.length > 12) return { unsupported: true };
    const defaultValue =
      typeof field.default === "string" && options.some((option) => option.value === field.default)
        ? field.default
        : undefined;
    return {
      key,
      type: "string",
      title,
      description,
      required,
      options,
      minItems: 1,
      maxItems: 1,
      defaultValue,
    };
  }
  if (field.type === "multiselect") {
    const options = normalizeOptions(field);
    if (options.length === 0 || options.length > 12) return { unsupported: true };
    const allowed = new Set(options.map((option) => option.value));
    const minItems = Number.isInteger(field.minItems) ? Math.max(0, field.minItems) : 0;
    const rawMax = Number.isInteger(field.maxItems) ? field.maxItems : options.length;
    const maxItems = Math.min(options.length, Math.max(0, rawMax));
    if (minItems > maxItems) return { unsupported: true };
    const defaults = Array.isArray(field.default)
      ? field.default.filter((item) => typeof item === "string" && allowed.has(item))
      : [];
    const defaultValue = [...new Set(defaults)].slice(0, maxItems);
    return {
      key,
      type: "multiselect",
      title,
      description,
      required,
      options,
      minItems,
      maxItems,
      defaultValue: defaultValue.length > 0 ? defaultValue : undefined,
    };
  }
  return { unsupported: true };
}

function analyzeForm(form, { allowCancel = false } = {}) {
  const rawFields = Array.isArray(form?.fields) ? form.fields : [];
  const fields = [];
  const keys = new Set();
  for (const raw of rawFields) {
    const field = normalizeField(raw);
    if (!field) continue;
    if (field.unsupported) return null;
    if (keys.has(field.key)) return null;
    keys.add(field.key);
    fields.push(field);
  }
  if (fields.length === 0) return null;
  return { fields, allowCancel };
}

function initialAnswers(fields) {
  const answers = {};
  for (const field of fields) {
    if (field.defaultValue !== undefined) {
      answers[field.key] = Array.isArray(field.defaultValue) ? [...field.defaultValue] : field.defaultValue;
    }
  }
  return answers;
}

function optionTextKey(fieldIndex, optionIndex) {
  return `t${fieldIndex}_${optionIndex}`;
}

function optionLabelKey(fieldIndex, optionIndex) {
  return `a${fieldIndex}_${optionIndex}`;
}

function selectedValues(state, field) {
  const value = state.answers[field.key];
  if (field.type === "multiselect") return Array.isArray(value) ? value : [];
  if (field.type === "string") return typeof value === "string" ? [value] : [];
  if (field.type === "boolean") return typeof value === "boolean" ? [value] : [];
  return [];
}

function optionSelected(state, field, option) {
  const selected = selectedValues(state, field);
  return selected.some((value) => value === option.value);
}

export const KUI_TEXT_MAX_BYTES = 255;
const RESULT_PAGE_DEFAULT_MESSAGE = "已提交给 OpenCode";

function clipUtf8(value, maxBytes) {
  const raw = typeof value === "string" ? value : String(value ?? "");
  if (!Number.isFinite(maxBytes)) return raw;
  if (maxBytes <= 0) return "";
  if (Buffer.byteLength(raw, "utf8") <= maxBytes) return raw;
  let used = 0;
  let out = "";
  for (const char of raw) {
    const size = Buffer.byteLength(char, "utf8");
    if (used + size > maxBytes) break;
    used += size;
    out += char;
  }
  return out;
}

export function buildFormFill(state, config = state.renderConfig || {}) {
  const optionDescriptionCap = config.optionDescriptionCap ?? Infinity;
  const values = { h: sanitizeUiText(state.hint || "请选择", 64) || "请选择" };
  for (let fi = 0; fi < state.fields.length; fi++) {
    const field = state.fields[fi];
    for (let oi = 0; oi < field.options.length; oi++) {
      const option = field.options[oi];
      values[optionTextKey(fi, oi)] = optionDisplayText(
        state,
        field,
        option,
        oi,
        optionDescriptionCap,
      );
      values[optionLabelKey(fi, oi)] =
        sanitizeUiText(optionActionLabel(state, field, option, oi), 64) || `选择 ${oi + 1}`;
    }
  }
  return values;
}

function formFillBytes(state, config) {
  const values = buildFormFill(state, config);
  // Reserve room for a worst-case validation/status hint (64-byte sanitize cap).
  values.h = "x".repeat(63);
  return Buffer.byteLength(JSON.stringify(values), "utf8");
}

export function updateFormHint(state) {
  if (state.fields.length === 1 && state.fields[0].type === "multiselect") {
    const field = state.fields[0];
    const count = selectedValues(state, field).length;
    const range =
      field.minItems > 0 || field.maxItems < field.options.length
        ? `（${field.minItems}–${field.maxItems} 项）`
        : "";
    state.hint = `已选 ${count} 项${range}`;
    return;
  }
  const required = state.fields.filter((field) => field.required);
  if (required.length === 0) {
    state.hint = "选择后点提交";
    return;
  }
  let answered = 0;
  for (const field of required) {
    if (selectedValues(state, field).length > 0) answered += 1;
  }
  state.hint = `${answered}/${required.length} 必答已选`;
}

function questionText(field, { includeDescription, descriptionCap }) {
  const marker = field.required ? "（必答）" : "（可选）";
  let question = `${field.title}${marker}`;
  if (includeDescription && field.description) {
    const description = clipUtf8(field.description, descriptionCap);
    if (description) question += `\n${description}`;
  }
  return sanitizeUiText(question, KUI_TEXT_MAX_BYTES + 1) || "请选择";
}

function optionDisplayText(state, field, option, optionIndex, optionDescriptionCap) {
  const selected = !state.immediate && optionSelected(state, field, option);
  const prefix = state.immediate ? "" : selected ? "✓ " : "○ ";
  const label = option.label || String(option.value);
  let display = `${prefix}${optionIndex + 1}. ${label}`;
  const description = clipUtf8(option.description, optionDescriptionCap);
  if (description) display += `\n${description}`;
  return sanitizeUiText(display, KUI_TEXT_MAX_BYTES + 1) || `选项 ${optionIndex + 1}`;
}

function optionActionLabel(state, field, option, optionIndex) {
  const number = optionIndex + 1;
  if (state.immediate) return `选择 ${number}`;
  const selected = optionSelected(state, field, option);
  if (field.type === "multiselect") return selected ? `取消 ${number}` : `勾选 ${number}`;
  return selected ? `已选 ${number}` : `选择 ${number}`;
}

function packOptionPlaceholders(items) {
  const chunks = [];
  for (const item of items) {
    const last = chunks[chunks.length - 1];
    if (
      last !== undefined &&
      Buffer.byteLength(`${last.text}\n${item.text}`, "utf8") <= KUI_TEXT_MAX_BYTES
    ) {
      last.token = `${last.token}\n${item.token}`;
      last.text = `${last.text}\n${item.text}`;
    } else {
      chunks.push({ token: item.token, text: item.text });
    }
  }
  return chunks;
}

function renderDocument(form, state, config) {
  const {
    layout,
    includeFieldDescription,
    fieldDescriptionCap,
    optionDescriptionCap,
  } = config;
  const title = sanitizeUiText(valueText(form?.title) || "OpenCode 提问", 64) || "OpenCode 提问";
  const nodes = [
    { type: "text", text: sanitizeUiText(title, KUI_TEXT_MAX_BYTES + 1) || "OpenCode 提问", style: "body" },
    { type: "status", label: "状态", value: "{{h}}" },
  ];
  for (let fi = 0; fi < state.fields.length; fi++) {
    const field = state.fields[fi];
    nodes.push({
      type: "text",
      text: questionText(field, {
        includeDescription: includeFieldDescription,
        descriptionCap: fieldDescriptionCap,
      }),
      style: "body",
    });
    const optionActions = [];
    const optionTexts = [];
    for (let oi = 0; oi < field.options.length; oi++) {
      const option = field.options[oi];
      const action = {
        type: "action",
        label: `{{${optionLabelKey(fi, oi)}}}`,
        action: `emit:${state.optionActions[fi][oi]}`,
        vibrate: true,
      };
      const text = optionDisplayText(state, field, option, oi, optionDescriptionCap);
      const token = `{{${optionTextKey(fi, oi)}}}`;
      if (layout === "paired") {
        nodes.push({ type: "text", text: token, style: "body" });
        nodes.push(action);
      } else {
        optionTexts.push({ token, text });
        optionActions.push(action);
      }
    }
    if (layout === "packed") {
      for (const chunk of packOptionPlaceholders(optionTexts)) {
        nodes.push({ type: "text", text: chunk.token, style: "body" });
      }
      nodes.push(...optionActions);
    }
  }
  if (state.submitId !== null) {
    nodes.push({
      type: "action",
      label: "提交答案",
      action: `emit:${state.submitId}`,
      vibrate: true,
    });
  }
  if (state.skipId !== null) {
    nodes.push({ type: "action", label: "跳过", action: `emit:${state.skipId}` });
  }
  if (state.cancelId !== null) {
    nodes.push({ type: "action", label: "取消", action: `emit:${state.cancelId}` });
  }
  const document = {
    version: 1,
    id: state.templateId,
    title,
    persist: false,
    pages: [{ title: "回答问题", nodes }],
  };
  if (nodes.length > KUI_MAX_NODES) return null;
  if (Buffer.byteLength(JSON.stringify(document), "utf8") > KUI_DOC_MAX_BYTES) return null;
  return document;
}

const RENDER_CONFIGS = [
  { layout: "paired", includeFieldDescription: true, fieldDescriptionCap: Infinity, optionDescriptionCap: Infinity },
  { layout: "paired", includeFieldDescription: true, fieldDescriptionCap: 160, optionDescriptionCap: 160 },
  { layout: "paired", includeFieldDescription: true, fieldDescriptionCap: 120, optionDescriptionCap: 96 },
  { layout: "paired", includeFieldDescription: false, fieldDescriptionCap: 0, optionDescriptionCap: 64 },
  { layout: "paired", includeFieldDescription: false, fieldDescriptionCap: 0, optionDescriptionCap: 0 },
  { layout: "packed", includeFieldDescription: true, fieldDescriptionCap: Infinity, optionDescriptionCap: Infinity },
  { layout: "packed", includeFieldDescription: false, fieldDescriptionCap: 0, optionDescriptionCap: 96 },
  { layout: "packed", includeFieldDescription: false, fieldDescriptionCap: 0, optionDescriptionCap: 0 },
];

export function renderResultDocument(state, { status = "完成", message = RESULT_PAGE_DEFAULT_MESSAGE } = {}) {
  const title = sanitizeUiText(valueText(state?.sourceForm?.title) || "OpenCode 提问", 64) || "OpenCode 提问";
  for (const messageCap of [KUI_TEXT_MAX_BYTES, 128, 64, 0]) {
    const body = sanitizeUiText(clipUtf8(message || RESULT_PAGE_DEFAULT_MESSAGE, messageCap), KUI_TEXT_MAX_BYTES + 1);
    const nodes = [
      { type: "text", text: sanitizeUiText(title, KUI_TEXT_MAX_BYTES + 1) || "OpenCode 提问", style: "body" },
      { type: "status", label: "状态", value: sanitizeUiText(status, 64) || "完成" },
      { type: "text", text: body || RESULT_PAGE_DEFAULT_MESSAGE, style: "body" },
    ];
    const document = {
      version: 1,
      id: state.templateId,
      title,
      persist: false,
      pages: [{ title: "已回答", nodes }],
    };
    if (Buffer.byteLength(JSON.stringify(document), "utf8") <= KUI_DOC_MAX_BYTES) return document;
  }
  return null;
}

export function describeFormAnswer(state, answer) {
  const lines = [];
  for (const field of state.fields) {
    if (!Object.prototype.hasOwnProperty.call(answer || {}, field.key)) continue;
    const value = answer[field.key];
    if (field.type === "boolean") {
      lines.push(`${field.title}：${value ? "是" : "否"}`);
      continue;
    }
    if (field.type === "string") {
      const option = field.options.find((item) => item.value === value);
      lines.push(`${field.title}：${option?.label || String(value)}`);
      continue;
    }
    if (field.type === "multiselect" && Array.isArray(value)) {
      const labels = value.map((item) => {
        const option = field.options.find((candidate) => candidate.value === item);
        return option?.label || String(item);
      });
      if (labels.length > 0) lines.push(`${field.title}：${labels.join("、")}`);
    }
  }
  return lines.join("\n");
}

export function validateFormAnswer(fields, answers) {
  const answer = {};
  for (const field of fields) {
    const has = Object.prototype.hasOwnProperty.call(answers, field.key);
    const value = answers[field.key];
    if (field.type === "boolean") {
      if (has) {
        if (typeof value !== "boolean") return { ok: false, error: "答案格式无效" };
        answer[field.key] = value;
      } else if (field.required) {
        return { ok: false, error: `请选择：${field.title}` };
      }
      continue;
    }
    if (field.type === "string") {
      if (has) {
        if (typeof value !== "string" || !field.options.some((option) => option.value === value)) {
          return { ok: false, error: `请选择：${field.title}` };
        }
        answer[field.key] = value;
      } else if (field.required) {
        return { ok: false, error: `请选择：${field.title}` };
      }
      continue;
    }
    if (field.type === "multiselect") {
      const selected = [];
      if (has) {
        if (!Array.isArray(value)) return { ok: false, error: `请选择：${field.title}` };
        const allowed = new Set(field.options.map((option) => option.value));
        for (const item of value) {
          if (typeof item !== "string" || !allowed.has(item)) {
            return { ok: false, error: `请选择：${field.title}` };
          }
          if (!selected.includes(item)) selected.push(item);
        }
      }
      const minimum = field.required ? Math.max(1, field.minItems) : 0;
      if (selected.length < minimum) {
        return { ok: false, error: `请至少选择 ${minimum} 项：${field.title}` };
      }
      if (selected.length > field.maxItems) {
        return { ok: false, error: `最多选择 ${field.maxItems} 项：${field.title}` };
      }
      if (selected.length > 0) {
        if (selected.length < field.minItems) {
          return { ok: false, error: `请至少选择 ${field.minItems} 项：${field.title}` };
        }
        answer[field.key] = selected;
      }
    }
  }
  return { ok: true, answer };
}

export function applyFormOption(state, fieldIndex, optionIndex) {
  const field = state.fields[fieldIndex];
  const option = field?.options[optionIndex];
  if (!field || !option) return { changed: false, error: "无效选项" };
  if (field.type === "multiselect") {
    const current = Array.isArray(state.answers[field.key]) ? [...state.answers[field.key]] : [];
    const existing = current.indexOf(option.value);
    if (existing >= 0) {
      current.splice(existing, 1);
    } else {
      if (current.length >= field.maxItems) {
        return { changed: false, error: `最多选择 ${field.maxItems} 项` };
      }
      current.push(option.value);
    }
    state.answers[field.key] = current;
    return { changed: true };
  }
  state.answers[field.key] = option.value;
  return { changed: true };
}

export function createInteractiveForm(form, templateId, allocateActionId, options = {}) {
  const analyzed = analyzeForm(form, options);
  if (!analyzed) return null;
  const formID = valueText(form?.id);
  const sessionID = valueText(form?.sessionID);
  if (!formID || !sessionID) return null;

  const actions = new Map();
  const makeAction = (record) => {
    const id = allocateActionId();
    actions.set(id, record);
    return id;
  };
  const fields = analyzed.fields;
  const immediate = fields.length === 1 && fields[0].type !== "multiselect";
  const optionActions = fields.map((field, fi) =>
    field.options.map((_, oi) => {
      const kind = immediate ? "answer" : field.type === "multiselect" ? "toggle" : "choose";
      return makeAction({ kind, fi, oi });
    }),
  );
  const submitId = immediate ? null : makeAction({ kind: "submit" });
  // Optional single-choice questions need a way to leave the field blank.
  const skipId = immediate && !fields[0].required ? makeAction({ kind: "skip" }) : null;
  const cancelId = options.allowCancel ? makeAction({ kind: "cancel" }) : null;

  const state = {
    templateId,
    sourceForm: form,
    formID,
    sessionID,
    fields,
    actions,
    immediate,
    optionActions,
    submitId,
    skipId,
    cancelId,
    answers: initialAnswers(fields),
    hint: "",
    busy: false,
    document: null,
  };
  updateFormHint(state);
  const document = updateInteractiveFormDocument(state, form);
  if (!document) return null;
  return state;
}

export function updateInteractiveFormDocument(state, form = state.sourceForm) {
  for (const config of RENDER_CONFIGS) {
    const document = renderDocument(form, state, config);
    if (!document) continue;
    if (formFillBytes(state, config) > KUI_FILL_MAX_BYTES) continue;
    state.renderConfig = config;
    state.document = document;
    return document;
  }
  state.document = null;
  return null;
}
