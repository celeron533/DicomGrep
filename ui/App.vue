<script setup lang="ts">
import { getVersion } from "@tauri-apps/api/app";
import { Channel, invoke, isTauri } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { nextTick, onBeforeUnmount, onMounted, reactive, ref, shallowRef, computed, watch } from "vue";
import { resolveLocale, translate, type LanguagePreference } from "./i18n";
import type { MessageKey } from "./locales/en";
import { compareVersions } from "./releaseVersion.mjs";
import { normalizeTagPattern } from "./tagPattern.mjs";
import RecentSearches from "./RecentSearches.vue";
import TagExpressionEditor from "./TagExpressionEditor.vue";
import type { SearchNode } from "./searchExpression";
import { vResizableColumns } from "./resizableColumns";

type DialogKind = "tag" | "sop" | "details" | "about" | "expression";
type ThemePreference = "system" | "light" | "dark" | "high-contrast";
type FontSize = "small" | "default" | "large" | "extra-large";
type SearchMode = "single" | "multiple";
type History = {
  search_path: string; file_types: string; sop_class_uid: string; tag: string; private_creator: string; value: string;
  search_mode: SearchMode; search_expression: SearchNode; search_expression_initialized: boolean;
};
type Settings = History & {
  case_sensitive: boolean; whole_word: boolean; include_subfolders: boolean;
  pattern: string; search_threads: number; history: History[]; theme: ThemePreference; language: LanguagePreference; font_size: FontSize;
};
type FileRow = { id: number; filename: string; directory: string; full_path: string; patient: string; sop_name: string; sop_uid: string; matches: number };
type Item = { tag: string; value: string; buffer: number[]; name: string; keyword: string; vr: string; detected_vr: string; vm: string; retired: boolean; private: boolean; private_creator: string | null };
type TagEntry = { Tag: string; Name: string; Keyword: string; VR: string; VM: string; IsRetired: boolean; PrivateCreator?: string | null };
type UidEntry = { UID: string; Name: string; Keyword: string; Type: string; IsRetired: boolean };
type Snapshot = { generation: number; working: boolean; total: number; searched: number; matches: number; current: string; status: string; issue_count: number; issues: string[]; results: FileRow[] };
type ExportProgress = { phase: "started"; total: number } | { phase: "processing"; completed: number; total: number } | { phase: "saving"; total: number };
type ExportResult = { status: "saved"; path: string } | { status: "cancelled" | "dismissed" };
type ExportKind = "details" | "paths";
type ExportSession = { id: string; kind: ExportKind; phase: "choosing" | "processing" | "saving"; completed: number; total: number; cancelling: boolean; cancelError: unknown | null; cancelOnStart: boolean };
type UpdateStatus = "idle" | "checking" | "current" | "available" | "error";
type UpdateError = { key: "errorUpdateNetwork" | "errorUpdateTimeout" | "errorUpdateHttp" | "errorUpdateNoRelease" | "errorUpdateResponse"; status?: number };

function defaultSettings(): Settings {
  return {
    search_path: ".", file_types: "*.dcm", sop_class_uid: "", tag: "", private_creator: "", value: "",
    search_mode: "single", search_expression: { kind: "group", operator: "and", children: [] },
    search_expression_initialized: false,
    case_sensitive: false, whole_word: false, include_subfolders: false,
    pattern: "Normal", search_threads: 0, history: [], theme: "system", language: "system", font_size: "default",
  };
}
const form = reactive<Settings>(defaultSettings());
const systemLanguage = ref(navigator.language);
const locale = computed(() => resolveLocale(form.language, systemLanguage.value));
function t(key: MessageKey, values?: Record<string, string | number>) {
  return translate(locale.value, key, values);
}
function cloneExpression(node: SearchNode): SearchNode {
  return JSON.parse(JSON.stringify(node)) as SearchNode;
}
function countExpressionConditions(node: SearchNode): number {
  return node.kind === "condition"
    ? 1
    : node.children.reduce((count, child) => count + countExpressionConditions(child), 0);
}
function summarizeExpression(node: SearchNode): string {
  if (node.kind === "condition") return node.tag || t("expressionUnconfigured");
  const operator = node.operator === "and" ? t("expressionAnd") : t("expressionOr");
  return `${operator} (${countExpressionConditions(node)} ${t("expressionConditions")})`;
}
function describeExpression(node: SearchNode): string {
  if (node.kind === "condition") {
    const tag = node.tag || t("expressionUnconfigured");
    const selector = node.private_creator ? `${tag} (${node.private_creator})` : tag;
    return node.value.trim()
      ? `${selector} = ${JSON.stringify(node.value)}`
      : `${selector} (${t("expressionAnyValue")})`;
  }
  const operator = node.operator === "and" ? " AND " : " OR ";
  return `(${node.children.map(describeExpression).join(operator)})`;
}
function replaceExpressionNode(root: SearchNode, path: number[], replacement: SearchNode): SearchNode {
  if (path.length === 0) return replacement;
  if (root.kind !== "group") return root;
  const [index, ...remaining] = path;
  if (index === undefined || !root.children[index]) return root;
  const children = [...root.children];
  children[index] = replaceExpressionNode(children[index]!, remaining, replacement);
  return { ...root, children };
}
function updateDraftTag(path: number[], entry: TagEntry) {
  if (expressionDraft.value.kind !== "group") return;
  const node = path.reduce<SearchNode | undefined>((current, index) =>
    current?.kind === "group" ? current.children[index] : undefined, expressionDraft.value);
  if (node?.kind !== "condition") return;
  const selected: SearchNode = {
    ...node,
    tag: entry.PrivateCreator != null ? entry.Tag : entry.Tag.replace(/[xX]/g, "0"),
    private_creator: entry.PrivateCreator ?? "",
  };
  expressionDraft.value = replaceExpressionNode(expressionDraft.value, path, selected);
}
const columnLabels = computed(() => {
  const current = locale.value;
  return {
    resize: (name: string) => translate(current, "resizeColumn", { name }),
    width: (count: number) => translate(current, "pixels", { count }),
  };
});
const activeDialog = ref<DialogKind | null>(null);
const dialog = ref<HTMLDialogElement | null>(null);
const expressionDraft = ref<SearchNode>({ kind: "group", operator: "and", children: [] });
const validatingExpressionDraft = shallowRef<SearchNode | null>(null);
let expressionTagRequest = 0;
const tagPickerPath = ref<number[] | null>(null);
type ExpressionErrorKind = "tag_required" | "tag" | "empty_group" | "regex" | "expression";
const expressionError = ref<{
  key: MessageKey;
  path?: string;
  nodePath?: string;
  kind?: ExpressionErrorKind;
} | null>(null);
const appVersion = ref("");
const projectHomepage = ref("");
const homepageError = ref<string | null>(null);
const updateStatus = ref<UpdateStatus>("idle");
const latestReleaseTag = ref("");
const latestReleaseVersion = ref("");
const updateError = ref<UpdateError | null>(null);
const releaseOpenError = ref<string | null>(null);
let updateRequest = 0;
let updateController: AbortController | null = null;
const exportDialog = ref<HTMLDialogElement | null>(null);
const exportSession = ref<ExportSession | null>(null);
let exportTask: Promise<boolean> | null = null;
let exportCancelTask: Promise<void> | null = null;
let exportSequence = 0;
const workspace = ref<HTMLElement | null>(null);
const results = ref<HTMLElement | null>(null);
const criteriaWidth = ref(280);
const workspaceWidth = ref(0);
const splitterSize = 8;
const minimumCriteriaWidth = 180;
const minimumResultsWidth = 180;
const maximumCriteriaWidth = computed(() => Math.max(minimumCriteriaWidth,
  Math.min(workspaceWidth.value * 0.6, workspaceWidth.value - splitterSize - minimumResultsWidth)));
const displayedCriteriaWidth = computed(() => Math.min(criteriaWidth.value, maximumCriteriaWidth.value));
const resultsHeight = ref(0);
const filesHeightRatio = ref(0.5);
const availableResultsHeight = computed(() => Math.max(0, resultsHeight.value - splitterSize));
const minimumFilesHeight = computed(() => availableResultsHeight.value * 0.2);
const maximumFilesHeight = computed(() => availableResultsHeight.value * 0.8);
const displayedFilesHeight = computed(() => availableResultsHeight.value * filesHeightRatio.value);
let resizeObserver: ResizeObserver | undefined;
type SplitterAxis = "criteria" | "files";
let drag: { pointerId: number; axis: SplitterAxis; position: number; size: number } | null = null;
const rows = ref<FileRow[]>([]);
const selected = ref<FileRow | null>(null);
const details = ref<Item[]>([]);
const inspected = ref<Item | null>(null);
const interpretationVr = ref("");
const interpretationValue = ref<string | null>(null);
const interpretationError = ref<string | null>(null);
const interpretationLoading = ref(false);
const detailsLoading = ref(false);
const tagEntries = ref<TagEntry[]>([]);
const uidEntries = ref<UidEntry[]>([]);
const tagDictionaryLoaded = ref(false);
const uidDictionaryLoaded = ref(false);
let tagDictionaryLoad: Promise<void> | null = null;
let uidDictionaryLoad: Promise<void> | null = null;
const lookupFilter = ref("");
const dictionaryWarnings = ref<string[]>([]);
const resultPage = ref(0);
const sortKey = ref<keyof FileRow | null>(null);
const descending = ref(false);
const state = reactive({ generation: 0, working: false, total: 0, searched: 0, matches: 0, current: "", status: "Ready", issue_count: 0, issues: [] as string[] });
const cancelRequested = ref(false);
const searchProgress = computed(() => {
  if (state.total === 0) return { matched: 0, unmatched: 0 };
  return {
    matched: state.matches / state.total * 100,
    unmatched: (state.searched - state.matches) / state.total * 100,
  };
});
const error = ref<{ key: MessageKey; cause?: unknown } | null>(null);
const launching = ref(false);
const regexValidation = ref<"idle" | "pending" | "valid" | "invalid" | "unavailable">("idle");
const regexValidationFailure = ref<unknown>(null);
const memory = ref<number | null>(null);
const memoryError = ref<unknown>(null);
const maxThreads = Math.max(1, navigator.hardwareConcurrency || 1);
const listeners: UnlistenFn[] = [];
let ready = false;
let disposed = false;
let pollTimer: number | undefined;
let memoryTimer: number | undefined;
let saveTimer: number | undefined;
let saveQueue = Promise.resolve(true);
let themeQueue = Promise.resolve();
let languageQueue = Promise.resolve();
let languageReady = false;
let fontSizeQueue = Promise.resolve();
let fontSizeReady = false;
let detailRequest = 0;
let interpretationRequest = 0;
let exportEnabled = false;
let exportMenuQueue = Promise.resolve();
let closing = false;
let contextMenuReady = false;
let contextMenuPending = false;

const sortedRows = computed(() => {
  const key = sortKey.value;
  if (key === null) return rows.value;
  return [...rows.value].sort((a, b) => {
    const left = a[key], right = b[key];
    const comparison = typeof left === "number" && typeof right === "number"
      ? left - right : String(left).localeCompare(String(right), undefined, { numeric: true, sensitivity: "base" });
    return descending.value ? -comparison : comparison;
  });
});
const sopClassPreview = computed(() => {
  const uid = form.sop_class_uid.trim();
  if (!uid || !uidDictionaryLoaded.value) return null;
  return uidEntries.value.find(entry => entry.UID === uid)?.Name ?? "???";
});
const tagPreview = computed(() => {
  const pattern = normalizeTagPattern(form.tag);
  if (!form.tag.trim() || !tagDictionaryLoaded.value) return null;
  if (!pattern) return "???";

  const candidates = tagEntries.value.filter(entry => {
    if ((entry.PrivateCreator ?? "") !== form.private_creator) return false;
    const entryPattern = normalizeTagPattern(entry.Tag);
    return entryPattern !== null && tagPatternIsCoveredBy(pattern, entryPattern);
  });
  if (!candidates.length) return "???";

  const specificity = Math.max(...candidates.map(entry => tagPatternSpecificity(entry.Tag)));
  const mostSpecific = candidates.filter(entry => tagPatternSpecificity(entry.Tag) === specificity);
  const names = new Set(mostSpecific.map(entry => entry.Name));
  return names.size === 1 ? mostSpecific[0].Name : "???";
});
const regexInvalid = computed(() => form.search_mode === "single" && regexValidation.value === "invalid");
const expressionSummary = computed(() => summarizeExpression(form.search_expression));

function tagPatternIsCoveredBy(input: string, entry: string): boolean {
  return [...input].every((digit, index) => digit === "x" ? entry[index] === "x" : entry[index] === "x" || entry[index] === digit);
}

function tagPatternSpecificity(value: string): number {
  return [...(normalizeTagPattern(value) ?? "")].filter(digit => digit !== "x").length;
}

function loadTagDictionary(): Promise<void> {
  if (tagDictionaryLoaded.value) return Promise.resolve();
  if (!tagDictionaryLoad) {
    tagDictionaryLoad = invoke<TagEntry[]>("tag_dictionary")
      .then(entries => {
        tagEntries.value = entries;
        tagDictionaryLoaded.value = true;
      })
      .finally(() => { tagDictionaryLoad = null; });
  }
  return tagDictionaryLoad;
}

function loadUidDictionary(): Promise<void> {
  if (uidDictionaryLoaded.value) return Promise.resolve();
  if (!uidDictionaryLoad) {
    uidDictionaryLoad = invoke<UidEntry[]>("uid_dictionary")
      .then(entries => {
        uidEntries.value = entries;
        uidDictionaryLoaded.value = true;
      })
      .finally(() => { uidDictionaryLoad = null; });
  }
  return uidDictionaryLoad;
}

function loadCriteriaDictionaries() {
  if (form.sop_class_uid.trim()) void loadUidDictionary().catch(cause => showError("errorDictionary", cause));
  if (form.tag.trim()) void loadTagDictionary().catch(cause => showError("errorDictionary", cause));
}

function focusSopUid() {
  void loadUidDictionary().catch(cause => showError("errorDictionary", cause));
}

function focusTag() {
  void loadTagDictionary().catch(cause => showError("errorDictionary", cause));
}
const recentSearchLabels = computed(() => form.history.map(entry =>
  `${entry.search_path} | ${entry.search_mode === "multiple"
    ? `${t("multiCondition")} ${describeExpression(entry.search_expression)}`
    : `${entry.tag}${entry.private_creator ? ` (${entry.private_creator})` : ""} | ${entry.value}`}`));
const resultPageCount = computed(() => Math.max(1, Math.ceil(rows.value.length / 200)));
const visibleRows = computed(() => sortedRows.value.slice(resultPage.value * 200, (resultPage.value + 1) * 200));
const filteredTags = computed(() => {
  const filter = lookupFilter.value.toLowerCase();
  return tagEntries.value.filter(entry =>
    [entry.Tag, entry.Name, entry.Keyword, entry.VR, entry.VM, entry.PrivateCreator ?? ""].some(value => value.toLowerCase().includes(filter)));
});
const filteredUids = computed(() => {
  const filter = lookupFilter.value.toLowerCase();
  return uidEntries.value.filter(entry => [entry.UID, entry.Name, entry.Keyword, entry.Type].some(value => value.toLowerCase().includes(filter)));
});
const lookupCount = computed(() => activeDialog.value === "sop" ? filteredUids.value.length : filteredTags.value.length);
const bufferText = computed(() => {
  const buffer = inspected.value?.buffer ?? [];
  const lines: string[] = [];
  for (let i = 0; i < buffer.length; i += 16) lines.push(buffer.slice(i, i + 16).map(byte => byte.toString(16).padStart(2, "0").toUpperCase()).join(" "));
  return lines.join("\n");
});
const displayValue = computed(() => {
  const item = inspected.value;
  if (!item) return "";
  if (interpretationVr.value === item.detected_vr) return item.value;
  return interpretationValue.value ?? "";
});
const standardVrs = [
  "AE", "AS", "AT", "CS", "DA", "DS", "DT", "FL", "FD", "IS", "LO", "LT",
  "OB", "OD", "OF", "OL", "OV", "OW", "PN", "SH", "SL", "SQ", "SS", "ST",
  "SV", "TM", "UC", "UI", "UL", "UN", "UR", "US", "UT", "UV",
] as const;
const errorText = computed(() => error.value
  ? `${t(error.value.key)}${error.value.cause === undefined ? "" : `: ${String(error.value.cause)}`}` : "");
const memoryText = computed(() => memory.value === null
  ? `${t("memoryUnavailable")}${memoryError.value === null ? "" : `: ${String(memoryError.value)}`}`
  : `${(memory.value / 1048576).toFixed(1)} MB`);
const statusText = computed(() => {
  if (cancelRequested.value && state.working) return t("cancelling");
  const statuses: Record<string, MessageKey> = {
    Ready: "ready", Searching: "searching", "Search complete": "searchComplete",
    "Search cancelled": "searchCancelled", "Search failed": "searchFailed",
    "Copied file name": "copiedName", "Copied full path": "copiedPath",
  };
  if (state.status.startsWith("Exported results to ")) return t("exportedTo", { path: state.status.slice(20) });
  const key = statuses[state.status];
  return key ? t(key) : state.status;
});

function updateSystemLanguage() { systemLanguage.value = navigator.language; }
function synchronizeLanguage() {
  document.documentElement.lang = locale.value;
  if (!isTauri() || !languageReady) return;
  const labels = {
    file: t("file"), view: t("view"), help: t("help"), theme: t("theme"), language: t("language"),
    system: t("system"), english: t("english"), chinese: t("chinese"), light: t("light"), dark: t("dark"), highContrast: t("highContrast"),
    fontSize: t("fontSize"), small: t("small"), fontDefault: t("fontDefault"), large: t("large"), extraLarge: t("extraLarge"),
    exportResults: t("exportResults"), exportPaths: t("exportPaths"), exit: t("exit"), about: t("about"),
  };
  const language = form.language;
  languageQueue = languageQueue.then(async () => {
    try { await invoke("set_menu_language", { labels, language }); }
    catch (cause) { showError("errorLanguageMenu", cause); }
  });
}
watch([locale, () => form.language], synchronizeLanguage);

function changeLanguage(language: LanguagePreference) {
  if (form.language === language) synchronizeLanguage();
  else form.language = language;
}

function synchronizeFontSize() {
  document.documentElement.dataset.fontSize = form.font_size;
  if (!isTauri() || !fontSizeReady) return;
  const fontSize = form.font_size;
  fontSizeQueue = fontSizeQueue.then(async () => {
    try { await invoke("set_font_size", { fontSize }); }
    catch (cause) { showError("errorFontSizeMenu", cause); }
  });
}
watch(() => form.font_size, synchronizeFontSize);

function changeFontSize(fontSize: FontSize) {
  if (form.font_size === fontSize) synchronizeFontSize();
  else form.font_size = fontSize;
}

function adjustCriteriaWidth(width: number) {
  criteriaWidth.value = Math.max(minimumCriteriaWidth, Math.min(maximumCriteriaWidth.value, width));
}

function adjustFilesHeight(height: number) {
  if (availableResultsHeight.value <= 0) return;
  const clamped = Math.max(minimumFilesHeight.value, Math.min(maximumFilesHeight.value, height));
  filesHeightRatio.value = clamped / availableResultsHeight.value;
}

function startSplitterDrag(event: PointerEvent, axis: SplitterAxis) {
  if (event.button !== 0 || drag !== null) return;
  drag = {
    pointerId: event.pointerId, axis,
    position: axis === "criteria" ? event.clientX : event.clientY,
    size: axis === "criteria" ? displayedCriteriaWidth.value : displayedFilesHeight.value,
  };
  (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
  event.preventDefault();
}

function moveSplitter(event: PointerEvent) {
  if (!drag || event.pointerId !== drag.pointerId) return;
  if (drag.axis === "criteria") adjustCriteriaWidth(drag.size + event.clientX - drag.position);
  else adjustFilesHeight(drag.size + event.clientY - drag.position);
}

function endSplitterDrag(event: PointerEvent) {
  if (event.pointerId === drag?.pointerId) drag = null;
}

function splitterKeydown(event: KeyboardEvent, axis: SplitterAxis) {
  const current = axis === "criteria" ? displayedCriteriaWidth.value : displayedFilesHeight.value;
  const min = axis === "criteria" ? minimumCriteriaWidth : minimumFilesHeight.value;
  const max = axis === "criteria" ? maximumCriteriaWidth.value : maximumFilesHeight.value;
  let next: number;
  switch (event.key) {
    case "ArrowLeft": if (axis !== "criteria") return; next = current - 10; break;
    case "ArrowRight": if (axis !== "criteria") return; next = current + 10; break;
    case "ArrowUp": if (axis !== "files") return; next = current - 10; break;
    case "ArrowDown": if (axis !== "files") return; next = current + 10; break;
    case "Home": next = min; break;
    case "End": next = max; break;
    default: return;
  }
  if (axis === "criteria") adjustCriteriaWidth(next);
  else adjustFilesHeight(next);
  event.preventDefault();
}

function showError(key: MessageKey, cause?: unknown) {
  error.value = { key, cause };
}

function changeTheme(theme: ThemePreference) {
  themeQueue = themeQueue.then(async () => {
    try {
      await invoke("set_theme", { theme });
      form.theme = theme;
      document.documentElement.dataset.theme = theme;
    } catch (cause) {
      try { await invoke("set_theme", { theme: form.theme }); }
      catch (restoreCause) {
        showError("errorThemeRestore", `${String(cause)}; ${String(restoreCause)}`);
        return;
      }
      showError("errorTheme", cause);
    }
  });
}

function snapshotSettings(): Settings {
  return JSON.parse(JSON.stringify(form)) as Settings;
}

function saveSettings(): Promise<boolean> {
  if (!ready) return Promise.resolve(true);
  window.clearTimeout(saveTimer);
  const settings = snapshotSettings();
  saveQueue = saveQueue.then(async () => {
    try { await invoke("save_settings", { settings }); return true; }
    catch (cause) { showError("errorSaveSettings", cause); return false; }
  });
  return saveQueue;
}

watch(form, () => {
  if (!ready) return;
  window.clearTimeout(saveTimer);
  saveTimer = window.setTimeout(() => void saveSettings(), 400);
}, { deep: true });

watch(
  [() => form.search_mode, () => form.pattern, () => form.value, () => form.case_sensitive, () => form.whole_word],
  ([mode, pattern, value, caseSensitive, wholeWord], _, onCleanup) => {
    regexValidation.value = "idle";
    regexValidationFailure.value = null;
    if (mode !== "single" || pattern !== "Regex" || value.length === 0) return;
    regexValidation.value = "pending";
    let cancelled = false;
    const timer = window.setTimeout(async () => {
      if (!isTauri()) {
        if (!cancelled) regexValidation.value = "unavailable";
        return;
      }
      try {
        const valid = await invoke<boolean>("validate_search_regex", { value, caseSensitive, wholeWord });
        if (!cancelled) regexValidation.value = valid ? "valid" : "invalid";
      } catch (cause) {
        if (!cancelled) {
          regexValidationFailure.value = cause;
          regexValidation.value = "unavailable";
        }
      }
    }, 200);
    onCleanup(() => { cancelled = true; window.clearTimeout(timer); });
  },
  { immediate: true, flush: "sync" },
);

async function openDialog(kind: DialogKind) {
  if (exportSession.value || closing) return;
  if (kind === "about") {
    homepageError.value = null;
    updateController?.abort();
    updateController = null;
    updateRequest++;
    updateStatus.value = "idle";
    latestReleaseTag.value = "";
    latestReleaseVersion.value = "";
    updateError.value = null;
    releaseOpenError.value = null;
    try { appVersion.value = await getVersion(); }
    catch (cause) { showError("errorLoadVersion", cause); return; }
    try { projectHomepage.value = await invoke<string>("project_homepage"); }
    catch (cause) { showError("errorLoadProjectHomepage", cause); return; }
  }
  if (kind === "tag" || kind === "sop") {
    lookupFilter.value = "";
    try {
      if (kind === "tag") await loadTagDictionary();
      if (kind === "sop") await loadUidDictionary();
    } catch (cause) { showError("errorDictionary", cause); return; }
  }
  if (exportSession.value || closing) return;
  activeDialog.value = kind;
  await nextTick();
  dialog.value?.showModal();
}

function closeDialog() { dialog.value?.close(); }
function leaveExpressionTagPicker() {
  tagPickerPath.value = null;
  lookupFilter.value = "";
}
function dialogClosed() {
  if (!dialog.value?.open) {
    if (activeDialog.value === "about") {
      updateRequest++;
      updateController?.abort();
      updateController = null;
      if (updateStatus.value === "checking") updateStatus.value = "idle";
    }
    activeDialog.value = null;
    tagPickerPath.value = null;
    expressionError.value = null;
    interpretationRequest++;
    interpretationLoading.value = false;
  }
}

async function openProjectHomepage() {
  homepageError.value = null;
  try { await invoke("open_project_homepage"); }
  catch (cause) { homepageError.value = String(cause); }
}

async function checkForUpdates() {
  if (updateStatus.value === "checking") return;
  updateController?.abort();
  const controller = new AbortController();
  updateController = controller;
  const request = ++updateRequest;
  const timeout = window.setTimeout(() => controller.abort(), 15000);
  updateStatus.value = "checking";
  latestReleaseTag.value = "";
  latestReleaseVersion.value = "";
  updateError.value = null;
  releaseOpenError.value = null;

  try {
    const response = await fetch(
      "https://api.github.com/repos/celeron533/DicomGrep/releases/latest",
      { headers: { Accept: "application/vnd.github+json" }, signal: controller.signal },
    );
    if (request !== updateRequest) return;
    if (response.status === 404) {
      updateStatus.value = "error";
      updateError.value = { key: "errorUpdateNoRelease" };
      return;
    }
    if (!response.ok) {
      updateStatus.value = "error";
      updateError.value = { key: "errorUpdateHttp", status: response.status };
      return;
    }

    let payload: unknown;
    try { payload = await response.json(); }
    catch {
      if (request !== updateRequest) return;
      updateStatus.value = "error";
      updateError.value = { key: controller.signal.aborted ? "errorUpdateTimeout" : "errorUpdateResponse" };
      return;
    }
    if (request !== updateRequest) return;
    if (typeof payload !== "object" || payload === null || Array.isArray(payload)) {
      updateStatus.value = "error";
      updateError.value = { key: "errorUpdateResponse" };
      return;
    }
    const release = payload as { tag_name?: unknown; draft?: unknown; prerelease?: unknown };
    if (typeof release.tag_name !== "string" || release.tag_name.includes("-")
      || release.draft !== false || release.prerelease !== false) {
      updateStatus.value = "error";
      updateError.value = { key: "errorUpdateResponse" };
      return;
    }
    let comparison: number;
    try { comparison = compareVersions(release.tag_name, appVersion.value); }
    catch {
      updateStatus.value = "error";
      updateError.value = { key: "errorUpdateResponse" };
      return;
    }
    latestReleaseTag.value = release.tag_name;
    latestReleaseVersion.value = release.tag_name.startsWith("v") ? release.tag_name.slice(1) : release.tag_name;
    updateStatus.value = comparison > 0 ? "available" : "current";
  } catch {
    if (request === updateRequest) {
      updateStatus.value = "error";
      updateError.value = { key: controller.signal.aborted ? "errorUpdateTimeout" : "errorUpdateNetwork" };
    }
  } finally {
    window.clearTimeout(timeout);
    if (request === updateRequest) updateController = null;
  }
}

async function openLatestRelease() {
  releaseOpenError.value = null;
  try { await invoke("open_release_page", { tag: latestReleaseTag.value }); }
  catch (cause) { releaseOpenError.value = String(cause); }
}

async function chooseTag(entry: TagEntry) {
  if (activeDialog.value === "expression" && tagPickerPath.value !== null) {
    const path = tagPickerPath.value;
    updateDraftTag(path, entry);
    tagPickerPath.value = null;
    lookupFilter.value = "";
    await nextTick();
    dialog.value?.querySelector<HTMLButtonElement>(`[data-expression-tag="${path.join(".")}"]`)?.focus();
    return;
  }
  if (entry.PrivateCreator != null) {
    form.tag = entry.Tag;
    form.private_creator = entry.PrivateCreator;
  } else {
    form.tag = entry.Tag.replace(/[xX]/g, "0");
    form.private_creator = "";
  }
  closeDialog();
}
function chooseTagFromRow(event: MouseEvent, entry: TagEntry) {
  if (event.target instanceof Element && event.target.closest("button")) return;
  void chooseTag(entry);
}
function chooseUid(entry: UidEntry) { form.sop_class_uid = entry.UID; closeDialog(); }

function changeSearchMode(mode: SearchMode) {
  if (form.search_mode === mode) return;
  if (mode === "multiple" && !form.search_expression_initialized) {
    const children: SearchNode[] = [];
    if (form.tag.trim()) {
      children.push({
        kind: "condition",
        tag: form.tag,
        private_creator: form.private_creator,
        value: form.value,
      });
    }
    form.search_expression = { kind: "group", operator: "and", children };
    form.search_expression_initialized = true;
  }
  form.search_mode = mode;
}

async function openExpressionDialog() {
  if (exportSession.value || closing) return;
  expressionDraft.value = cloneExpression(form.search_expression);
  expressionError.value = null;
  tagPickerPath.value = null;
  activeDialog.value = "expression";
  await nextTick();
  dialog.value?.showModal();
}

async function requestExpressionTag(path: number[]) {
  const draft = expressionDraft.value;
  const request = ++expressionTagRequest;
  const isCurrent = () => request === expressionTagRequest && isCurrentExpressionDraft(draft);
  try {
    await loadTagDictionary();
    if (!isCurrent()) return;
    lookupFilter.value = "";
    tagPickerPath.value = path;
  } catch (cause) {
    if (isCurrent()) showError("errorDictionary", cause);
  }
}

function isCurrentExpressionDraft(draft: SearchNode): boolean {
  return dialog.value?.open === true && activeDialog.value === "expression"
    && expressionDraft.value === draft && tagPickerPath.value === null;
}

function expressionErrorText(cause: unknown): string {
  const message = String(cause);
  const match = /^invalid_search_expression:([^:]+):([^:]+)(?::.*)?$/.exec(message);
  if (!match) return `${t("errorStartSearch")}: ${message}`;
  const keys: Record<string, MessageKey> = {
    tag_required: "expressionTagRequired",
    tag: "expressionInvalidTag",
    empty_group: "expressionEmptyGroup",
    regex: "expressionInvalidRegex",
    expression: "expressionInvalid",
  };
  const key = keys[match[2] ?? ""] ?? "expressionInvalid";
  return t(key, { path: match[1] ?? "root" });
}

function expressionErrorLocation(cause: unknown): { nodePath: string; kind: ExpressionErrorKind } | null {
  const match = /^invalid_search_expression:([^:]+):([^:]+)(?::.*)?$/.exec(String(cause));
  if (!match) return null;
  const kind = match[2];
  if (kind !== "tag_required" && kind !== "tag" && kind !== "empty_group"
    && kind !== "regex" && kind !== "expression") return null;
  return { nodePath: match[1] ?? "root", kind };
}

async function confirmExpression() {
  const draft = expressionDraft.value;
  if (!isCurrentExpressionDraft(draft) || validatingExpressionDraft.value === draft) return;
  expressionError.value = null;
  validatingExpressionDraft.value = draft;
  const settings = snapshotSettings();
  settings.search_mode = "multiple";
  settings.search_expression = cloneExpression(draft);
  try {
    await invoke("validate_search_expression", { settings });
    if (!isCurrentExpressionDraft(draft)) return;
    form.search_expression = settings.search_expression;
    form.search_expression_initialized = true;
    form.search_mode = "multiple";
    closeDialog();
  } catch (cause) {
    if (isCurrentExpressionDraft(draft)) {
      const location = expressionErrorLocation(cause);
      expressionError.value = {
        key: "expressionInvalid",
        path: expressionErrorText(cause),
        ...location,
      };
      if (location) {
        await nextTick();
        const target = dialog.value?.querySelector<HTMLElement>(
          `[data-expression-node-path="${location.nodePath}"] [data-expression-error-target]`,
        );
        target?.scrollIntoView({ block: "center" });
        target?.focus();
      }
    }
  } finally {
    if (validatingExpressionDraft.value === draft) validatingExpressionDraft.value = null;
  }
}

function sort(column: keyof FileRow) {
  if (sortKey.value === column) descending.value = !descending.value;
  else { sortKey.value = column; descending.value = false; }
  resultPage.value = 0;
}

function goToResultPage(event: Event) {
  const input = event.currentTarget;
  if (!(input instanceof HTMLInputElement)) return;
  const requestedPage = Number(input.value);
  const page = Number.isFinite(requestedPage) ? Math.trunc(requestedPage) : 1;
  resultPage.value = Math.max(0, Math.min(page, resultPageCount.value) - 1);
  input.value = String(resultPage.value + 1);
}

function revealTableRow(table: HTMLTableElement, row: HTMLTableRowElement) {
  const scroller = table.closest<HTMLElement>(".table-scroll, .lookup-scroll");
  if (!scroller) return;

  const bounds = scroller.getBoundingClientRect();
  const viewportTop = bounds.top + scroller.clientTop;
  const viewportBottom = viewportTop + scroller.clientHeight;
  const firstHeaderCell = table.tHead?.rows[0]?.cells[0];
  const visibleTop = Math.max(viewportTop, firstHeaderCell?.getBoundingClientRect().bottom ?? viewportTop);
  const rowBounds = row.getBoundingClientRect();
  if (rowBounds.top < visibleTop) scroller.scrollTop -= visibleTop - rowBounds.top;
  else if (rowBounds.bottom > viewportBottom) scroller.scrollTop += rowBounds.bottom - viewportBottom;
}

function navigateTableRows(event: KeyboardEvent) {
  const direction = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
  if (!direction) return;

  const table = event.currentTarget;
  if (!(table instanceof HTMLTableElement)) return;
  const tableRows = Array.from(table.tBodies).flatMap(body => Array.from(body.rows));
  if (!tableRows.length) {
    event.preventDefault();
    return;
  }

  const target = event.target;
  const currentRow = target instanceof Element ? target.closest("tr") : null;
  const currentIndex = currentRow instanceof HTMLTableRowElement && currentRow.closest("table") === table
    ? tableRows.indexOf(currentRow) : -1;
  const nextIndex = currentIndex < 0
    ? (direction > 0 ? 0 : tableRows.length - 1)
    : Math.max(0, Math.min(currentIndex + direction, tableRows.length - 1));
  event.preventDefault();
  if (nextIndex !== currentIndex) {
    const nextRow = tableRows[nextIndex];
    nextRow?.focus({ preventScroll: true });
    if (nextRow) revealTableRow(table, nextRow);
    const file = table.classList.contains("files-table") ? visibleRows.value[nextIndex] : undefined;
    if (file) void selectFile(file);
  }
}

async function selectFile(row: FileRow) {
  selected.value = row;
  details.value = [];
  detailsLoading.value = true;
  const request = ++detailRequest;
  try {
    const items = await invoke<Item[]>("inspect_result", { generation: state.generation, id: row.id });
    if (request === detailRequest) details.value = items;
  } catch (cause) {
    if (request === detailRequest) showError("errorInspect", cause);
  } finally {
    if (request === detailRequest) detailsLoading.value = false;
  }
}

function inspectItem(item: Item) {
  inspected.value = item;
  interpretationVr.value = item.detected_vr;
  interpretationValue.value = null;
  interpretationError.value = null;
  interpretationLoading.value = false;
  interpretationRequest++;
  openDialog("details");
}

async function changeInterpretation() {
  const item = inspected.value;
  const vr = interpretationVr.value;
  const request = ++interpretationRequest;
  interpretationValue.value = null;
  interpretationError.value = null;
  if (!item || vr === item.detected_vr) {
    interpretationLoading.value = false;
    return;
  }
  interpretationLoading.value = true;
  try {
    const value = await invoke<string>("reinterpret_value", { buffer: item.buffer, vr });
    if (request === interpretationRequest) interpretationValue.value = value;
  } catch (cause) {
    if (request === interpretationRequest) interpretationError.value = String(cause);
  } finally {
    if (request === interpretationRequest) interpretationLoading.value = false;
  }
}

async function updateExportMenu(enabled: boolean) {
  exportMenuQueue = exportMenuQueue.then(async () => {
    if (exportEnabled === enabled) return;
    try { await invoke("set_export_enabled", { enabled }); exportEnabled = enabled; }
    catch (cause) { showError("errorExportMenu", cause); }
  });
  await exportMenuQueue;
}

async function refreshSearch() {
  if (disposed) return;
  try {
    const snapshot = await invoke<Snapshot>("search_snapshot", {
      generation: state.generation, offset: rows.value.length, issueOffset: state.issues.length,
    });
    if (snapshot.generation !== state.generation) {
      sortKey.value = null;
      descending.value = false;
      resultPage.value = 0;
      rows.value = [];
      selected.value = null;
      details.value = [];
      detailRequest++;
      state.generation = snapshot.generation;
      state.issues = [];
    }
    Object.assign(state, { working: snapshot.working, total: snapshot.total, searched: snapshot.searched,
      matches: snapshot.matches, current: snapshot.current, status: snapshot.status, issue_count: snapshot.issue_count });
    if (!snapshot.working) cancelRequested.value = false;
    rows.value.push(...snapshot.results);
    state.issues.push(...snapshot.issues);
    if (!selected.value && rows.value.length) void selectFile(rows.value[0]!);
    await updateExportMenu(!state.working && state.matches > 0 && !exportSession.value);
    pollTimer = window.setTimeout(() => void refreshSearch(),
      rows.value.length < state.matches || state.issues.length < state.issue_count ? 50 : state.working ? 250 : 500);
  } catch (cause) {
    showError("errorSearchUpdate", cause);
    pollTimer = window.setTimeout(() => void refreshSearch(), 2000);
  }
}

async function startSearch(inResults: boolean) {
  if (launching.value || exportSession.value || regexInvalid.value) return;
  cancelRequested.value = false;
  launching.value = true;
  error.value = null;
  const searchSettings = snapshotSettings();
  try {
    const settings = await invoke<Settings>("start_search", { settings: searchSettings, inResults });
    form.history = settings.history.map(entry => ({ ...entry, private_creator: entry.private_creator ?? "" }));
    await saveSettings();
  } catch (cause) {
    if (cause === "invalid_search_regex") {
      if (form.pattern === "Regex" && form.value === searchSettings.value
        && form.case_sensitive === searchSettings.case_sensitive && form.whole_word === searchSettings.whole_word) {
        regexValidation.value = "invalid";
      } else {
        showError("errorInvalidRegex");
      }
    } else if (String(cause).startsWith("invalid_search_expression:")) {
      showError("errorInvalidExpression", expressionErrorText(cause));
    } else {
      showError("errorStartSearch", cause);
    }
  }
  finally { launching.value = false; }
}
function searchFromCriteria(event: KeyboardEvent) {
  const target = event.target;
  if (!(target instanceof HTMLInputElement) || target.type !== "text") return;
  event.preventDefault();
  if (launching.value || state.working || !isTauri() || regexInvalid.value) return;
  void startSearch(false);
}
async function cancelSearch() {
  if (!state.working || cancelRequested.value) return;
  cancelRequested.value = true;
  try { await invoke("cancel_search"); }
  catch (cause) {
    cancelRequested.value = false;
    showError("errorCancelSearch", cause);
  }
}
async function chooseFolder() {
  try {
    const path = await invoke<string | null>("choose_folder", { directory: form.search_path });
    if (path !== null) form.search_path = path;
  } catch (cause) { showError("errorChooseFolder", cause); }
}
async function exportResults(kind: ExportKind) {
  if (exportSession.value || closing || launching.value || state.working || dialog.value?.open) return;
  const session: ExportSession = reactive({ id: `${Date.now()}-${++exportSequence}`, kind, phase: "choosing", completed: 0, total: 0, cancelling: false, cancelError: null, cancelOnStart: false });
  exportSession.value = session;
  void updateExportMenu(false);
  exportTask = runExport(session, kind);
  await exportTask;
}

async function runExport(session: ExportSession, kind: ExportKind) {
  let success = true;
  let exportError: unknown;
  const progress = new Channel<ExportProgress>();
  progress.onmessage = event => {
    if (exportSession.value !== session) return;
    session.total = event.total;
    if (event.phase === "started") {
      session.phase = "processing";
      void nextTick().then(() => {
        if (exportSession.value === session && !exportDialog.value?.open) exportDialog.value?.showModal();
      });
      if (session.cancelOnStart) void cancelExport();
    } else if (event.phase === "processing") {
      session.completed = event.completed;
    } else {
      session.completed = event.total;
      session.phase = "saving";
    }
  };
  try {
    const result = await invoke<ExportResult>("export_results", { textFileLabel: t("textFiles"), jobId: session.id, progress, kind });
    if (result.status === "saved") state.status = `Exported results to ${result.path}`;
  } catch (cause) { success = false; exportError = cause; }
  finally {
    if (exportCancelTask) await exportCancelTask;
    if (exportDialog.value?.open) exportDialog.value.close();
    if (!success && session.cancelError !== null) {
      showError("errorExport", `${String(exportError)}; ${t("errorCancelExport")}: ${String(session.cancelError)}`);
    } else if (!success) showError("errorExport", exportError);
    else if (session.cancelError !== null) showError("errorCancelExport", session.cancelError);
    if (exportSession.value === session) exportSession.value = null;
    exportTask = null;
    void updateExportMenu(!state.working && state.matches > 0);
  }
  return success && session.cancelError === null;
}

async function cancelExport() {
  const session = exportSession.value;
  if (!session) return;
  if (exportCancelTask) return exportCancelTask;
  if (session.cancelling) return;
  if (session.phase === "choosing") { session.cancelOnStart = true; return; }
  session.cancelling = true;
  session.cancelError = null;
  const task = (async () => {
    try {
      const accepted = await invoke<boolean>("cancel_export", { jobId: session.id });
      if (!accepted && exportSession.value === session) session.cancelling = false;
    } catch (cause) {
      session.cancelError = cause;
      session.cancelling = false;
    }
  })();
  exportCancelTask = task;
  await task;
  if (exportCancelTask === task) exportCancelTask = null;
}
type FileAction = { generation: number; id: number; action: "open" | "folder" | "copy_name" | "copy_path" };
async function fileAction({ generation, id, action }: FileAction) {
  try {
    await invoke("file_action", { generation, id, action });
    if (action.startsWith("copy_")) state.status = action === "copy_name" ? "Copied file name" : "Copied full path";
  } catch (cause) { showError("errorFileAction", cause); }
}
async function showContext(event: MouseEvent, row: FileRow) {
  if (contextMenuPending) return;
  void selectFile(row);
  if (!contextMenuReady) { showError("errorNativeMenu"); return; }
  const bounds = (event.currentTarget as HTMLElement).getBoundingClientRect();
  const position = event.button === 0 ? { x: bounds.left, y: bounds.bottom } : null;
  const labels = { openFile: t("openFile"), openDirectory: t("openDirectory"), copyName: t("copyName"), copyPath: t("copyPath") };
  contextMenuPending = true;
  try { await invoke("show_result_menu", { generation: state.generation, id: row.id, labels, position }); }
  catch (cause) { showError("errorContextMenu", cause); }
  finally { contextMenuPending = false; }
}
function applyHistory(index: number) {
  const entry = form.history[index];
  if (entry) {
    form.search_path = entry.search_path;
    form.file_types = entry.file_types;
    form.sop_class_uid = entry.sop_class_uid;
    form.search_mode = entry.search_mode ?? "single";
    if (form.search_mode === "single") {
      form.tag = entry.tag;
      form.private_creator = entry.private_creator ?? "";
      form.value = entry.value;
    } else {
      form.search_expression = cloneExpression(entry.search_expression);
      form.search_expression_initialized = true;
    }
    loadCriteriaDictionaries();
  }
}
async function updateMemory() {
  try { memory.value = await invoke<number>("sample_memory"); memoryError.value = null; }
  catch (cause) { memory.value = null; memoryError.value = cause; }
  if (!disposed) memoryTimer = window.setTimeout(() => void updateMemory(), 3000);
}
async function exitApp() {
  if (closing) return;
  closing = true;
  try {
    const session = exportSession.value;
    const task = exportTask;
    if (session && task) {
      await cancelExport();
      if (!await task) return;
    }
    await nextTick();
    await Promise.all([themeQueue, languageQueue, fontSizeQueue]);
    if (await saveSettings()) await invoke("exit_app");
  } catch (cause) { showError("errorExit", cause); }
  finally { closing = false; }
}

onMounted(async () => {
  window.addEventListener("languagechange", updateSystemLanguage);
  synchronizeLanguage();
  if (workspace.value) workspaceWidth.value = workspace.value.clientWidth;
  resizeObserver = new ResizeObserver(entries => {
    for (const entry of entries) {
      if (entry.target === workspace.value) workspaceWidth.value = entry.contentRect.width;
      if (entry.target === results.value) resultsHeight.value = entry.contentRect.height;
    }
  });
  if (workspace.value) resizeObserver.observe(workspace.value);
  if (results.value) resizeObserver.observe(results.value);
  if (!isTauri()) { showError("errorBackend"); return; }
  try { appVersion.value = await getVersion(); }
  catch (cause) { showError("errorLoadVersion", cause); }
  if (appVersion.value) {
    try { await getCurrentWindow().setTitle(`DicomGrep v${appVersion.value}`); }
    catch (cause) { showError("errorSetWindowTitle", cause); }
  }
  try { dictionaryWarnings.value = await invoke<string[]>("dictionary_warnings"); }
  catch (cause) { showError("errorDictionaryWarnings", cause); }
  try {
    const settings = await invoke<Settings>("load_settings");
    Object.assign(form, settings, {
      private_creator: settings.private_creator ?? "",
      history: settings.history.map(entry => ({ ...entry, private_creator: entry.private_creator ?? "" })),
    });
    loadCriteriaDictionaries();
    await nextTick();
    ready = true;
  } catch (cause) {
    Object.assign(form, defaultSettings());
    showError("errorLoadSettings", cause);
  }
  document.documentElement.dataset.theme = form.theme;
  synchronizeFontSize();
  try { await invoke("set_theme", { theme: form.theme }); }
  catch (cause) { showError("errorSyncTheme", cause); }
  try {
    listeners.push(await listen<ThemePreference>("theme-requested", event => changeTheme(event.payload)));
    listeners.push(await listen<LanguagePreference>("language-requested", event => changeLanguage(event.payload)));
    listeners.push(await listen<FontSize>("font-size-requested", event => changeFontSize(event.payload)));
    listeners.push(await listen<FileAction>("file-action-requested", event => void fileAction(event.payload)));
    contextMenuReady = true;
    languageReady = true;
    synchronizeLanguage();
    fontSizeReady = true;
    synchronizeFontSize();
    listeners.push(await listen("open-about", () => void openDialog("about")));
    listeners.push(await listen("export-results", () => void exportResults("details")));
    listeners.push(await listen("export-paths", () => void exportResults("paths")));
    listeners.push(await listen("exit-requested", () => void exitApp()));
    listeners.push(await getCurrentWindow().onCloseRequested(async event => {
      event.preventDefault();
      await exitApp();
    }));
  } catch (cause) { showError("errorNativeMenu", cause); }
  if (!disposed) { void refreshSearch(); void updateMemory(); }
});
onBeforeUnmount(() => {
  disposed = true;
  updateRequest++;
  updateController?.abort();
  window.removeEventListener("languagechange", updateSystemLanguage);
  resizeObserver?.disconnect();
  window.clearTimeout(pollTimer); window.clearTimeout(memoryTimer); window.clearTimeout(saveTimer);
  listeners.forEach(unlisten => unlisten());
});
</script>

<template>
  <div class="app">
    <div v-if="error" class="error" role="alert">{{ errorText }} <button :aria-label="t('close')" @click="error = null">×</button></div>
    <main ref="workspace" class="workspace">
      <aside id="search-criteria" class="criteria" :style="{ width: `${displayedCriteriaWidth}px` }" @keydown.enter="searchFromCriteria">
        <h2>{{ t("searchCriteria") }}</h2>
        <label for="search-path">{{ t("searchPath") }}</label>
        <div class="field-with-button"><input id="search-path" v-model="form.search_path"><button :title="t('chooseFolder')" :aria-label="t('chooseFolder')" @click="chooseFolder">...</button></div>
        <label for="file-types">{{ t("fileTypes") }}</label><input id="file-types" v-model="form.file_types">
        <label for="sop-uid">{{ t("sopUid") }}</label>
        <div class="field-with-button"><input id="sop-uid" v-model="form.sop_class_uid" @focus="focusSopUid"><button :aria-label="t('sopDictionary')" @click="openDialog('sop')">...</button></div>
        <p v-if="sopClassPreview !== null" class="criteria-name-preview" aria-live="polite">{{ sopClassPreview }}</p>
        <fieldset class="search-mode">
          <legend>{{ t("searchMode") }}</legend>
          <div class="search-mode-buttons">
            <button type="button" :aria-pressed="form.search_mode === 'single'" @click="changeSearchMode('single')">{{ t("singleCondition") }}</button>
            <button type="button" :aria-pressed="form.search_mode === 'multiple'" @click="changeSearchMode('multiple')">{{ t("multipleConditions") }}</button>
          </div>
        </fieldset>
        <template v-if="form.search_mode === 'single'">
          <label for="dicom-tag">{{ t("dicomTag") }}</label>
          <div class="field-with-button"><input id="dicom-tag" v-model="form.tag" @focus="focusTag"><button :aria-label="t('tagDictionary')" @click="openDialog('tag')">...</button></div>
          <p v-if="tagPreview !== null" class="criteria-name-preview" aria-live="polite">{{ tagPreview }}</p>
          <label for="private-creator">{{ t("privateCreator") }}</label><input id="private-creator" v-model="form.private_creator">
          <label for="tag-value">{{ t("tagValue") }}</label>
          <input id="tag-value" v-model="form.value" :aria-invalid="regexInvalid ? 'true' : undefined"
                 :aria-describedby="regexInvalid || regexValidation === 'unavailable' ? 'regex-validation-message' : undefined">
          <p v-if="regexInvalid" id="regex-validation-message" class="field-error" role="alert">{{ t("errorInvalidRegex") }}</p>
          <p v-else-if="form.search_mode === 'single' && regexValidation === 'unavailable'" id="regex-validation-message" class="field-error" role="alert">
            {{ t("errorRegexValidation") }}<template v-if="regexValidationFailure !== null">: {{ String(regexValidationFailure) }}</template>
          </p>
        </template>
        <div v-else class="expression-summary">
          <span>{{ expressionSummary }}</span>
          <button type="button" @click="openExpressionDialog">{{ t("editConditions") }}</button>
          <small>{{ t("expressionFileScope") }}</small>
        </div>
        <RecentSearches :entries="recentSearchLabels" :label="t('recentSearches')" @select="applyHistory" />
        <div class="button-row">
          <button :disabled="launching || state.working || !isTauri() || regexInvalid" @click="startSearch(false)">{{ t("search") }}</button>
          <button :disabled="launching || state.working || !state.matches || regexInvalid" @click="startSearch(true)">{{ t("searchInResults") }}</button>
          <button :disabled="!state.working || cancelRequested" @click="cancelSearch">{{ t("cancel") }}</button>
        </div>
        <label class="check"><input v-model="form.case_sensitive" type="checkbox"> {{ t("caseSensitive") }}</label>
        <label class="check"><input v-model="form.whole_word" type="checkbox"> {{ t("wholeValue") }}</label>
        <label class="inline-field">{{ t("pattern") }} <select v-model="form.pattern"><option value="Normal">{{ t("normal") }}</option><option value="Wildcard">{{ t("wildcard") }}</option><option value="Regex">{{ t("regex") }}</option></select></label>
        <label class="check"><input v-model="form.include_subfolders" type="checkbox"> {{ t("includeSubfolders") }}</label>
        <label class="inline-field">{{ t("threads") }} <select v-model.number="form.search_threads"><option :value="0">{{ t("auto") }}</option><option v-for="count in maxThreads" :key="count" :value="count">{{ count }}</option></select></label>
      </aside>
      <div class="splitter" role="separator" :aria-label="t('resizeCriteria')" aria-orientation="vertical"
           aria-controls="search-criteria" :aria-valuemin="minimumCriteriaWidth"
           :aria-valuemax="Math.round(maximumCriteriaWidth)" :aria-valuenow="Math.round(displayedCriteriaWidth)"
           tabindex="0" @pointerdown="startSplitterDrag($event, 'criteria')" @pointermove="moveSplitter"
           @pointerup="endSplitterDrag" @pointercancel="endSplitterDrag" @lostpointercapture="endSplitterDrag"
           @keydown="splitterKeydown($event, 'criteria')"></div>
      <section ref="results" class="results" :aria-label="t('results')">
        <section id="matching-files" class="result-pane files-pane" aria-labelledby="files-heading"
                 :style="{ height: resultsHeight ? `${displayedFilesHeight}px` : 'calc(50% - 4px)' }">
            <div class="files-heading">
              <h3 id="files-heading">{{ t("matchingFiles") }} ({{ state.matches }})</h3>
              <div v-if="rows.length > 200" class="pagination">
                <button :aria-label="t('firstPage')" :disabled="resultPage === 0" @click="resultPage = 0">|&lt;</button>
                <button :aria-label="t('previous')" :disabled="resultPage === 0" @click="resultPage--">&lt;</button>
                <input class="page-number" type="number" min="1" :max="resultPageCount" :value="resultPage + 1"
                       :aria-label="t('pageNumber')" @change="goToResultPage" @keydown.enter="goToResultPage">
                <span>/ {{ resultPageCount }}</span>
                <button :aria-label="t('next')" :disabled="resultPage + 1 >= resultPageCount" @click="resultPage++">&gt;</button>
                <button :aria-label="t('lastPage')" :disabled="resultPage + 1 >= resultPageCount" @click="resultPage = resultPageCount - 1">&gt;|</button>
              </div>
            </div>
          <div class="table-scroll">
            <table v-resizable-columns="columnLabels" class="files-table" @keydown="navigateTableRows">
              <thead><tr><th v-for="column in ([['filename','filename'],['patient','patient'],['sop_name','sopClass'],['matches','matches'],['sop_uid','sopUid'],['directory','locatedIn']] as const)" :key="column[0]"><button class="sort-button" @click="sort(column[0])">{{ t(column[1]) }}{{ sortKey === column[0] ? (descending ? ' ↓' : ' ↑') : '' }}</button></th></tr></thead>
              <tbody><tr v-for="row in visibleRows" :key="row.id" :class="{ selected: selected?.id === row.id }" tabindex="0" @click="selectFile(row)" @keydown.enter="selectFile(row)" @contextmenu.prevent.stop="showContext($event, row)">
                <td :title="row.filename">{{ row.filename }}</td><td :title="row.patient">{{ row.patient }}</td><td :title="row.sop_name">{{ row.sop_name }}</td><td>{{ row.matches }}</td><td>{{ row.sop_uid }}</td><td :title="row.directory">{{ row.directory }}</td>
              </tr></tbody>
            </table>
          </div>
        </section>
        <div class="splitter results-splitter" role="separator" :aria-label="t('resizeFiles')"
             aria-orientation="horizontal" aria-controls="matching-files"
             :aria-valuemin="Math.round(minimumFilesHeight)" :aria-valuemax="Math.round(maximumFilesHeight)"
             :aria-valuenow="Math.round(displayedFilesHeight)" tabindex="0"
             @pointerdown="startSplitterDrag($event, 'files')" @pointermove="moveSplitter"
             @pointerup="endSplitterDrag" @pointercancel="endSplitterDrag" @lostpointercapture="endSplitterDrag"
             @keydown="splitterKeydown($event, 'files')"></div>
        <section class="result-pane tags-pane" aria-labelledby="tags-heading"><div class="table-scroll">
          <h3 id="tags-heading">{{ t("matchedTags") }}</h3>
          <p v-if="detailsLoading">{{ t("loadingDetails") }}</p><p v-else-if="!selected">{{ t("selectFile") }}</p>
          <table v-else v-resizable-columns="columnLabels" class="tags-table" @keydown="navigateTableRows"><thead><tr><th>{{ t("tag") }}</th><th>{{ t("name") }}</th><th>{{ t("value") }}</th><th>{{ t("details") }}</th></tr></thead>
            <tbody><tr v-for="(item, index) in details" :key="index" tabindex="0"><td class="mono">{{ item.tag }}</td><td>{{ item.name === "Unknown Tag" ? t("unknownTag") : item.name }}</td><td :title="item.value">{{ item.value }}</td><td><button @click="inspectItem(item)">{{ t("inspect") }}</button></td></tr></tbody>
          </table>
        </div></section>
      </section>
    </main>
    <details v-if="state.issue_count" class="issues"><summary>{{ t("searchIssues", { count: state.issue_count }) }}</summary><div v-for="(issue, index) in state.issues" :key="index">{{ issue }}</div></details>
    <section v-if="dictionaryWarnings.length" class="issues" role="status" aria-live="polite">
      <strong>{{ t("dictionaryWarnings") }}</strong>
      <div v-for="(warning, index) in dictionaryWarnings" :key="index">
        {{ warning }} <button :aria-label="t('dismissWarning')" @click="dictionaryWarnings.splice(index, 1)">×</button>
      </div>
    </section>
    <footer class="status-bar"><span :title="state.current">{{ statusText }}</span><span class="status-count" :title="t('statusCounts')">{{ state.matches }} / {{ state.searched }} / {{ state.total }}</span>
      <div class="search-progress" role="progressbar" :aria-label="t('searchProgress')"
           :aria-valuemin="0" :aria-valuemax="Math.max(1, state.total)" :aria-valuenow="state.searched"
           :aria-valuetext="t('searchProgressValue', { searched: state.searched, total: state.total, matches: state.matches })"
           :title="t('searchProgressTooltip')">
        <div class="progress-matched" :style="{ width: `${searchProgress.matched}%` }"></div><div class="progress-unmatched" :style="{ width: `${searchProgress.unmatched}%` }"></div>
      </div>
      <span :title="t('memoryTooltip', { value: memoryText })">{{ memoryText }}</span></footer>
    <dialog ref="dialog" :class="{ 'lookup-dialog': activeDialog === 'tag' || activeDialog === 'sop', 'expression-dialog': activeDialog === 'expression' }" @close="dialogClosed">
      <template v-if="activeDialog === 'tag' || activeDialog === 'sop' || (activeDialog === 'expression' && tagPickerPath !== null)">
        <div class="dialog-heading">
          <h2>{{ activeDialog === "expression" ? t("tagDictionaryTitle") : t(activeDialog === "tag" ? "tagDictionaryTitle" : "sopDictionaryTitle") }}</h2>
          <button :aria-label="t(activeDialog === 'expression' ? 'backToConditions' : 'close')"
                  @click="activeDialog === 'expression' ? leaveExpressionTagPicker() : closeDialog()">{{ activeDialog === "expression" ? "‹" : "×" }}</button>
        </div>
        <label class="filter-field">{{ t("filter") }} <input v-model="lookupFilter"></label>
        <div class="entry-count">{{ lookupCount }} {{ t(activeDialog === "tag" ? "tags" : "uids") }}</div>
        <div class="lookup-scroll"><table v-if="activeDialog === 'tag' || tagPickerPath !== null" v-resizable-columns="columnLabels" class="lookup-table" @keydown="navigateTableRows"><thead><tr><th>{{ t("tag") }}</th><th>{{ t("privateCreator") }}</th><th>{{ t("name") }}</th><th>{{ t("keyword") }}</th><th>VR</th><th>VM</th><th>{{ t("retired") }}</th></tr></thead><tbody><tr v-for="entry in filteredTags" :key="JSON.stringify([entry.Tag, entry.PrivateCreator ?? null])" tabindex="0" @dblclick="chooseTagFromRow($event, entry)"><td><button @click="chooseTag(entry)">{{ entry.Tag }}</button></td><td>{{ entry.PrivateCreator ?? "" }}</td><td :title="entry.Name">{{ entry.Name }}</td><td>{{ entry.Keyword }}</td><td>{{ entry.VR }}</td><td>{{ entry.VM }}</td><td>{{ t(entry.IsRetired ? "yes" : "no") }}</td></tr></tbody></table>
          <table v-else v-resizable-columns="columnLabels" class="lookup-table" @keydown="navigateTableRows"><thead><tr><th>UID</th><th>{{ t("name") }}</th><th>{{ t("type") }}</th><th>{{ t("retired") }}</th></tr></thead><tbody><tr v-for="entry in filteredUids" :key="entry.UID" tabindex="0" @dblclick="chooseUid(entry)"><td><button @click="chooseUid(entry)">{{ entry.UID }}</button></td><td :title="entry.Name">{{ entry.Name }}</td><td>{{ entry.Type }}</td><td>{{ t(entry.IsRetired ? "yes" : "no") }}</td></tr></tbody></table>
        </div>
      </template>
      <template v-else-if="activeDialog === 'expression'">
        <div class="dialog-heading">
          <div>
            <h2>{{ t("conditionBuilder") }}</h2>
            <p>{{ t("expressionFileScope") }}</p>
          </div>
          <button :aria-label="t('close')" @click="closeDialog">×</button>
        </div>
        <div class="expression-editor-scroll">
          <TagExpressionEditor
            :node="expressionDraft"
            :path="[]"
            :t="t"
            :error-path="expressionError?.nodePath ?? null"
            :error-kind="expressionError?.kind ?? null"
            @update:node="expressionDraft = $event"
            @request-tag="requestExpressionTag"
          />
        </div>
        <p v-if="expressionError" class="field-error" role="alert">{{ expressionError.path }}</p>
        <div class="expression-dialog-actions">
          <button type="button" @click="closeDialog">{{ t("cancel") }}</button>
          <button type="button" :disabled="validatingExpressionDraft === expressionDraft" @click="confirmExpression">{{ t("applyConditions") }}</button>
        </div>
      </template>
      <template v-else-if="activeDialog === 'details' && inspected">
        <div class="dialog-heading"><h2>{{ t("tagDetails") }}</h2><button :aria-label="t('close')" @click="closeDialog">×</button></div>
        <div class="details-metadata"><div class="mono">{{ t("tag") }}: {{ inspected.tag }}</div><div>{{ t("name") }}: {{ inspected.name === "Unknown Tag" ? t("unknownTag") : inspected.name }}</div><div v-if="inspected.private_creator">{{ t("privateCreator") }}: {{ inspected.private_creator }}</div><div>{{ t("keyword") }}: {{ inspected.keyword }}</div><div>{{ t("detectedVR") }}: {{ inspected.detected_vr }} &nbsp; {{ t("dictionaryVR") }}: {{ inspected.vr || "—" }} &nbsp; VM: {{ inspected.vm }}</div><div>{{ t("retired") }}: {{ t(inspected.retired ? "yes" : "no") }} &nbsp; {{ t("private") }}: {{ t(inspected.private ? "yes" : "no") }}</div></div>
        <label for="interpret-vr">{{ t("interpretAs") }}</label><select id="interpret-vr" v-model="interpretationVr" @change="changeInterpretation"><option v-for="vr in standardVrs" :key="vr" :value="vr">{{ vr }}</option></select>
        <label for="display-value">{{ t("displayValue") }}</label><textarea id="display-value" :value="displayValue" readonly></textarea><p v-if="interpretationLoading">{{ t("loadingValue") }}</p><p v-if="interpretationError" role="alert">{{ t("errorInterpretValue") }}: {{ interpretationError }}</p><div>{{ t("valueBuffer", { count: inspected.buffer.length }) }}</div><pre class="buffer">{{ bufferText }}</pre>
      </template>
      <template v-else-if="activeDialog === 'about'">
        <div class="dialog-heading"><h2>{{ t("aboutTitle") }}</h2><button :aria-label="t('close')" @click="closeDialog">×</button></div>
        <h2>DicomGrep</h2><p>{{ t("version", { version: appVersion }) }}</p><p>{{ t("description") }}</p><p>{{ t("license") }}</p>
        <p class="project-homepage">{{ t("projectHomepage") }}: <a :href="projectHomepage" @click.prevent="openProjectHomepage">{{ projectHomepage }}</a></p>
        <p v-if="homepageError !== null" role="alert">{{ t("errorProjectHomepage") }}: {{ homepageError }}</p>
        <p v-if="updateStatus === 'checking'">{{ t("checkingUpdates") }}</p>
        <p v-else-if="updateStatus === 'current'">{{ t("upToDate", { version: latestReleaseVersion }) }}</p>
        <p v-else-if="updateStatus === 'available'">{{ t("updateAvailable", { version: latestReleaseVersion }) }}</p>
        <p v-if="updateError" role="alert">{{ t(updateError.key, updateError.status === undefined ? undefined : { status: updateError.status }) }}</p>
        <p v-if="releaseOpenError !== null" role="alert">{{ t("errorOpenRelease") }}: {{ releaseOpenError }}</p>
        <div class="update-actions">
          <button :disabled="updateStatus === 'checking'" @click="checkForUpdates">{{ t("checkForUpdates") }}</button>
          <button v-if="updateStatus === 'available'" @click="openLatestRelease">{{ t("viewRelease") }}</button>
        </div>
      </template>
    </dialog>
    <dialog ref="exportDialog" aria-labelledby="export-progress-title" @cancel.prevent="cancelExport">
      <template v-if="exportSession">
        <div class="dialog-heading"><h2 id="export-progress-title">{{ t("exportProgress") }}</h2></div>
        <p>{{ t("exportProgressCount", { completed: exportSession.completed, total: exportSession.total }) }}</p>
        <progress class="export-progress" :value="exportSession.completed" :max="Math.max(1, exportSession.total)"
                  :aria-label="t('exportProgress')" :aria-valuetext="t('exportProgressCount', { completed: exportSession.completed, total: exportSession.total })"></progress>
        <p v-if="exportSession.cancelling || exportSession.phase === 'saving'">{{ exportSession.cancelling ? t(exportSession.kind === "paths" ? "exportPathsCancelling" : "exportCancelling") : t("exportSaving") }}</p>
        <p v-if="exportSession.cancelError !== null" role="alert">{{ t("errorCancelExport") }}: {{ String(exportSession.cancelError) }}</p>
        <div class="export-actions"><button :disabled="exportSession.cancelling" @click="cancelExport">{{ t("cancel") }}</button></div>
      </template>
    </dialog>
  </div>
</template>
