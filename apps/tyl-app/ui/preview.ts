// Development-only fixture. Not a production Vite entry, never contacts translation services.
import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { emit } from "@tauri-apps/api/event";
import { version } from "../src-tauri/tauri.conf.json";
const query = new URLSearchParams(location.search);
mockWindows(query.get("page") === "settings" ? "settings" : "popup");
const theme = query.get("theme") ?? "light";
const colorScheme = query.get("scheme") ?? "indigo";
const language = query.get("lang") ?? "zh-CN";
const scenario = query.get("case") ?? "dict";
const compareAi = query.get("compareAi") === "true";
const engines = query.get("allEngines") === "true"
  ? ["bing", "youdao", "yandex", "iciba", "google", "mymemory", "bilibili", "llm:fixture-a"]
  : ["bing", "youdao"];
if (compareAi) {
  if (!engines.includes("llm:fixture-a")) engines.push("llm:fixture-a");
  engines.push("llm:fixture-b");
}
const engineNames = { "llm:fixture-a": compareAi ? "直译模型" : "AI", "llm:fixture-b": "润色模型" };
const cfg = {
  language,
  hotkey: "alt+t",
  trigger_mode: "hotkey",
  excluded_apps: [],
  engines,
  result_display: "tabs",
  remember_last_engine: query.get("rememberLast") === "true",
  stacked_request: "parallel",
  language_routing: { mode: "smart", primary: "zh-CN", secondary: "en", source: "en", target: "zh-CN" },
  theme,
  color_scheme: colorScheme,
  show_source: query.get("sourceText") === "true",
  dictionary: { enabled: true, provider: "auto" },
  gpu_acceleration: false,
  log_level: "info",
  proxy: { mode: "system", url: "" },
  llm_models: [{
    id: "llm:fixture-a",
    name: engineNames["llm:fixture-a"],
    api_key: "",
    base_url: "https://api.openai.com/v1",
    model: "gpt-4o-mini",
  }],
};
const calls: { command: string; args: unknown }[] = [];
const eager: { request_id: number; engine: string }[] = [];
let capturedId = 41;
let rememberedEngine = query.get("lastEngine") ?? "";
let currentEngines: string[] = [];
Object.assign(window, { __tylPreview: { calls, emit, eager, capture: showCapture } });
mockIPC(
  (command, args) => {
    calls.push({ command, args });
    if (command === "plugin:app|version") return version;
    if (command === "get_settings") return structuredClone(cfg);
    if (command === "mac_capture_status") return { registered: cfg.trigger_mode === "hotkey" ? true : null, accessibility: query.get("accessibility") !== "false" };
    if (command === "choose_excluded_app") return { name: "Code", id: navigator.platform.startsWith("Mac") ? "com.microsoft.vscode" : "code" };
    if (command === "get_autostart") return false;
    if (command === "test_llm") return query.get("testError") === "true" ? Promise.reject("AI HTTP 401：API Key 无效或已过期") : 200;
    if (command === "update_ai_model") {
      const edit = args?.edit;
      if (edit?.action === "save") {
        const model = edit.model.provider && edit.model.provider !== "openai"
          ? { ...edit.model, api_key: "", credential_id: "stored-" + edit.model.id }
          : edit.model;
        const index = cfg.llm_models.findIndex((item) => item.id === model.id);
        if (index < 0) {
          cfg.llm_models.push(model);
          cfg.engines = [...cfg.engines, model.id];
        } else cfg.llm_models[index] = model;
      } else if (edit?.action === "remove") {
        if (cfg.engines.length === 1 && cfg.engines[0] === edit.id) throw new Error("至少需要启用一个翻译引擎");
        cfg.engines = cfg.engines.filter((engine) => engine !== edit.id);
        cfg.llm_models = cfg.llm_models.filter((model) => model.id !== edit.id);
      }
      return structuredClone({ models: cfg.llm_models, engines: cfg.engines });
    }
    if (command === "get_gpu_status") return { requested: false, software: true, external_override: false };
    if (command === "save_settings") Object.assign(cfg, args?.settings);
    if (command === "hide_popup") return emit("tyl://popup-hidden", {});
    if (command === "remember_engine_tab" && cfg.remember_last_engine && args?.request_id === capturedId
      && typeof args.engine === "string" && currentEngines.includes(args.engine)) rememberedEngine = args.engine;
    if (command === "replace_selection" && query.get("replaceHidden") === "true")
      return emit("tyl://popup-hidden", {}).then(() => {
        throw new Error("原选区已变化，请重新划词后再替换");
      });
    if (command === "replace_selection")
      throw new Error("预览模式不会修改其他应用");
    if (command === "pronunciation_audio")
      throw new Error("预览模式不播放网络音频");
    if (command === "translate_one")
      setTimeout(
        () =>
          emit("tyl://translate", {
            request_id: args?.request_id,
            translation_revision: args?.translation_revision,
            service: args?.engine,
            phase: "done",
            text: compareAi && args?.engine === "llm:fixture-a" ? "直译模型：准确传达原文。"
              : compareAi && args?.engine === "llm:fixture-b" ? "润色模型：用自然的中文表达原意。"
              : "这是切换标签后按需请求的译文。",
          }),
        120,
      );
  },
  { shouldMockEvents: true },
);
if (query.get("page") === "settings") {
  await import("./src/settings/main");
} else {
  await import("./src/popup/main");
  await new Promise((resolve) => setTimeout(resolve, 100));
  await showCapture();
}

async function showCapture({ word, enabled }: { word?: boolean; enabled?: string[] } = {}) {
  const request_id = ++capturedId;
  const viewEngines = currentEngines = enabled ?? engines;
  const isWord = word ?? scenario === "dict";
  const layout = scenario === "stacked" || scenario === "on-demand" ? "stacked" : "tabs";
  const remember = layout === "tabs" && cfg.remember_last_engine;
  const initial = remember && viewEngines.includes(rememberedEngine) ? rememberedEngine : viewEngines[0];
  const original =
    scenario === "short"
      ? "  Good design matters.  "
      : "  Well-designed tools should help people read with less effort.\nThey should preserve the meaning of the original text while making the translation clear, natural, and easy to understand.  ";
  await emit("tyl://captured", {
    request_id,
    translation_revision: 0,
    text: isWord ? "consider" : original.trim().replace("\n", " "),
    source: { kind: query.get("source") ?? "uia", restored: true },
    elapsed_ms: 34,
    target_exe: "notepad",
    engines: viewEngines,
    engine_names: engineNames,
    result_display: layout,
    initial_engine: initial,
    remember_last_engine: remember,
    stacked_request: scenario === "on-demand" ? "on_demand" : "parallel",
    source_language: "auto",
    detected_source_language: "en",
    target_language: "zh-CN",
    grow_upward: false,
    theme,
    color_scheme: colorScheme,
    language,
    show_source: query.get("sourceText") === "true",
    is_word: isWord,
    dictionary: true,
    can_replace: query.get("editable") === "true",
  });
  const translation =
    scenario === "short"
      ? "好的设计很重要。"
      : "设计出色的工具应当帮助人们更轻松地阅读。在保留原文含义的同时，让译文清晰、自然、易于理解。\n\n界面应根据内容自动调整高度，将更多空间留给翻译结果。用户可以随时展开原文、切换翻译引擎，或直接复制译文继续工作。";
  if (isWord) {
    await emit("tyl://translate", {
      request_id,
      translation_revision: 0,
      service: "dict",
      phase: "dict",
      text: JSON.stringify({
        word: "consider",
        phonetic_uk: "kənˈsɪdə(r)",
        phonetic_us: "kənˈsɪdər",
        exam_types: ["CET4", "CET6", "考研", "IELTS"],
        senses: [
          { pos: "v.", definitions: ["仔细考虑；斟酌；思考"] },
          { pos: "vt.", definitions: ["认为；把……看作；顾及；体谅"] },
          { pos: "vi.", definitions: ["考虑；细想"] },
          {
            pos: "短语",
            definitions: [
              "consider doing sth. 考虑做某事",
              "all things considered 从各方面考虑",
            ],
          },
        ],
      }),
    });
  }
  const requested = isWord ? [] : scenario === "stacked" ? viewEngines : initial ? [initial] : [];
  for (const service of requested) {
    eager.push({ request_id, engine: service });
    await emit("tyl://translate", {
      request_id,
      translation_revision: 0,
      service,
      phase: scenario === "error" ? "error" : "done",
      text:
        scenario === "error"
          ? "network timeout"
          : compareAi && service === "llm:fixture-a" ? "直译模型：准确传达原文。"
          : compareAi && service === "llm:fixture-b" ? "润色模型：用自然的中文表达原意。"
          : scenario === "long"
            ? translation.repeat(6)
            : translation,
    });
  }
  return request_id;
}
