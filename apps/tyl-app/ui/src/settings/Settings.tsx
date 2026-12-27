import {
  batch,
  createSignal,
  createEffect,
  onCleanup,
  onMount,
  Show,
  For,
} from "solid-js";
import { getVersion } from "@tauri-apps/api/app";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { Icon, type IconName } from "../shared/Icon";
import { AddAiEngineButton } from "./AddAiEngineButton";
import { AiModelDialog, DeleteAiModelDialog, isOpenAi, modelDescription, modelLabel, modelReady, newModel, type AiModel, type AiModelEdit, type AiModelUpdate } from "./AiModels";
import { Switch, SWITCH_SLIDE_MS } from "./Switch";
import { Logo } from "../shared/Logo";
import { MacAccessibilityHelp } from "../shared/MacAccessibilityHelp";
import { applyTheme, type ColorScheme, type Theme } from "../shared/theme";
import { installContextMenuGuard } from "../shared/contextMenu";
import { isMac, isWindows } from "../shared/platform";
import {
  applyLanguage,
  localizedError,
  tr,
  type LanguagePreference,
} from "../shared/i18n";
import {
  languageLabel,
  TRANSLATION_LANGUAGES,
  type TranslationLanguage,
} from "../shared/languages";

interface ExcludedApp {
  id: string;
  name: string;
}
interface Proxy {
  mode: string; // "off" | "system" | "manual"
  url: string;
}
interface DictionarySettings {
  enabled: boolean;
  provider: "auto" | "youdao" | "iciba" | "bing" | "local";
  local?: LocalDictionary;
}
interface LocalDictionary {
  path: string;
  title: string;
  audio_files: string[];
}
interface LanguageRoutingSettings {
  mode: "smart" | "fixed_target" | "fixed_pair";
  primary: TranslationLanguage;
  secondary: TranslationLanguage;
  source: TranslationLanguage;
  target: TranslationLanguage;
}
interface SettingsData {
  language: LanguagePreference;
  hotkey: string;
  trigger_mode: "hotkey" | "automatic";
  excluded_apps: ExcludedApp[];
  /** 有序启用引擎；第一个 = 主引擎（弹窗 tab 顺序同此） */
  engines: string[];
  result_display: "tabs" | "stacked";
  remember_last_engine: boolean;
  stacked_request: "parallel" | "on_demand";
  language_routing: LanguageRoutingSettings;
  theme: Theme;
  color_scheme: ColorScheme;
  show_source: boolean;
  proxy: Proxy;
  dictionary: DictionarySettings;
  gpu_acceleration: boolean;
  log_level: "off" | "error" | "warn" | "info" | "debug" | "trace";
}

interface GpuStatus {
  requested: boolean;
  software: boolean;
  external_override: boolean;
}

interface MacCaptureStatus {
  registered: boolean | null;
  accessibility: boolean;
}

type Tab = "general" | "capture" | "translate" | "network" | "about";
type ProjectPage = "repository" | "releases";

/** 引擎元数据（标签+说明）。顺序即追加时的展示顺序。 */
const ALL_ENGINE_IDS = [
  "bing",
  "youdao",
  "yandex",
  "iciba",
  "google",
  "mymemory",
  "bilibili",
];

function engineMeta(id: string): { label: string; desc: string } {
  return {
    bing: { label: tr("必应", "Bing"), desc: tr("通用文本与日常阅读", "General text and everyday reading") },
    youdao: { label: tr("有道", "Youdao"), desc: tr("短文本翻译，免配置内部接口", "Short text via a key-free internal endpoint") },
    yandex: { label: "Yandex", desc: tr("多语言及长文翻译，免配置", "Key-free multilingual and long-text translation") },
    iciba: { label: tr("金山", "Kingsoft"), desc: tr("中短文本，国内访问较快", "Short and medium text; fast access in China") },
    google: { label: "Google", desc: tr("多语言翻译，部分网络需代理", "Multilingual translation; some networks require a proxy") },
    mymemory: { label: "MyMemory", desc: tr("社区翻译记忆库", "Community translation memory") },
    bilibili: { label: tr("哔哩翻译", "Bilibili"), desc: tr("Index-Translate 流式翻译，免 Key", "Key-free streaming with Index-Translate") },
  }[id] ?? { label: id, desc: "" };
}

function palettes(): { id: ColorScheme; label: string }[] {
  return [
    { id: "jade", label: tr("松石", "Jade") },
    { id: "indigo", label: tr("靛蓝", "Indigo") },
    { id: "plum", label: tr("岩紫", "Plum") },
  ];
}

function formatHotkey(value: string) {
  const names: Record<string, string> = {
    ctrl: "Ctrl",
    control: "Ctrl",
    alt: isMac ? "Option" : "Alt",
    shift: "Shift",
    meta: isMac ? "Command" : "Win",
  };
  return value
    .split("+")
    .map((part) => names[part.toLowerCase()] ?? part.toUpperCase())
    .join("+");
}

function pageMeta(tab: Tab): { eyebrow: string; title: string; desc: string } {
  return {
    general: {
      eyebrow: "GENERAL",
      title: tr("通用", "General"),
      desc: tr("管理界面外观与系统行为", "Manage appearance and system behavior"),
    },
    capture: {
      eyebrow: "CAPTURE",
      title: tr("取词", "Capture"),
      desc: tr("设置如何读取选区与触发翻译", "Choose how TYL reads selections and starts translating"),
    },
    translate: {
      eyebrow: "TRANSLATION",
      title: tr("翻译", "Translation"),
      desc: tr("选择结果布局并安排翻译引擎优先级", "Choose a result layout and translation engine priority"),
    },
    network: {
      eyebrow: "NETWORK",
      title: tr("网络", "Network"),
      desc: tr("配置翻译服务使用的连接与代理方式", "Configure connectivity and proxy settings"),
    },
    about: {
      eyebrow: "ABOUT",
      title: tr("关于", "About"),
      desc: tr("查看 TYL 的版本与开源项目", "Version and open-source project information"),
    },
  }[tab];
}

export function Settings() {
  const [s, setS] = createSignal<SettingsData | null>(null);
  const [appVersion, setAppVersion] = createSignal<string>();
  const [status, setStatus] = createSignal("");
  const [statusError, setStatusError] = createSignal(false);
  const [recording, setRecording] = createSignal(false);
  const [autostart, setAutostart] = createSignal(false);
  const [tab, setTab] = createSignal<Tab>("general");
  const [saved, setSaved] = createSignal<SettingsData>();
  const [saving, setSaving] = createSignal(false);
  const [choosingFile, setChoosingFile] = createSignal(false);
  const [models, setModels] = createSignal<AiModel[]>([]);
  const [modelEditor, setModelEditor] = createSignal<{ model: AiModel; existing: boolean }>();
  const [modelToDelete, setModelToDelete] = createSignal<AiModel>();
  const [modelNotice, setModelNotice] = createSignal("");
  const [gpuStatus, setGpuStatus] = createSignal<GpuStatus | null>(null);
  const [macCaptureStatus, setMacCaptureStatus] = createSignal<MacCaptureStatus>();
  const [savedGpu, setSavedGpu] = createSignal(false);
  const restartRequired = () => gpuStatus() !== null && savedGpu() !== gpuStatus()!.requested;
  const [engineLayout, setEngineLayout] = createSignal<string[]>();
  const displayedEngines = () => engineLayout() ?? s()?.engines ?? [];
  let engineLayoutTimer = 0;
  let statusTimer = 0;
  let restoreScrollFrame = 0;
  let contentScroll: HTMLDivElement | undefined;
  let addModelButton: HTMLButtonElement | undefined;
  let removeContextMenu = () => {};
  let removeWindowDrag = () => {};
  let dragOrigin: { x: number; y: number } | undefined;
  const scrollOffsets: Record<Tab, number> = {
    general: 0,
    capture: 0,
    translate: 0,
    network: 0,
    about: 0,
  };
  let unlistenPermission: Promise<UnlistenFn> | undefined;
  let unlistenMode: Promise<UnlistenFn> | undefined;
  let removeRecording: (() => void) | undefined;
  const dirty = () => Boolean(s()) && JSON.stringify(s()) !== JSON.stringify(saved());
  const refreshMacCaptureStatus = async () => {
    if (!isMac) return;
    try {
      setMacCaptureStatus(await invoke<MacCaptureStatus>("mac_capture_status"));
    } catch (e) {
      showError(localizedError(e, "Could not check capture status"));
    }
  };
  const beginWindowDrag = (event: PointerEvent) => {
    if (event.button !== 0) return;
    const target = event.target;
    if (
      target instanceof Element &&
      target.closest("button, input, select, textarea, a, [role='button']")
    )
      return;
    event.preventDefault();
    dragOrigin = { x: event.clientX, y: event.clientY };
  };
  createEffect(() => {
    if (!s()) return;
    applyLanguage(s()!.language ?? "system");
    applyTheme(s()!.theme ?? "system", s()!.color_scheme ?? "indigo");
    document.title = tr("TYL 设置", "TYL Settings");
  });
  onCleanup(() => {
    window.clearTimeout(statusTimer);
    window.clearTimeout(engineLayoutTimer);
    window.cancelAnimationFrame(restoreScrollFrame);
    removeContextMenu();
    removeWindowDrag();
    removeRecording?.();
    void unlistenMode?.then(remove => remove());
    void unlistenPermission?.then(remove => remove());
    if (isMac) window.removeEventListener("focus", refreshMacCaptureStatus);
  });

  onMount(async () => {
    void getVersion().then(setAppVersion, () => {});
    unlistenMode = listen<SettingsData["trigger_mode"]>("tyl://trigger-mode", ({payload}) => {
      if (!s()) return;
      cancelRecord();
      patch({ trigger_mode: payload });
      setSaved(prev => prev && { ...prev, trigger_mode: payload });
      void refreshMacCaptureStatus();
    });
    removeContextMenu = installContextMenuGuard();
    if (isMac) {
      window.addEventListener("focus", refreshMacCaptureStatus);
      unlistenPermission = listen("tyl://accessibility-granted", refreshMacCaptureStatus);
    }
    const cancelDrag = () => {
      dragOrigin = undefined;
    };
    const moveDrag = (event: PointerEvent) => {
      if (!dragOrigin) return;
      if (!(event.buttons & 1)) {
        cancelDrag();
        return;
      }
      if (
        Math.hypot(event.clientX - dragOrigin.x, event.clientY - dragOrigin.y) <
        4
      )
        return;
      cancelDrag();
      void getCurrentWindow()
        .startDragging()
        .catch((e) => showError(localizedError(e, "Could not move the window")));
    };
    window.addEventListener("pointermove", moveDrag);
    window.addEventListener("pointerup", cancelDrag);
    window.addEventListener("pointercancel", cancelDrag);
    removeWindowDrag = () => {
      window.removeEventListener("pointermove", moveDrag);
      window.removeEventListener("pointerup", cancelDrag);
      window.removeEventListener("pointercancel", cancelDrag);
    };
    try {
      const { llm_models, ...initial } = await invoke<SettingsData & { llm_models: AiModel[] }>("get_settings");
      applyLanguage(initial.language ?? "system");
      setModels(llm_models ?? []);
      setS(initial);
      setSaved(initial);
      setSavedGpu(initial.gpu_acceleration ?? false);
      if (!isMac) setGpuStatus(await invoke<GpuStatus>("get_gpu_status"));
      setAutostart(await invoke<boolean>("get_autostart"));
      await refreshMacCaptureStatus();
    } catch (e) {
      showError(localizedError(e, "Could not load settings"));
    }
  });

  const toggleAutostart = async (on: boolean) => {
    setAutostart(on);
    try {
      await invoke("set_autostart", { enabled: on });
      flashStatus(on ? tr("开机自启已开启", "Launch at startup enabled") : tr("开机自启已关闭", "Launch at startup disabled"));
    } catch (e) {
      setAutostart(!on);
      showError(localizedError(e, "Could not update startup setting"));
    }
  };

  const flashStatus = (msg: string) => {
    window.clearTimeout(statusTimer);
    setStatusError(false);
    setStatus(msg);
    statusTimer = window.setTimeout(() => setStatus(""), 2400);
  };

  const showError = (msg: string) => {
    window.clearTimeout(statusTimer);
    setStatusError(true);
    setStatus(msg);
  };

  const patch = (p: Partial<SettingsData>) => {
    window.clearTimeout(statusTimer);
    setStatus("");
    setStatusError(false);
    setS((prev) => (prev ? { ...prev, ...p } : prev));
  };

  const patchDictionary = (p: Partial<DictionarySettings>) => {
    patch({ dictionary: { ...s()!.dictionary, ...p } });
  };

  const addExcludedApp = async () => {
    if (saving() || choosingFile()) return;
    setChoosingFile(true);
    try {
      const app = await invoke<ExcludedApp | null>("choose_excluded_app");
      if (!app) return;
      const apps = s()!.excluded_apps;
      if (!apps.some(item => item.id === app.id)) patch({ excluded_apps: [...apps, app] });
    } catch (error) {
      showError(localizedError(error, "Could not identify the selected application."));
    } finally {
      setChoosingFile(false);
    }
  };

  const chooseDictionaryFiles = async (kind: "mdx" | "mdd") => {
    if (saving() || choosingFile()) return;
    setChoosingFile(true);
    try {
      if (kind === "mdx") {
        const local = await invoke<LocalDictionary | null>("choose_local_dictionary");
        if (local) patchDictionary({ local, provider: "local" });
      } else {
        const local = s()?.dictionary.local;
        if (!local) return;
        const audio_files = await invoke<string[] | null>("choose_dictionary_audio");
        if (audio_files) patchDictionary({ local: { ...local, audio_files } });
      }
    } catch (error) {
      showError(localizedError(error, "Could not open the dictionary files"));
    } finally {
      setChoosingFile(false);
    }
  };

  const patchLanguageRouting = (p: Partial<LanguageRoutingSettings>) => {
    patch({ language_routing: { ...s()!.language_routing, ...p } });
  };

  const setRoutingLanguage = (
    field: "primary" | "secondary" | "source" | "target",
    value: TranslationLanguage,
  ) => {
    const routing = s()!.language_routing;
    const paired = field === "primary" ? "secondary"
      : field === "secondary" ? "primary"
        : field === "source" ? "target" : "source";
    const next: LanguageRoutingSettings = { ...routing, [field]: value };
    if (next[paired] === value) next[paired] = routing[field];
    patch({ language_routing: next });
  };

  const engineDetails = (id: string) => {
    const profile = models().find((item) => item.id === id);
    return profile
      ? { label: modelLabel(profile), desc: modelDescription(profile) }
      : engineMeta(id);
  };

  const openModel = (model?: AiModel) => {
    if (saving()) return;
    finishEngineMotion();
    setModelNotice("");
    setModelEditor({ model: model ?? newModel(), existing: Boolean(model) });
  };

  const updateModel = async (edit: AiModelEdit) => {
    const id = edit.action === "save" ? edit.model.id : edit.id;
    const wasConfigured = models().some((model) => model.id === id);
    const update = await invoke<AiModelUpdate>("update_ai_model", { edit });
    const enabledOnAdd = !wasConfigured && edit.action === "save" && update.engines.includes(id);
    batch(() => {
      setModels(update.models);
      setSaved((prev) => prev && { ...prev, engines: update.engines });
      // Apply just this engine's membership change to the draft. Unrelated
      // switches, order changes and result layout still need the global save.
      setS((prev) => {
        if (!prev) return prev;
        if (edit.action === "remove") return { ...prev, engines: prev.engines.filter((engine) => engine !== id) };
        if (enabledOnAdd && !prev.engines.includes(id)) return { ...prev, engines: [...prev.engines, id] };
        return prev;
      });
    });
    setModelNotice(edit.action === "remove"
      ? tr("引擎已删除", "Engine deleted")
      : enabledOnAdd ? tr("引擎已添加并启用", "Engine added and enabled") : tr("引擎已保存", "Engine saved"));
  };

  const AiModelActions = (props: { model: AiModel }) => {
    const lastEngine = () => [s()?.engines, saved()?.engines].some((engines) =>
      engines?.length === 1 && engines[0] === props.model.id,
    );
    return (
      <div class="engine-tools" role="group" aria-label={tr("引擎操作", "Engine actions")}>
        <button type="button" class="icon-btn"
          aria-label={`${tr("编辑引擎", "Edit engine")}: ${modelLabel(props.model)}`}
          title={tr("编辑引擎", "Edit engine")} disabled={saving()} onClick={() => openModel(props.model)}>
          <Icon name="edit" size={15} />
        </button>
        <button type="button" class="icon-btn delete-model"
          aria-label={`${tr("删除引擎", "Delete engine")}: ${modelLabel(props.model)}`}
          title={lastEngine() ? tr("至少保留一个翻译引擎", "Keep at least one translation engine") : tr("删除引擎", "Delete engine")}
          disabled={saving() || lastEngine()} onClick={() => { finishEngineMotion(); setModelNotice(""); setModelToDelete(props.model); }}>
          <Icon name="trash" size={15} />
        </button>
      </div>
    );
  };

  /** 引擎上移/下移（dir = -1/+1） */
  const moveEngine = (index: number, dir: -1 | 1) => {
    const list = [...s()!.engines];
    const j = index + dir;
    if (j < 0 || j >= list.length) return;
    [list[index], list[j]] = [list[j], list[index]];
    patch({ engines: list });
  };

  function finishEngineMotion() {
    window.clearTimeout(engineLayoutTimer);
    if (!engineLayout()) return;
    const focused = document.activeElement;
    const id = focused instanceof HTMLElement ? focused.dataset.engineControl : undefined;
    setEngineLayout(undefined);
    if (id && focused && !focused.isConnected) {
      document.querySelector<HTMLElement>(`[data-engine-control="${CSS.escape(id)}"]`)?.focus({ preventScroll: true });
    }
  }

  /** 意图立即写入草稿；只延后列表换位，避免滑块在过渡中被移除。 */
  const toggleEngine = (id: string, on: boolean, animate = false) => {
    const cur = s()!;
    if (on === cur.engines.includes(id) || (!on && cur.engines.length <= 1)) return;
    const engines = on ? [...cur.engines, id] : cur.engines.filter((e) => e !== id);
    if (!animate) {
      patch({ engines });
      return;
    }
    window.clearTimeout(engineLayoutTimer);
    batch(() => {
      setEngineLayout((layout) => layout ?? cur.engines);
      patch({ engines });
    });
    engineLayoutTimer = window.setTimeout(finishEngineMotion, SWITCH_SLIDE_MS + 24);
  };

  const save = async () => {
    const cur = s();
    if (!cur || saving() || choosingFile()) return;
    if (cur.dictionary.enabled && cur.dictionary.provider === "local" && !cur.dictionary.local) {
      showError(tr("请先选择 MDX 词库", "Choose an MDX dictionary first"));
      return;
    }
    if (!cur.hotkey.trim()) {
      showError(tr("热键不能为空", "The shortcut cannot be empty"));
      return;
    }
    if (cur.proxy.mode === "manual") {
      const proxy = cur.proxy.url.trim();
      if (!proxy) {
        showError(tr("代理地址不能为空（或改用其他模式）", "Enter a proxy address or choose another mode"));
        return;
      }
      try {
        const url = new URL(proxy);
        if (!/^https?:\/\/[^/]/i.test(proxy) || /[\\?#\s]/.test(proxy) || !url.hostname || url.port === "0" || url.pathname !== "/")
          throw new Error();
      } catch {
        showError(tr("手动代理地址无效，请填写完整的 HTTP 或 HTTPS 地址", "Enter a valid HTTP or HTTPS proxy address."));
        return;
      }
    }
    try {
      setSaving(true);
      setStatus("");
      setStatusError(false);
      await invoke("save_settings", { settings: cur });
      setSaved(cur);
      setSavedGpu(cur.gpu_acceleration);
      flashStatus(restartRequired()
        ? tr("已保存，重启后切换渲染模式", "Saved. Restart TYL to change rendering mode")
        : tr("设置已保存", "Settings saved"));
      await refreshMacCaptureStatus();
    } catch (e) {
      showError(localizedError(e, "Could not save settings"));
    } finally {
      setSaving(false);
    }
  };

  /** 热键录制：捕获下一组按键组合。 */
  const startRecord = () => {
    removeRecording?.();
    setRecording(true);
    const onKey = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();
      const physicalKey = isMac ? /^(?:Key|Digit)([A-Z0-9])$/.exec(e.code)?.[1] : undefined;
      const k = physicalKey ?? e.key;
      if (k === "Escape") {
        cancelRecord();
        return;
      }
      if (["Control", "Alt", "Shift", "Meta"].includes(k)) return;
      const mods: string[] = [];
      if (e.ctrlKey) mods.push("ctrl");
      if (e.altKey) mods.push("alt");
      if (e.shiftKey) mods.push("shift");
      if (e.metaKey) mods.push("meta");
      const key = /^[a-z0-9]$/i.test(k) ? k.toLowerCase() : k;
      if (/^[a-z0-9]$/.test(key) || /^F\d{1,2}$/.test(key)) {
        if (mods.length === 0 && /^[a-z]$/.test(key)) {
          showError(isMac
            ? tr("请加至少一个修饰键", "Add at least one modifier")
            : tr("请加至少一个修饰键（Ctrl/Alt/Shift）", "Add at least one modifier (Ctrl/Alt/Shift)"));
          return;
        }
        patch({ hotkey: [...mods, key].join("+") });
      } else {
        showError(`${tr("不支持的键", "Unsupported key")}: ${k}`);
      }
      setRecording(false);
      window.removeEventListener("keydown", onKey, true);
    };
    window.addEventListener("keydown", onKey, true);
    removeRecording = () => window.removeEventListener("keydown", onKey, true);
  };

  const cancelRecord = () => {
    setRecording(false);
    removeRecording?.();
  };

  const switchTab = (next: Tab) => {
    const current = tab();
    if (next === current) return;
    if (contentScroll) scrollOffsets[current] = contentScroll.scrollTop;
    finishEngineMotion();
    setTab(next);
    window.cancelAnimationFrame(restoreScrollFrame);
    restoreScrollFrame = window.requestAnimationFrame(() => {
      if (contentScroll) contentScroll.scrollTop = scrollOffsets[next];
    });
  };

  const tabs = (): { id: Tab; label: string; icon: IconName }[] => [
    { id: "general", label: tr("通用", "General"), icon: "settings" },
    { id: "capture", label: tr("取词", "Capture"), icon: "keyboard" },
    { id: "translate", label: tr("翻译", "Translation"), icon: "translate" },
    { id: "network", label: tr("网络", "Network"), icon: "network" },
    { id: "about", label: tr("关于", "About"), icon: "info" },
  ];

  const openProjectPage = (page: ProjectPage) => {
    void invoke("open_project_page", { page }).catch((error) =>
      showError(localizedError(error, "Could not open the project page")),
    );
  };

  return (
    <>
      <div class="window-chrome">
        <button
          class="window-close"
          aria-label={tr("关闭设置", "Close settings")}
          title={tr("关闭设置", "Close settings")}
          onClick={() =>
            void getCurrentWindow()
              .close()
              .catch((e) => showError(localizedError(e, "Could not close the settings window")))
          }
        >
          <Icon name="close" size={16} />
        </button>
      </div>
      <Show
        when={s()}
        fallback={<div class="loading">{status() || tr("正在加载设置…", "Loading settings…")}</div>}
      >
        {(cur) => (
          <div class="settings">
            {/* 侧边导航 */}
            <nav class="nav" onPointerDown={beginWindowDrag}>
              <div class="nav-brand" title={tr("拖动此处移动窗口", "Drag here to move the window")}>
                <Logo class="nav-logo" label={tr("TYL 标志", "TYL logo")} />
                <div class="nav-brand-copy">
                  <div class="nav-title">TYL</div>
                  <div class="nav-sub">{tr("划词翻译", "Selection Translator")}</div>
                </div>
              </div>
              <div class="nav-items">
                <For each={tabs()}>
                  {(t) => (
                    <button
                      type="button"
                      classList={{ active: tab() === t.id }}
                      aria-current={tab() === t.id ? "page" : undefined}
                      onClick={() => {
                        cancelRecord();
                        switchTab(t.id);
                      }}
                    >
                      <Icon name={t.icon} size={17} />
                      {t.label}
                    </button>
                  )}
                </For>
              </div>
              <div class="nav-footer">
                <span>{tr("阅读，不止一种语言", "Read beyond one language")}</span>
                <small>TYL{appVersion() ? ` · ${appVersion()}` : ""}</small>
              </div>
            </nav>

            {/* 内容区 */}
            <div class="content">
              <header
                class="page-header"
                onPointerDown={beginWindowDrag}
              >
                <div class="page-head" title={tr("拖动此处移动窗口", "Drag here to move the window")}>
                  <div class="page-eyebrow">{pageMeta(tab()).eyebrow}</div>
                  <h1>{pageMeta(tab()).title}</h1>
                  <p>{pageMeta(tab()).desc}</p>
                </div>
                <Show when={tab() !== "about" || dirty() || saving()}>
                <div class="page-actions">
                  <div
                    class="status"
                    role="status"
                    data-state={statusError() ? "error" : dirty() ? "dirty" : "saved"}
                  >
                    <Show when={!dirty() && !statusError() && !saving()}>
                      <Icon name="check" size={14} />
                    </Show>
                    <span>{saving()
                      ? tr("正在保存…", "Saving…")
                      : statusError()
                        ? tr("需要检查", "Needs attention")
                        : status() || (dirty() ? tr("未保存", "Unsaved") : tr("已保存", "Saved"))}</span>
                  </div>
                  <button
                    class="primary"
                    disabled={!dirty() || saving() || choosingFile()}
                    onClick={() => void save()}
                  >
                    {saving() ? tr("正在保存…", "Saving…") : tr("保存更改", "Save changes")}
                  </button>
                </div>
                </Show>
              </header>
              <Show when={statusError()}>
                <div class="settings-message" role="alert">{status()}</div>
              </Show>
              <Show when={tab() === "capture" && macCaptureStatus()?.accessibility === false}>
                <div class="settings-message capture-permission" role="status">
                  <MacAccessibilityHelp onError={showError} onRecheck={refreshMacCaptureStatus} />
                </div>
              </Show>
              <Show when={tab() !== "about" && restartRequired()}>
                <div class="restart-notice" role="status">
                  <strong>{tr("渲染模式将在重启后生效", "Rendering changes take effect after restart")}</strong>
                  <span>{tr("请从托盘退出 TYL 后重新打开。仅关闭设置窗口不会重启应用。", "Quit TYL from the tray, then open it again. Closing Settings alone does not restart the app.")}</span>
                </div>
              </Show>
              <div class="content-scroll" ref={contentScroll}>
                <Show when={tab() === "general"}>
                  <section class="group">
                    <div class="group-title">{tr("外观", "Appearance")}</div>
                    <div class="row">
                      <div class="row-text">
                        <label class="label" for="ui-language">{tr("界面语言", "Language")}</label>
                        <div class="hint">{tr("默认跟随系统，也可固定为指定语言", "Follow the system by default, or choose a language")}</div>
                      </div>
                      <div class="select-wrap language-select-wrap">
                        <select
                          id="ui-language"
                          class="input language-select"
                          value={cur().language ?? "system"}
                          onChange={(event) => patch({ language: event.currentTarget.value as LanguagePreference })}
                        >
                          <option value="system">{tr("跟随系统", "System default")}</option>
                          <option value="zh-CN">简体中文</option>
                          <option value="en-US">English</option>
                        </select>
                        <span class="select-chevron"><Icon name="down" size={15} /></span>
                      </div>
                    </div>
                    <div class="row theme-row">
                      <div class="row-text">
                        <div class="label">{tr("界面主题", "Theme")}</div>
                        <div class="hint">{tr("弹窗与设置窗口使用相同的配色", "Use the same theme for the popup and Settings")}</div>
                      </div>
                      <div class="theme-options">
                        <For
                          each={
                            [
                              {
                                id: "system",
                                label: tr("跟随系统", "System"),
                                icon: "monitor",
                              },
                              { id: "light", label: tr("浅色", "Light"), icon: "sun" },
                              { id: "dark", label: tr("深色", "Dark"), icon: "moon" },
                            ] as const
                          }
                        >
                          {(option) => (
                            <button
                              classList={{ active: cur().theme === option.id }}
                              aria-pressed={cur().theme === option.id}
                              onClick={() => patch({ theme: option.id })}
                            >
                              <Icon name={option.icon} size={16} />
                              {option.label}
                              <Show when={cur().theme === option.id}>
                                <Icon name="check" size={13} />
                              </Show>
                            </button>
                          )}
                        </For>
                      </div>
                    </div>
                    <div class="row palette-row">
                      <div class="row-text">
                        <div class="label">{tr("主题色", "Accent color")}</div>
                        <div class="hint">{tr("用于强调色、选中状态与操作反馈", "Used for highlights, selections, and feedback")}</div>
                      </div>
                      <div class="palette-options" aria-label={tr("主题色", "Accent color")}>
                        <For each={palettes()}>
                          {(option) => (
                            <button
                              classList={{
                                active: cur().color_scheme === option.id,
                              }}
                              data-palette={option.id}
                              aria-label={option.label}
                              aria-pressed={cur().color_scheme === option.id}
                              title={option.label}
                              onClick={() => patch({ color_scheme: option.id })}
                            >
                              <span />
                            </button>
                          )}
                        </For>
                      </div>
                    </div>
                  </section>
                </Show>

                <Show when={tab() === "capture"}>
                  <section class="group">
                    <div class="group-title">{tr("翻译触发方式", "Translation trigger")}</div>
                    <div class="seg" role="radiogroup" aria-label={tr("翻译触发方式", "Translation trigger")}>
                      <For each={["hotkey", "automatic"] as const}>{mode =>
                        <button type="button" role="radio" aria-checked={cur().trigger_mode === mode}
                          classList={{ active: cur().trigger_mode === mode }}
                          onClick={() => {
                            cancelRecord();
                            patch({ trigger_mode: mode });
                          }}>
                          {mode === "hotkey" ? tr("快捷键翻译", "Keyboard shortcut") : tr("划词自动翻译", "Automatic selection")}
                        </button>
                      }</For>
                    </div>
                    <Show when={cur().trigger_mode === "hotkey"} fallback={
                      <p class="hint">{tr("双击或拖选文字，松手后自动显示结果。选中文字会发送给当前配置的词典或翻译服务。", "Double-click or drag to select text. Your configured dictionary or translation service receives the selection on release.")}</p>
                    }>
                      <div class="row">
                        <div class="row-text">
                          <div class="label">{tr("触发组合键", "Keyboard shortcut")}</div>
                          <div class="hint">{tr("保存后立即生效", "Takes effect when saved")}</div>
                        </div>
                        <button
                          class={`hotkey-btn ${recording() ? "recording" : ""}`}
                          onClick={() =>
                            recording() ? cancelRecord() : startRecord()
                          }
                        >
                          {recording()
                            ? tr("按下组合键…（Esc 取消）", "Press a key combination… (Esc to cancel)")
                            : formatHotkey(cur().hotkey) || tr("未设置", "Not set")}
                        </button>
                      </div>
                      <p class="hint">
                        {isMac
                          ? tr("默认热键为 Option+T。", "The default shortcut is Option+T.")
                          : tr("建议 Alt/Shift 系组合，避免与常用软件冲突。", "Alt or Shift combinations are less likely to conflict with other apps.")}
                      </p>
                      <Show when={macCaptureStatus()?.registered === false}>
                        <p class="hint warn" role="status">{tr("快捷键注册失败，请选择另一个组合并保存。", "The shortcut could not be registered. Choose another combination and save.")}</p>
                      </Show>
                    </Show>
                  </section>

                  <Show when={cur().trigger_mode === "automatic"}>
                    <section class="group excluded-apps">
                      <div class="row">
                        <div class="row-text">
                          <div class="label">{tr("忽略以下应用", "Excluded applications")}</div>
                          <p class="hint">{tr("在这些应用中划词时不读取选区，也不弹窗。", "Skip selection capture and popups in these apps.")}</p>
                        </div>
                        <button class="test-connection" type="button" disabled={saving() || choosingFile()} onClick={addExcludedApp}>
                          {tr("添加应用", "Add application")}
                        </button>
                      </div>
                      <For each={cur().excluded_apps}>{app =>
                        <div class="row">
                          <div class="row-text">
                            <span class="label">{app.name}</span>
                            <span class="hint">{isMac ? app.id : app.name + ".exe"}</span>
                          </div>
                          <button type="button" class="test-connection" aria-label={tr("移除 ", "Remove ") + app.name}
                            onClick={() => patch({ excluded_apps: cur().excluded_apps.filter(item => item.id !== app.id) })}>
                            {tr("移除", "Remove")}
                          </button>
                        </div>
                      }</For>
                    </section>
                  </Show>

                  <section class="group">
                    <div class="group-title">{tr("选区", "Selection")}</div>
                    <div class="row">
                      <div class="row-text">
                        <div class="label">{tr("显示选中原文", "Show selected text")}</div>
                        <div class="hint">{tr("默认关闭，为译文保留更多阅读空间", "Off by default to leave more room for translations")}</div>
                      </div>
                      <Switch
                        checked={cur().show_source}
                        label={tr("显示选中原文", "Show selected text")}
                        onChange={(checked) => patch({ show_source: checked })}
                      />
                    </div>
                    <Show when={!isMac || macCaptureStatus()?.accessibility}>
                      <p class="hint capture-hint">
                        {isMac
                          ? tr("已允许 TYL 通过辅助功能读取选区。", "TYL can read the selection using Accessibility.")
                          : tr("优先直接读取选区，必要时临时使用剪贴板并还原。终端仅直接读取，不模拟 Ctrl+C，避免中断正在运行的命令。", "TYL reads the selection directly when possible. If needed, it temporarily uses and restores the clipboard. In terminals, it never simulates Ctrl+C, so running commands stay safe.")}
                      </p>
                    </Show>
                  </section>

                </Show>

                <Show when={tab() === "general"}>
                  <section class="group">
                    <div class="group-title">{tr("系统", "System")}</div>
                    <Show when={isMac}>
                      <div class="row">
                        <div class="row-text">
                          <div class="label">{tr("菜单栏图标", "Menu bar icon")}</div>
                          <div class="hint">{tr("如果看不到 TYL，请在系统设置中允许显示，或隐藏不常用的项目腾出空间。", "If TYL is missing, allow it in System Settings or free up space by hiding unused items.")}</div>
                        </div>
                        <button class="test-connection" type="button" onClick={() => {
                          void invoke("open_menu_bar_settings").catch((error) =>
                            showError(localizedError(error, "Could not open Menu Bar settings")));
                        }}>
                          {tr("打开菜单栏设置", "Open Menu Bar Settings")}
                        </button>
                      </div>
                    </Show>
                    <Show when={!isMac}>
                      <div class="row">
                        <div class="row-text">
                          <div class="label">{tr("GPU 硬件加速", "GPU acceleration")}</div>
                          <div class="hint" id="gpu-hint">{tr("默认关闭以减少显存占用；开启可利用 GPU 渲染。保存后重启生效。", "Off by default to reduce video memory. Enable for GPU rendering; restart after saving.")}</div>
                          <Show when={gpuStatus()}>
                            <div class="hint gpu-current" id="gpu-current">
                              {tr("本次启动", "This session")}: {gpuStatus()!.software ? tr("软件渲染", "Software rendering") : tr("GPU 硬件加速", "GPU acceleration")}
                              {gpuStatus()!.external_override ? tr(" · 外部启动参数禁用了 GPU", " · GPU disabled by launch arguments") : ""}
                            </div>
                          </Show>
                        </div>
                        <Switch
                          checked={cur().gpu_acceleration ?? false}
                          label={tr("GPU 硬件加速", "GPU acceleration")}
                          description={gpuStatus() ? "gpu-hint gpu-current" : "gpu-hint"}
                          onChange={(checked) => patch({ gpu_acceleration: checked })}
                        />
                      </div>
                    </Show>
                    <div class="row">
                      <div class="row-text">
                        <div class="label">{tr("开机自启", "Launch at startup")}</div>
                        <div class="hint">{isMac
                          ? tr("登录 macOS 后自动驻留后台", "Run in the background after signing in to macOS")
                          : tr("登录 Windows 后自动驻留后台", "Run in the background after signing in to Windows")}</div>
                      </div>
                      <Switch
                        checked={autostart()}
                        label={tr("开机自启", "Launch at startup")}
                        onChange={(checked) => void toggleAutostart(checked)}
                      />
                    </div>
                    <div class="row">
                      <div class="row-text">
                        <label class="label" for="log-level">{tr("日志等级", "Log level")}</label>
                        <div class="hint">{tr("默认记录运行状态和异常，保存后立即生效", "Records runtime status and errors by default; applies immediately")}</div>
                      </div>
                      <div class="log-level-wrap">
                        <select id="log-level" class="input log-level" value={cur().log_level ?? "info"} onChange={(e) => patch({ log_level: e.currentTarget.value as SettingsData["log_level"] })}>
                          <option value="off">{tr("关闭", "Off")} · OFF</option>
                          <option value="error">{tr("错误", "Error")} · ERROR</option>
                          <option value="warn">{tr("警告", "Warning")} · WARN</option>
                          <option value="info">{tr("信息", "Info")} · INFO</option>
                          <option value="debug">{tr("调试", "Debug")} · DEBUG</option>
                          <option value="trace">{tr("跟踪", "Trace")} · TRACE</option>
                        </select>
                        <span class="log-level-chevron"><Icon name="down" size={15} /></span>
                      </div>
                    </div>
                    <p class="hint">{tr("日志写入程序目录的 tyl.log；目录不可写时使用系统临时目录。调试/跟踪用于排查问题，不记录密钥或选中文本。", "Logs are written to tyl.log beside the app, or to the system temporary folder if that location is read-only. Debug and Trace help diagnose issues; keys and selected text are never logged.")}</p>
                  </section>
                </Show>

                <Show when={tab() === "translate"}>
                  <section class="group language-routing-group">
                    <div class="group-title">{tr("翻译方向", "Translation direction")}</div>
                    <div class="seg routing-modes" role="radiogroup" aria-label={tr("翻译方向模式", "Translation direction mode")}>
                      {[
                        ["smart", tr("智能互译", "Smart")],
                        ["fixed_target", tr("固定目标", "Fixed target")],
                        ["fixed_pair", tr("固定语言对", "Fixed pair")],
                      ].map(([mode, label]) => (
                        <button
                          type="button"
                          role="radio"
                          aria-checked={cur().language_routing.mode === mode}
                          classList={{ active: cur().language_routing.mode === mode }}
                          onClick={() => patchLanguageRouting({ mode: mode as LanguageRoutingSettings["mode"] })}
                        >
                          {label}
                        </button>
                      ))}
                    </div>
                    <Show when={cur().language_routing.mode === "smart"}>
                      <p class="hint routing-hint">
                        {tr("主语言文本译为第二语言，其他语言统一译为主语言。默认即“中文 → 英文，其他 → 中文”。", "Primary-language text goes to the secondary language; every other language goes to the primary language.")}
                      </p>
                      <div class="language-pair">
                        <LanguageSelect id="routing-primary" label={tr("主语言", "Primary")} value={cur().language_routing.primary} onChange={(value) => setRoutingLanguage("primary", value)} />
                        <span class="language-pair-mark" aria-hidden="true">⇄</span>
                        <LanguageSelect id="routing-secondary" label={tr("第二语言", "Secondary")} value={cur().language_routing.secondary} onChange={(value) => setRoutingLanguage("secondary", value)} />
                      </div>
                    </Show>
                    <Show when={cur().language_routing.mode === "fixed_target"}>
                      <p class="hint routing-hint">{tr("自动识别原文语言，并始终翻译为指定语言。", "Detect the source automatically and always translate to the selected language.")}</p>
                      <div class="language-pair">
                        <div class="routing-auto-language">
                          <span>{tr("源语言", "Source")}</span>
                          <strong>{languageLabel("auto")}</strong>
                        </div>
                        <span class="language-pair-mark" aria-hidden="true">→</span>
                        <LanguageSelect id="routing-target" label={tr("目标语言", "Target")} value={cur().language_routing.target} onChange={(value) => setRoutingLanguage("target", value)} />
                      </div>
                    </Show>
                    <Show when={cur().language_routing.mode === "fixed_pair"}>
                      <p class="hint routing-hint">{tr("原文和译文语言均固定，适合稳定的双语工作流。", "Fix both languages for a predictable bilingual workflow.")}</p>
                      <div class="language-pair">
                        <LanguageSelect id="routing-source" label={tr("源语言", "Source")} value={cur().language_routing.source} onChange={(value) => setRoutingLanguage("source", value)} />
                        <span class="language-pair-mark" aria-hidden="true">→</span>
                        <LanguageSelect id="routing-pair-target" label={tr("目标语言", "Target")} value={cur().language_routing.target} onChange={(value) => setRoutingLanguage("target", value)} />
                      </div>
                    </Show>
                  </section>

                  <section class="group display-group">
                    <div class="group-title">{tr("结果呈现", "Result layout")}</div>
                    <div class="display-options">
                      <button
                        type="button"
                        class="display-option"
                        classList={{ active: cur().result_display === "tabs" }}
                        aria-pressed={cur().result_display === "tabs"}
                        onClick={() => patch({ result_display: "tabs" })}
                      >
                        <span
                          class="mode-preview preview-tabs"
                          aria-hidden="true"
                        >
                          <i />
                          <i />
                          <i />
                          <b />
                          <b />
                        </span>
                        <span class="mode-copy">
                          <strong>{tr("横向标签", "Horizontal tabs")}</strong>
                          <small>{tr("每次显示一个译文，通过标签切换", "Switch between engines, one result at a time")}</small>
                        </span>
                        <span class="mode-check" aria-hidden="true">✓</span>
                      </button>
                      <button
                        type="button"
                        class="display-option"
                        classList={{
                          active: cur().result_display === "stacked",
                        }}
                        aria-pressed={cur().result_display === "stacked"}
                        onClick={() => patch({ result_display: "stacked" })}
                      >
                        <span
                          class="mode-preview preview-stacked"
                          aria-hidden="true"
                        >
                          <i />
                          <i />
                          <i />
                        </span>
                        <span class="mode-copy">
                          <strong>{tr("纵向列表", "Vertical list")}</strong>
                          <small>{tr("引擎从上到下排列，结果可折叠", "Stack engines with collapsible results")}</small>
                        </span>
                        <span class="mode-check" aria-hidden="true">✓</span>
                      </button>
                    </div>
                    <div class="display-policy">
                      <Show when={cur().result_display === "tabs"} fallback={
                        <div class="row display-policy-row">
                          <div class="row-text">
                            <div class="label" id="stack-request-label">{tr("请求方式", "Request strategy")}</div>
                            <div class="hint" id="stack-request-hint">
                              {cur().stacked_request === "on_demand"
                                ? tr("先请求首选引擎；展开其他引擎时再请求，已加载的译文会保留。", "Start with the first engine. Open others to translate; previously loaded results are kept.")
                                : tr("打开弹窗时并行请求并展开所有引擎，方便对照译文。", "Request and expand every engine at once to compare translations.")}
                            </div>
                          </div>
                          <div class="seg stack-request-options" role="group" aria-labelledby="stack-request-label" aria-describedby="stack-request-hint">
                            <button type="button" classList={{ active: cur().stacked_request !== "on_demand" }}
                              aria-pressed={cur().stacked_request !== "on_demand"} onClick={() => patch({ stacked_request: "parallel" })}>
                              {tr("并行请求", "In parallel")}
                            </button>
                            <button type="button" classList={{ active: cur().stacked_request === "on_demand" }}
                              aria-pressed={cur().stacked_request === "on_demand"} onClick={() => patch({ stacked_request: "on_demand" })}>
                              {tr("按需请求", "On demand")}
                            </button>
                          </div>
                        </div>
                      }>
                        <div class="row">
                          <div class="row-text">
                            <div class="label">{tr("记住上次引擎", "Remember last engine")}</div>
                            <div class="hint" id="remember-engine-hint">
                              {tr("本次运行中，下次打开先显示上次查看的引擎；单词查询仍优先显示词典。", "Until you quit TYL, open at the last viewed engine. Word lookup still opens the dictionary first.")}
                            </div>
                          </div>
                          <Switch checked={cur().remember_last_engine} label={tr("记住上次引擎", "Remember last engine")}
                            description="remember-engine-hint" onChange={(checked) => patch({ remember_last_engine: checked })} />
                        </div>
                      </Show>
                    </div>
                  </section>

                  <section class="group engine-group" aria-labelledby="translation-engines-title">
                    <header class="engine-heading">
                      <div class="engine-heading-copy">
                        <h2 id="translation-engines-title">{tr("翻译引擎", "Translation engines")}</h2>
                        <p class="hint">
                          {cur().result_display === "tabs"
                            ? cur().remember_last_engine
                              ? tr("先用上次查看的引擎，不可用时从首选引擎开始。", "Start with the last viewed engine, or the first if it is no longer enabled.")
                              : tr("首选引擎立即翻译，其余按需加载。", "The first engine starts immediately; others load on demand.")
                            : cur().stacked_request === "on_demand"
                              ? tr("默认展开首选引擎，其余按需加载。", "The first engine starts expanded; others load on demand.")
                              : tr("已启用的引擎并行翻译，按列表顺序展示。", "Enabled engines translate in parallel and appear in list order.")}
                        </p>
                      </div>
                      <AddAiEngineButton ref={(element) => { addModelButton = element; }}
                        label={tr("添加引擎", "Add engine")}
                        disabled={saving()} onClick={() => openModel()} />
                    </header>
                    <Show when={modelNotice()}><p class="model-notice" role="status"><Icon name="check" size={14} />{modelNotice()}</p></Show>

                    {/* 已启用（有序） */}
                    <div class="engine-list">
                      <For each={displayedEngines()}>
                        {(id, i) => (
                          <div class="engine-item">
                            <span class="engine-order">
                              {String(i() + 1).padStart(2, "0")}
                            </span>
                            <div class="row-text">
                              <div class="label engine-label">
                                <span>{engineDetails(id).label}</span>
                                <Show when={models().find((model) => model.id === id)}>{(profile) =>
                                  <span class="engine-ai-tag">{isOpenAi(profile()) ? "AI" : "API"}</span>
                                }</Show>
                                <Show when={i() === 0}>
                                  <span class="preferred-badge">
                                    {cur().result_display === "stacked" && cur().stacked_request !== "on_demand"
                                      ? tr("优先展示", "Shown first")
                                      : tr("首选引擎", "Primary")}
                                  </span>
                                </Show>
                              </div>
                              <div class="hint">
                                {engineDetails(id).desc}
                              </div>
                            </div>
                            <div class="engine-ops">
                              <Show when={models().find((model) => model.id === id)}>{(model) => <AiModelActions model={model()} />}</Show>
                              <div class="engine-order-tools" role="group" aria-label={tr("引擎排序", "Engine order")}>
                              <button
                                type="button"
                                class="icon-btn"
                                title={tr("上移", "Move up")}
                                disabled={!!engineLayout() || i() === 0}
                                onClick={() => moveEngine(i(), -1)}
                              >
                                <Icon name="up" size={15} />
                              </button>
                              <button
                                type="button"
                                class="icon-btn"
                                title={tr("下移", "Move down")}
                                disabled={!!engineLayout() || i() === displayedEngines().length - 1}
                                onClick={() => moveEngine(i(), 1)}
                              >
                                <Icon name="down" size={15} />
                              </button>
                              </div>
                              <Switch
                                engineId={id}
                                checked={cur().engines.includes(id)}
                                disabled={cur().engines.includes(id) && cur().engines.length <= 1}
                                label={`${tr("启用", "Enable")}: ${engineDetails(id).label}`}
                                title={cur().engines.length <= 1 && cur().engines.includes(id)
                                  ? tr("至少保留一个翻译引擎", "Keep at least one translation engine") : undefined}
                                onChange={(checked) => toggleEngine(id, checked, true)}
                              />
                            </div>
                          </div>
                        )}
                      </For>
                    </div>

                    {/* 未启用：一行小开关追加 */}
                    <div class="engine-add">
                      <For
                        each={ALL_ENGINE_IDS.filter(
                          (id) => !displayedEngines().includes(id),
                        )}
                      >
                        {(id) => (
                          <button
                            class="chip"
                            data-engine-control={id}
                            onClick={() => toggleEngine(id, true)}
                          >
                            + {engineDetails(id).label}
                          </button>
                        )}
                      </For>
                    </div>
                    <Show when={models().some((model) => !displayedEngines().includes(model.id))}>
                      <div class="disabled-model-label">{tr("未启用的自备密钥引擎", "Disabled custom engines")}</div>
                      <div class="engine-list disabled-models">
                        <For each={models().filter((model) => !displayedEngines().includes(model.id))}>
                          {(model) => (
                            <div class="engine-item">
                              <span class="engine-order ai-mark"><Icon name="ai" size={14} /></span>
                              <div class="row-text">
                                <div class="label">{modelLabel(model)}</div>
                                <div class="hint">{modelReady(model) ? engineDetails(model.id).desc : tr("连接信息未填完整", "Connection fields are incomplete")}</div>
                              </div>
                              <div class="engine-ops">
                                <AiModelActions model={model} />
                                <Switch engineId={model.id} checked={cur().engines.includes(model.id)}
                                  disabled={!modelReady(model) || (cur().engines.includes(model.id) && cur().engines.length <= 1)}
                                  label={`${tr("启用", "Enable")}: ${modelLabel(model)}`}
                                  onChange={(checked) => toggleEngine(model.id, checked, true)} />
                              </div>
                            </div>
                          )}
                        </For>
                      </div>
                    </Show>
                    <Show when={cur().result_display === "stacked" && cur().stacked_request !== "on_demand" && cur().engines.some((id) => models().some((model) => model.id === id))}>
                      <p class="hint engine-cost-note">{tr("并行请求会向每个已启用的引擎发送原文，可能分别计费。", "Parallel requests send the source text to each enabled engine, which may be billed separately.")}</p>
                    </Show>
                  </section>

                  <section class="group dictionary-group">
                    <div class="group-title">{tr("词典服务", "Dictionary")}</div>
                    <div class="row">
                      <div class="row-text">
                        <div class="label">{tr("单词词典卡片", "Word dictionary card")}</div>
                        <div class="hint">{tr("选中英文单词时显示音标、词性与释义", "Show pronunciation, part of speech, and definitions for English words")}</div>
                      </div>
                      <Switch
                        label={tr("单词词典卡片", "Word dictionary card")}
                        checked={cur().dictionary.enabled}
                        onChange={(checked) => patchDictionary({ enabled: checked })}
                      />
                    </div>
                    <div class="row dictionary-provider-row" classList={{ disabled: !cur().dictionary.enabled }}>
                      <div class="row-text">
                        <label class="label" for="dictionary-provider">{tr("词典数据源", "Dictionary provider")}</label>
                        <div class="hint">
                          {cur().dictionary.provider === "auto"
                            ? tr("自动按有道 → 金山 → 必应的顺序降级", "Automatically try Youdao → Kingsoft → Bing")
                            : cur().dictionary.provider === "local"
                              ? tr("英文单词本地查询。查看引擎译文时会联网。", "English word lookup runs locally. Engine translations use the network.")
                              : tr("固定使用所选词典，失败时不切换数据源", "Use only the selected dictionary with no fallback")}
                        </div>
                      </div>
                      <div class="select-wrap dictionary-select-wrap">
                        <select
                          id="dictionary-provider"
                          class="input dictionary-select"
                          value={cur().dictionary.provider}
                          disabled={!cur().dictionary.enabled}
                          onChange={(e) => patchDictionary({ provider: e.currentTarget.value as DictionarySettings["provider"] })}
                        >
                          <option value="auto">{tr("自动推荐", "Automatic")}</option>
                          <option value="youdao">{tr("有道词典", "Youdao Dictionary")}</option>
                          <option value="iciba">{tr("金山词典", "Kingsoft Dictionary")}</option>
                          <option value="bing">{tr("必应词典", "Bing Dictionary")}</option>
                          <Show when={isMac || isWindows}>
                            <option value="local">{tr("本地 MDX", "Local MDX")}</option>
                          </Show>
                        </select>
                        <span class="select-chevron"><Icon name="down" size={15} /></span>
                      </div>
                    </div>
                    <Show when={cur().dictionary.provider === "local" && cur().dictionary.enabled}>
                      <div class="row">
                        <div class="row-text">
                          <div class="label" title={cur().dictionary.local?.path}>
                            {cur().dictionary.local?.title ?? tr("尚未选择词库", "No dictionary selected")}
                          </div>
                          <div class="hint">
                            {tr("TYL 读取原文件。更改文件位置后，请重新选择。", "TYL reads the original file. Select it again if you move it.")}
                          </div>
                        </div>
                        <button class="test-connection" type="button" disabled={saving() || choosingFile()}
                          onClick={() => void chooseDictionaryFiles("mdx")}>
                          {tr("选择 MDX", "Choose MDX")}
                        </button>
                      </div>
                      <Show when={cur().dictionary.local} keyed>
                        {(local) => (
                          <div class="row">
                            <div class="row-text">
                              <div class="label">{tr("词典发音包（可选）", "Pronunciation files (optional)")}</div>
                              <div class="hint" title={local.audio_files.join("\n")}>
                                {local.audio_files.length
                                  ? tr(`已关联 ${local.audio_files.length} 个 MDD 文件`, `${local.audio_files.length} MDD file(s) linked`)
                                  : tr("可选择配套 MDD 文件", "Choose companion MDD files")}
                              </div>
                            </div>
                            <div class="dictionary-file-actions">
                              <button class="test-connection" type="button" disabled={saving() || choosingFile()}
                                onClick={() => void chooseDictionaryFiles("mdd")}>
                                {tr("选择 MDD", "Choose MDD")}
                              </button>
                              <Show when={local.audio_files.length > 0}>
                                <button class="test-connection" type="button" disabled={saving() || choosingFile()}
                                  onClick={() => patchDictionary({ local: { ...local, audio_files: [] } })}>
                                  {tr("清除关联", "Unlink")}
                                </button>
                              </Show>
                            </div>
                          </div>
                        )}
                      </Show>
                    </Show>
                  </section>
                </Show>

                <Show when={tab() === "network"}>
                  <section class="group">
                    <div class="group-title">{tr("网络代理", "Network proxy")}</div>
                    <div class="seg" role="group" aria-label={tr("代理模式", "Proxy mode")}>
                      {[
                        ["off", tr("直连", "Direct")],
                        ["system", tr("自动", "Automatic")],
                        ["manual", tr("手动", "Manual")],
                      ].map(([v, label]) => (
                        <button
                          type="button"
                          classList={{ active: cur().proxy.mode === v }}
                          aria-pressed={cur().proxy.mode === v}
                          onClick={() =>
                            patch({ proxy: { ...cur().proxy, mode: v } })
                          }
                        >
                          {label}
                        </button>
                      ))}
                    </div>
                    <Show when={cur().proxy.mode === "manual"}>
                      <input
                        class="input"
                        type="text"
                        placeholder="http://127.0.0.1:7890"
                        value={cur().proxy.url}
                        onInput={(e) =>
                          patch({
                            proxy: {
                              ...cur().proxy,
                              url: e.currentTarget.value,
                            },
                          })
                        }
                      />
                      <p class="hint">{tr("为翻译与词典请求指定 HTTP 或 HTTPS 代理。不支持 SOCKS5。", "Set an HTTP or HTTPS proxy for translation and dictionary requests. SOCKS5 is not supported.")}</p>
                    </Show>
                    <Show when={cur().proxy.mode === "off"}>
                      <p class="hint">{tr("TYL 的网络请求不使用代理。", "TYL sends requests without a proxy.")}</p>
                    </Show>
                    <Show when={cur().proxy.mode === "system"}>
                      <p class="hint">
                        {isWindows
                          ? tr("使用 Windows 当前用户的系统手动代理，未设置则直连。", "Use the current Windows user's system proxy, if manually configured. Otherwise, connect directly.")
                          : isMac
                            ? tr("使用 macOS 网络设置中的手动 HTTP/HTTPS 代理；未配置代理的协议直连。", "Use the manual HTTP/HTTPS proxies from macOS Network settings. Connect directly for protocols without a proxy.")
                            : tr("当前平台未接入系统代理，自动模式下直连。", "System proxy settings are not supported on this platform. Automatic mode connects directly.")}
                        {(isWindows || isMac) && ` ${tr("不使用 PAC、自动发现或系统排除列表。", "PAC, auto-discovery, and system bypass rules are not used.")}`}
                      </p>
                    </Show>
                  </section>
                </Show>

                <Show when={tab() === "about"}>
                  <section class="group about-identity" aria-labelledby="about-title">
                    <div class="about-brand">
                      <Logo class="about-logo" />
                      <div>
                        <h2 id="about-title">TYL</h2>
                        <p>To Your Language</p>
                      </div>
                    </div>
                    <Show when={appVersion()}>
                      {(version) => (
                        <dl class="about-version">
                          <dt>{tr("版本", "Version")}</dt>
                          <dd><strong>{version()}</strong></dd>
                        </dl>
                      )}
                    </Show>
                  </section>
                  <section class="about-resources" aria-labelledby="about-resources-title">
                    <h2 id="about-resources-title">{tr("项目资源", "Project resources")}</h2>
                    <div class="group about-links">
                      <AboutLink icon="link" label={tr("项目地址", "Project repository")}
                        detail="GitHub · T-winkle/TYL" onClick={() => openProjectPage("repository")} />
                      <AboutLink icon="history" label={tr("发行记录", "Release notes")}
                        detail={tr("查看更新说明和下载版本", "See what's new and download releases")}
                        onClick={() => openProjectPage("releases")} />
                      <AboutLink icon="star" label="GitHub Star"
                        detail={tr("喜欢 TYL？欢迎在仓库右上角点 Star", "Like TYL? Click Star at the top right of the repository page")}
                        onClick={() => openProjectPage("repository")} />
                    </div>
                  </section>
                </Show>
              </div>

            </div>
          </div>
        )}
      </Show>
      <Show when={modelEditor()} keyed>
        {(editor) => (
          <AiModelDialog initial={editor.model} existing={editor.existing}
            onUpdate={updateModel} onClose={() => setModelEditor(undefined)} />
        )}
      </Show>
      <Show when={modelToDelete()} keyed>
        {(model) => <DeleteAiModelDialog model={model} onUpdate={updateModel} onClose={() => {
          setModelToDelete(undefined);
          if (!models().some((item) => item.id === model.id)) addModelButton?.focus({ preventScroll: true });
        }} />}
      </Show>
    </>
  );
}

function AboutLink(props: { icon: IconName; label: string; detail: string; onClick: () => void }) {
  return (
    <button type="button" class="about-link" onClick={props.onClick}>
      <span class="about-link-mark"><Icon name={props.icon} size={17} /></span>
      <span class="about-link-copy"><strong>{props.label}</strong><small>{props.detail}</small></span>
      <span class="about-link-launch"><Icon name="external" size={14} /></span>
    </button>
  );
}

function LanguageSelect(props: {
  id: string;
  label: string;
  value: TranslationLanguage;
  onChange: (value: TranslationLanguage) => void;
}) {
  return (
    <label class="routing-language" for={props.id}>
      <span>{props.label}</span>
      <span class="select-wrap">
        <select
          id={props.id}
          class="input"
          value={props.value}
          onChange={(event) =>
            props.onChange(event.currentTarget.value as TranslationLanguage)
          }
        >
          <For each={TRANSLATION_LANGUAGES}>
            {(language) => (
              <option value={language}>{languageLabel(language)}</option>
            )}
          </For>
        </select>
        <span class="select-chevron">
          <Icon name="down" size={15} />
        </span>
      </span>
    </label>
  );
}
