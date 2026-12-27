import {
  batch,
  createSignal,
  onCleanup,
  onMount,
  For,
  Show,
  createEffect,
  type JSX,
} from "solid-js";
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { Icon } from "../shared/Icon";
import { Logo } from "../shared/Logo";
import { MacAccessibilityHelp } from "../shared/MacAccessibilityHelp";
import { applyTheme, type ColorScheme, type Theme } from "../shared/theme";
import { installContextMenuGuard } from "../shared/contextMenu";
import { isMac } from "../shared/platform";
import {
  applyLanguage,
  localizedError,
  tr,
  type LanguagePreference,
} from "../shared/i18n";
import {
  languageLabel,
  shortLanguageLabel,
  TRANSLATION_LANGUAGES,
  type SourceLanguage,
  type TranslationLanguage,
} from "../shared/languages";

interface CapturedPayload {
  request_id: number;
  text: string;
  source: { kind: string; restored?: boolean };
  elapsed_ms: number;
  target_exe: string | null;
  engines: string[];
  engine_names?: Record<string, string>;
  result_display: "tabs" | "stacked";
  initial_engine?: string | null;
  remember_last_engine?: boolean;
  stacked_request?: "parallel" | "on_demand";
  source_language: SourceLanguage;
  detected_source_language: SourceLanguage;
  target_language: TranslationLanguage;
  translation_revision: number;
  grow_upward: boolean;
  theme: Theme;
  color_scheme: ColorScheme;
  language: LanguagePreference;
  show_source: boolean;
  is_word: boolean;
  dictionary?: boolean;
  can_replace: boolean;
  replace_requires_verification?: boolean;
  benchmark?: boolean;
}
interface TranslatePayload {
  request_id: number;
  phase: string;
  text: string;
  service: string;
  translation_revision: number;
}
interface DictEntry {
  word: string;
  phonetic_us: string | null;
  phonetic_uk: string | null;
  senses: { pos: string; definitions: string[] }[];
  exam_types?: string[];
  local?: {
    title: string;
    selected_form?: string;
    examples: string[];
    recordings: { accent: "uk" | "us" | "local"; key: string }[];
  };
}
type RequestKind = "automatic" | "manual" | "retry";
interface EngineState {
  service: string;
  status: "loading" | "streaming" | "done" | "error";
  text: string;
  error?: string;
}
function builtinEngineLabel(id: string) {
  return {
    bing: tr("必应", "Bing"),
    youdao: tr("有道", "Youdao"),
    yandex: "Yandex",
    iciba: tr("金山", "Kingsoft"),
    mymemory: "MyMemory",
    bilibili: tr("哔哩翻译", "Bilibili"),
    google: "Google",
    llm: "AI",
  }[id] ?? (id.startsWith("llm:") ? "AI" : id);
}

export function Popup() {
  const [captured, setCaptured] = createSignal<CapturedPayload | null>(null);
  const [engines, setEngines] = createSignal<EngineState[]>([]);
  const [active, setActive] = createSignal("");
  const [dict, setDict] = createSignal<DictEntry | null>(null);
  const [dictPending, setDictPending] = createSignal(false);
  const [localDictionaryProblem, setLocalDictionaryProblem] = createSignal<"missing" | "error">();
  const [localAudioFailed, setLocalAudioFailed] = createSignal(false);
  const [wordTranslations, setWordTranslations] = createSignal(false);
  const [sourceExpanded, setSourceExpanded] = createSignal(false);
  const [collapsed, setCollapsed] = createSignal<Set<string>>(new Set());
  const [visible, setVisible] = createSignal(false);
  const [sourceLanguage, setSourceLanguage] = createSignal<SourceLanguage>("auto");
  const [detectedSourceLanguage, setDetectedSourceLanguage] = createSignal<SourceLanguage>("auto");
  const [targetLanguage, setTargetLanguage] = createSignal<TranslationLanguage>("zh-CN");
  const [translationRevision, setTranslationRevision] = createSignal(0);
  const [directionOpen, setDirectionOpen] = createSignal(false);
  const [entered, setEntered] = createSignal(false);
  const [notice, setNotice] = createSignal("");
  const [noticeError, setNoticeError] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [speaking, setSpeaking] = createSignal("");
  const [audioPhase, setAudioPhase] = createSignal<
    "idle" | "loading" | "playing"
  >("idle");
  const [width, setWidth] = createSignal(window.innerWidth);
  const unlisteners: UnlistenFn[] = [];
  const pending = new Map<number, TranslatePayload[]>();
  const audioCache = new Map<string, Blob>();
  let popupEl: HTMLDivElement | undefined;
  let resizeTimer = 0,
    noticeTimer = 0,
    enterFrame = 0,
    fitFrame = 0,
    lastHeight = 0,
    lastFitWidth = 0;
  let audio: HTMLAudioElement | undefined;
  let engineTabsEl: HTMLDivElement | undefined;
  let audioUrl: string | undefined;
  let audioToken = 0;
  let audioTimer = 0;
  let dragOrigin: { x: number; y: number } | undefined;
  const beginDrag = (event: PointerEvent) => {
    if (event.button !== 0 || (event.target as Element).closest("button"))
      return;
    event.preventDefault();
    dragOrigin = { x: event.clientX, y: event.clientY };
  };
  const engineIds = () => captured()?.engines ?? [];
  const engineLabel = (id: string) => captured()?.engine_names?.[id] ?? builtinEngineLabel(id);
  const displayedSourceLanguage = () =>
    sourceLanguage() === "auto" ? detectedSourceLanguage() : sourceLanguage();
  const current = () => engines().find((e) => e.service === active());
  const hasDictionaryView = () => dictPending() || Boolean(dict() || localDictionaryProblem());
  const dictionaryView = () => hasDictionaryView() && !wordTranslations();
  const stacked = () =>
    !dictionaryView() && captured()?.result_display === "stacked";
  const onDemandStack = () =>
    captured()?.result_display === "stacked" && captured()?.stacked_request === "on_demand";
  const parallelStack = () => captured()?.result_display === "stacked" && !onDemandStack();
  const resultExpanded = (id: string) => onDemandStack() ? active() === id : !collapsed().has(id);
  const longSource = () => (captured()?.text.length ?? 0) > 100;
  const resultText = () => (dictionaryView() ? "" : (current()?.text ?? ""));
  const allResults = () =>
    engineIds()
      .map((id) => {
        const text = engines().find((e) => e.service === id)?.text;
        return text ? `${engineLabel(id)}\n${text}` : "";
      })
      .filter(Boolean)
      .join("\n\n");
  const feedback = (message: string, error = false) => {
    window.clearTimeout(noticeTimer);
    setNotice(message);
    setNoticeError(error);
    noticeTimer = window.setTimeout(() => setNotice(""), error ? 6000 : 2200);
  };
  const stopAudio = () => {
    window.clearTimeout(audioTimer);
    audioToken++;
    audio?.pause();
    audio = undefined;
    if (audioUrl) URL.revokeObjectURL(audioUrl);
    audioUrl = undefined;
    setSpeaking("");
    setAudioPhase("idle");
  };
  const hide = async () => {
    stopAudio();
    setEntered(false);
    setVisible(false);
    setDirectionOpen(false);
    await invoke("hide_popup");
  };
  const copy = async (text: string) => {
    const id = captured()?.request_id;
    try {
      await invoke("copy_translation", { text });
      if (id === captured()?.request_id) feedback(tr("已复制", "Copied"));
    } catch (e) {
      if (id === captured()?.request_id)
        feedback(localizedError(e, "Could not copy the translation"), true);
    }
  };
  const replace = async (text: string) => {
    const payload = captured();
    if (!payload || !payload.can_replace || !text || busy()) return;
    setBusy(true);
    try {
      await invoke("replace_selection", {
        text,
        request_id: payload.request_id,
      });
      if (payload.request_id === captured()?.request_id) {
        setVisible(false);
        stopAudio();
      }
    } catch (e) {
      if (payload.request_id === captured()?.request_id) {
        // Returning to the editor can hide the popup before native verification fails.
        // The backend refocuses it on failure; restore the UI so the reason is visible.
        setVisible(true);
        setEntered(true);
        feedback(localizedError(e, "Could not replace the original selection"), true);
      }
    } finally {
      setBusy(false);
    }
  };
  const pronounce = async (accent: "uk" | "us" | "local", recording?: string) => {
    if (speaking() === accent) {
      stopAudio();
      return;
    }
    stopAudio();
    const token = audioToken;
    const word = dict()?.word ?? captured()?.text;
    if (!word) return;
    setSpeaking(accent);
    setAudioPhase("loading");
    audioTimer = window.setTimeout(() => {
      if (token === audioToken) {
        stopAudio();
        if (recording) setLocalAudioFailed(true);
        feedback(tr("发音加载超时，请重试", "Pronunciation timed out. Try again."), true);
      }
    }, 12000);
    try {
      const request_id = captured()?.request_id;
      const key = recording ? `local:${request_id}:${recording}` : `${word}:${accent}`;
      let blob = audioCache.get(key);
      if (!blob) {
        const result = recording
          ? await invoke<{ bytes: number[]; mime: string }>("local_pronunciation_audio", { request_id, key: recording })
          : { bytes: await invoke<number[]>("pronunciation_audio", { word, accent }), mime: "audio/mpeg" };
        blob = new Blob([new Uint8Array(result.bytes)], { type: result.mime });
        if (audioCache.size >= 24)
          audioCache.delete(audioCache.keys().next().value!);
        audioCache.set(key, blob);
      }
      if (token !== audioToken) return;
      audioUrl = URL.createObjectURL(blob);
      audio = new Audio(audioUrl);
      audio.onended = () => {
        if (token === audioToken) stopAudio();
      };
      audio.onerror = () => {
        if (token === audioToken) {
          if (recording) setLocalAudioFailed(true);
          stopAudio();
          feedback(tr("发音播放失败，请重试", "Could not play pronunciation. Try again."), true);
        }
      };
      await audio.play();
      if (token !== audioToken) return;
      window.clearTimeout(audioTimer);
      setAudioPhase("playing");
      audioTimer = window.setTimeout(() => {
        if (token === audioToken) stopAudio();
      }, 20000);
      void invoke("frontend_log", {
        message: `[audio] ${accent} playback started`,
      }).catch(() => {});
    } catch (e) {
      if (token === audioToken) {
        if (recording) setLocalAudioFailed(true);
        stopAudio();
        feedback(localizedError(e, "Could not load this pronunciation"), true);
      }
    }
  };
  const applyEvent = (p: TranslatePayload) => {
    if (p.translation_revision !== translationRevision()) return;
    if (p.service === "dict" && (p.phase === "local_missing" || p.phase === "local_error")) {
      setLocalDictionaryProblem(p.phase === "local_missing" ? "missing" : "error");
      setDictPending(false);
      return;
    }
    if (p.phase === "dict" || p.phase === "local_dict") {
      try {
        setDict(JSON.parse(p.text));
      } catch {
        if (p.phase === "local_dict") {
          setLocalDictionaryProblem("error");
        } else {
          feedback(tr("词典暂不可用，正在加载引擎译文", "Dictionary unavailable. Loading an engine translation."), true);
          showWordTranslations("automatic");
        }
      }
      setDictPending(false);
      return;
    }
    if (p.service === "dict") {
      if (p.phase === "error") {
        setDictPending(false);
        showWordTranslations("automatic");
      }
      return;
    }
    setEngines((prev) => {
      const previous = prev.find((e) => e.service === p.service);
      // Final text wins over delayed start/chunk notifications.
      if (previous?.status === "done") return prev;
      const next: EngineState = {
        ...(previous ?? { service: p.service, status: "loading", text: "" }),
      };
      if (p.phase === "start") {
        next.status = "loading";
        next.text = "";
        next.error = undefined;
      }
      if (p.phase === "chunk") {
        next.status = "streaming";
        next.text += p.text;
      }
      if (p.phase === "done") {
        next.status = p.text.trim() ? "done" : "error";
        next.text = p.text;
        next.error = p.text.trim() ? undefined : "empty";
      }
      if (p.phase === "error") {
        next.status = "error";
        next.error = p.text;
      }
      return previous
        ? prev.map((e) => (e.service === p.service ? next : e))
        : [...prev, next];
    });
    if (
      captured()?.result_display === "tabs" &&
      p.phase === "done" &&
      p.service !== active() &&
      current()?.status === "error"
    )
      setActive(p.service);
  };
  const onTranslate = (p: TranslatePayload) => {
    const id = captured()?.request_id;
    if (id === undefined || p.request_id > id) {
      const events = pending.get(p.request_id) ?? [];
      events.push(p);
      pending.set(p.request_id, events);
      if (pending.size > 4) pending.delete(Math.min(...pending.keys()));
    } else if (p.request_id === id && p.translation_revision === translationRevision()) applyEvent(p);
  };
  const present = (payload: CapturedPayload) => {
    stopAudio();
    window.clearTimeout(noticeTimer);
    window.cancelAnimationFrame(enterFrame);
    lastHeight = 0;
    setCaptured(payload);
    setSourceLanguage(payload.source_language ?? "auto");
    setDetectedSourceLanguage(payload.detected_source_language ?? "auto");
    setTargetLanguage(payload.target_language ?? "zh-CN");
    setTranslationRevision(payload.translation_revision ?? 0);
    setDirectionOpen(false);
    applyLanguage(payload.language ?? "system");
    document.title = tr("TYL 划词翻译", "TYL Selection Translator");
    applyTheme(payload.theme ?? "system", payload.color_scheme ?? "indigo");
    setEngines([]);
    setActive(payload.initial_engine && payload.engines.includes(payload.initial_engine)
      ? payload.initial_engine : payload.engines[0] ?? "");
    setDict(null);
    setLocalDictionaryProblem(undefined);
    setLocalAudioFailed(false);
    setDictPending(payload.is_word && payload.dictionary !== false);
    setWordTranslations(false);
    setSourceExpanded(false);
    setCollapsed(new Set<string>());
    setNotice("");
    setVisible(true);
    setEntered(false);
    enterFrame = requestAnimationFrame(() => {
      enterFrame = requestAnimationFrame(() => {
        setEntered(true);
        if (payload.benchmark) {
          void invoke("frontend_log", {
            message: `[memory-bench] frame-ready id=${payload.request_id}`,
          });
        }
      });
    });
    const events = pending.get(payload.request_id) ?? [];
    for (const id of pending.keys())
      if (id <= payload.request_id) pending.delete(id);
    events.forEach(applyEvent);
  };
  const requestEngine = (
    service: string,
    source: SourceLanguage,
    target: TranslationLanguage,
    revision: number,
    kind: RequestKind = "manual",
  ) => {
    const payload = captured();
    if (!payload || !payload.engines.includes(service)) return;
    const existing = engines().find(e => e.service === service);
    if (kind === "retry" ? existing?.status !== "error" : !!existing) return;
    setEngines((prev) => [...prev.filter(e => e.service !== service), { service, status: "loading", text: "" }]);
    void invoke("translate_one", {
      kind,
      text: payload.text,
      engine: service,
      request_id: payload.request_id,
      translation_revision: revision,
      source_language: source,
      target_language: target,
    }).catch((e) =>
      onTranslate({
        request_id: payload.request_id,
        service,
        phase: "error",
        text: String(e),
        translation_revision: revision,
      }),
    );
  };
  const requestCurrent = (service: string, kind: RequestKind) =>
    requestEngine(service, sourceLanguage(), targetLanguage(), translationRevision(), kind);
  const retranslate = (source: SourceLanguage, target: TranslationLanguage) => {
    if (source === target) return;
    const nextRevision = translationRevision() + 1;
    setSourceLanguage(source);
    if (source !== "auto") setDetectedSourceLanguage(source);
    setTargetLanguage(target);
    setTranslationRevision(nextRevision);
    setDirectionOpen(false);
    setDict(null);
    setLocalDictionaryProblem(undefined);
    setDictPending(false);
    setWordTranslations(true);
    setEngines([]);
    const selected = active() || engineIds()[0] || "";
    setActive(selected);
    setCollapsed(new Set<string>());
    if (parallelStack()) {
      engineIds().forEach((service) =>
        requestEngine(service, source, target, nextRevision),
      );
    } else if (selected) {
      requestEngine(selected, source, target, nextRevision);
    }
  };
  const swapLanguages = () => {
    const source = displayedSourceLanguage();
    if (source === "auto" || source === targetLanguage()) return;
    retranslate(targetLanguage(), source);
  };
  const switchEngine = (service: string) => {
    setActive(service);
    requestCurrent(service, current()?.error === "cooldown" ? "retry" : "manual");
  };
  const alternateEngine = () =>
    engineIds().find(id => id !== active() && engines().some(e => e.service === id && e.status === "done")) ??
    engineIds().find(id => id !== active() && !engines().some(e => e.service === id && e.status === "error"));
  const scrollEngineTabs = (event: WheelEvent) => {
    const tabs = engineTabsEl;
    if (!tabs || tabs.scrollWidth <= tabs.clientWidth) return;
    const delta = Math.abs(event.deltaX) > Math.abs(event.deltaY)
      ? event.deltaX
      : event.deltaY;
    if (!delta) return;
    event.preventDefault();
    tabs.scrollBy({ left: delta, behavior: "smooth" });
  };
  const showWordTranslations = (kind: "automatic" | "manual") => {
    setWordTranslations(true);
    if (parallelStack()) {
      engineIds().forEach(id => requestCurrent(id, kind));
    } else {
      const service = active() || engineIds()[0];
      if (!service) return;
      setActive(service);
      requestCurrent(service, kind);
    }
  };
  const toggleResult = (service: string) => {
    if (onDemandStack()) {
      if (active() === service) setActive("");
      else switchEngine(service);
      return;
    }
    setCollapsed((previous) => {
      const next = new Set(previous);
      if (next.has(service)) next.delete(service);
      else next.add(service);
      return next;
    });
  };
  createEffect(() => {
    const payload = captured();
    const service = active();
    if (!payload || payload.result_display !== "tabs" || !service || !visible() || dictionaryView()) return;
    if (payload.remember_last_engine) {
      void invoke("remember_engine_tab", { request_id: payload.request_id, engine: service }).catch(() => {});
    }
    const frame = requestAnimationFrame(() => {
      engineTabsEl
        ?.querySelector<HTMLButtonElement>(`button[data-engine="${CSS.escape(service)}"]`)
        ?.scrollIntoView({ block: "nearest", inline: "nearest" });
    });
    onCleanup(() => window.cancelAnimationFrame(frame));
  });
  createEffect(() => {
    void engines();
    void dict();
    void dictPending();
    void active();
    void sourceExpanded();
    void collapsed();
    void wordTranslations();
    void directionOpen();
    void width();
    if (!captured() || !visible() || resizeTimer) return;
    // Throttle rather than debounce: continuous streaming must still resize.
    resizeTimer = window.setTimeout(() => {
      fitFrame = requestAnimationFrame(() => {
        resizeTimer = 0;
        const payload = captured();
        if (!payload || !visible()) return;
        const fitWidth = width();
        const height = measureNaturalHeight(popupEl);
        if (
          height > 0 &&
          (Math.abs(height - lastHeight) >= 2 || fitWidth !== lastFitWidth)
        ) {
          lastHeight = height;
          lastFitWidth = fitWidth;
          void invoke("fit_popup_height", {
            height,
            viewport_width: fitWidth,
            grow_upward: payload.grow_upward,
          }).catch(() => {});
        }
      });
    }, 55);
  });
  onMount(async () => {
    unlisteners.push(installContextMenuGuard());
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
        5
      )
        return;
      cancelDrag();
      void getCurrentWindow()
        .startDragging()
        .catch(() => feedback(tr("暂时无法移动窗口，请重试", "Could not move the window. Try again."), true));
    };
    window.addEventListener("pointermove", moveDrag);
    window.addEventListener("pointerup", cancelDrag);
    window.addEventListener("pointercancel", cancelDrag);
    unlisteners.push(() => {
      window.removeEventListener("pointermove", moveDrag);
      window.removeEventListener("pointerup", cancelDrag);
      window.removeEventListener("pointercancel", cancelDrag);
    });
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        if (directionOpen()) setDirectionOpen(false);
        else void hide();
      }
      if (
        (e.ctrlKey || e.metaKey) &&
        e.key.toLowerCase() === "c" &&
        !window.getSelection()?.toString()
      ) {
        const text = stacked() && parallelStack() ? allResults() : resultText();
        if (text) {
          e.preventDefault();
          void copy(text);
        }
      }
    };
    const onResize = () => setWidth(window.innerWidth);
    const closeDirection = (event: PointerEvent) => {
      const target = event.target;
      if (
        directionOpen() &&
        target instanceof Element &&
        !target.closest(".language-direction, .direction-panel")
      )
        setDirectionOpen(false);
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("resize", onResize);
    window.addEventListener("pointerdown", closeDirection);
    unlisteners.push(
      () => window.removeEventListener("keydown", onKey),
      () => window.removeEventListener("resize", onResize),
      () => window.removeEventListener("pointerdown", closeDirection),
    );
    unlisteners.push(
      await listen<CapturedPayload>("tyl://captured", (e) =>
        batch(() => present(e.payload)),
      ),
    );
    unlisteners.push(
      await listen<TranslatePayload>("tyl://translate", (e) =>
        onTranslate(e.payload),
      ),
    );
    unlisteners.push(
      await listen("tyl://popup-hidden", () => {
        stopAudio();
        cancelDrag();
        setVisible(false);
      }),
    );
    if (isMac) {
      unlisteners.push(await listen<Pick<CapturedPayload, "language" | "theme" | "color_scheme">>(
        "tyl://capture-permission-required",
        ({ payload }) => {
          stopAudio();
          window.clearTimeout(noticeTimer);
          window.cancelAnimationFrame(enterFrame);
          setNotice("");
          setDirectionOpen(false);
          applyLanguage(payload.language);
          document.title = tr("TYL 划词翻译", "TYL Selection Translator");
          applyTheme(payload.theme, payload.color_scheme);
          setCaptured(null);
          setVisible(true);
        },
      ));
    }
    await invoke("frontend_ready");
  });
  onCleanup(() => {
    unlisteners.forEach((u) => u());
    stopAudio();
    window.clearTimeout(resizeTimer);
    window.clearTimeout(noticeTimer);
    window.cancelAnimationFrame(enterFrame);
    window.cancelAnimationFrame(fitFrame);
  });
  return (
    <Show when={visible() && captured()} fallback={
      <Show when={isMac && visible()}>
        <div class="popup entered">
          <header class="bar" onPointerDown={beginDrag}>
            <span class="brand"><Logo /> TYL</span>
            <span class="brand-label">{tr("划词翻译", "Selection Translator")}</span>
            <button class="icon-button close" onClick={() => void hide()} aria-label={tr("关闭", "Close")}>
              <Icon name="close" size={15} />
            </button>
          </header>
          <div class="capture-permission">
            <MacAccessibilityHelp onError={(message) => feedback(message, true)} />
            <Show when={notice()}><span role="alert">{notice()}</span></Show>
          </div>
        </div>
      </Show>
    }>
      <div class="popup" classList={{ entered: entered() }} ref={popupEl}>
        <header class="bar" onPointerDown={beginDrag} title={tr("拖动此处移动窗口", "Drag here to move the window")}>
          <span class="brand" title={captureDescription(captured()!)}>
            <Logo />
            TYL
            <span class="brand-label">
              {dictionaryView() ? tr("词典", "Dictionary") : tr("划词翻译", "Selection Translator")}
            </span>
          </span>
          <span class="capture-badge" title={captureDescription(captured()!)}>
            {captured()!.source.kind === "uia"
              ? tr("直接取词", "Direct capture")
              : captured()!.source.kind === "clipboard"
                ? tr("剪贴板取词", "Clipboard capture")
                : tr("手动输入", "Manual input")}
          </span>
          <button
            type="button"
            class="language-direction"
            classList={{ active: directionOpen() }}
            aria-expanded={directionOpen()}
            title={tr("临时切换本次翻译方向", "Change the direction for this translation")}
            onClick={() => setDirectionOpen((open) => !open)}
          >
            <span>{shortLanguageLabel(displayedSourceLanguage())}</span>
            <span class="direction-arrow">→</span>
            <span>{shortLanguageLabel(targetLanguage())}</span>
            <Icon name="down" size={12} />
          </button>
          <button
            class="icon-button close"
            onClick={() => void hide()}
            title={tr("关闭 · Esc", "Close · Esc")}
            aria-label={tr("关闭", "Close")}
          >
            <Icon name="close" size={15} />
          </button>
        </header>
        <Show when={directionOpen()}>
          <div
            class="direction-panel"
            onPointerDown={(event) => event.stopPropagation()}
          >
            <label>
              <span>{tr("源语言", "Source")}</span>
              <span class="popup-select-wrap">
                <select
                  value={sourceLanguage()}
                  onChange={(event) =>
                    retranslate(
                      event.currentTarget.value as SourceLanguage,
                      targetLanguage(),
                    )
                  }
                >
                  <option value="auto">
                    {detectedSourceLanguage() === "auto"
                      ? languageLabel("auto")
                      : `${languageLabel("auto")} · ${languageLabel(detectedSourceLanguage())}`}
                  </option>
                  <For each={TRANSLATION_LANGUAGES}>
                    {(language) => (
                      <option value={language} disabled={language === targetLanguage()}>
                        {languageLabel(language)}
                      </option>
                    )}
                  </For>
                </select>
                <Icon name="down" size={13} />
              </span>
            </label>
            <button
              type="button"
              class="swap-direction"
              disabled={displayedSourceLanguage() === "auto" || displayedSourceLanguage() === targetLanguage()}
              title={tr("交换语言", "Swap languages")}
              aria-label={tr("交换源语言与目标语言", "Swap source and target languages")}
              onClick={swapLanguages}
            >
              ⇄
            </button>
            <label>
              <span>{tr("目标语言", "Target")}</span>
              <span class="popup-select-wrap">
                <select
                  value={targetLanguage()}
                  onChange={(event) =>
                    retranslate(
                      sourceLanguage(),
                      event.currentTarget.value as TranslationLanguage,
                    )
                  }
                >
                  <For each={TRANSLATION_LANGUAGES}>
                    {(language) => (
                      <option value={language} disabled={language === sourceLanguage()}>
                        {languageLabel(language)}
                      </option>
                    )}
                  </For>
                </select>
                <Icon name="down" size={13} />
              </span>
            </label>
          </div>
        </Show>
        <Show when={captured()!.show_source}>
          <section
            class="source"
            classList={{
              folded: longSource() && !sourceExpanded(),
              word: captured()!.is_word,
            }}
          >
            <Show when={longSource()}>
              <button
                class="source-toggle"
                aria-expanded={sourceExpanded()}
                onClick={() => setSourceExpanded((v) => !v)}
              >
                <span>
                  {tr("原文", "Source")} <small>{captured()!.text.length} {tr("字符", "characters")}</small>
                </span>
                <span>
                  {sourceExpanded() ? tr("收起", "Collapse") : tr("展开", "Expand")}
                  <Icon name="chevron" size={13} />
                </span>
              </button>
            </Show>
            <div
              class="source-text"
              lang={displayedSourceLanguage() === "auto" ? undefined : displayedSourceLanguage()}
            >
              {captured()!.text}
            </div>
          </section>
        </Show>
        <Show when={hasDictionaryView()}>
          <div class="word-bar">
            <div class="word-nav" role="tablist" aria-label={tr("单词查询结果", "Word lookup results")}>
              <button
                role="tab"
                aria-selected={dictionaryView()}
                classList={{ active: dictionaryView() }}
                onClick={() => setWordTranslations(false)}
              >
                {tr("词典释义", "Dictionary")}
              </button>
              <button
                role="tab"
                aria-selected={!dictionaryView()}
                classList={{ active: !dictionaryView() }}
                onClick={() => showWordTranslations("manual")}
              >
                {tr("引擎译文", "Translations")}
              </button>
            </div>
            <Show when={!dictionaryView() && !stacked()}>
              <ResultActions
                text={resultText()}
                canReplace={
                  Boolean(captured()?.can_replace) &&
                  (dictionaryView() || current()?.status === "done")
                }
                requiresVerification={captured()?.replace_requires_verification}
                busy={busy()}
                onCopy={copy}
                onReplace={replace}
              />
            </Show>
          </div>
        </Show>
        <Show
          when={dictionaryView()}
          fallback={
            <div class="translation-area">
              <Show
                when={!stacked()}
                fallback={
                  <div class="results-stack">
                    <For each={engineIds()}>
                      {(id) => {
                        const state = () =>
                          engines().find((e) => e.service === id);
                        const expanded = () => resultExpanded(id);
                        const displayStatus = () => state()?.status ?? (expanded() ? "loading" : undefined);
                        return (
                          <article
                            class="result-card"
                            data-engine={id}
                            classList={{ collapsed: !expanded() }}
                          >
                            <header class="result-head">
                              <button
                                type="button"
                                class="result-toggle"
                                aria-label={`${expanded() ? tr("折叠", "Collapse") : tr("展开", "Expand")} ${engineLabel(id)} ${tr("译文", "translation")}`}
                                aria-expanded={expanded()}
                                onClick={() => toggleResult(id)}
                              >
                                <span class="result-engine">
                                  <span class="engine-status" data-status={displayStatus() ?? "idle"} />
                                  <span class="engine-name" title={engineLabel(id)}>{engineLabel(id)}</span>
                                </span>
                                <span class="result-state">{statusLabel(displayStatus())}</span>
                                <span class="result-toggle-icon"><Icon name="chevron" size={14} /></span>
                              </button>
                              <Show when={!onDemandStack() || expanded()}>
                              <button
                                class="icon-button"
                                title={`${tr("复制", "Copy")} ${engineLabel(id)} ${tr("译文", "translation")}`}
                                aria-label={`${tr("复制", "Copy")} ${engineLabel(id)} ${tr("译文", "translation")}`}
                                disabled={!state()?.text}
                                onClick={() => void copy(state()!.text)}
                              >
                                <Icon name="copy" size={14} />
                              </button>
                              <button
                                class="icon-button"
                                title={
                                  captured()?.can_replace
                                    ? captured()?.replace_requires_verification
                                      ? tr("尝试替换原选区（先校验选中文本）", "Replace the original selection after verification")
                                      : tr("用此译文替换原选区", "Replace the original selection")
                                    : tr("原选区只读或无法确认可编辑，请复制译文", "The original selection is read-only or cannot be verified; copy the translation instead")
                                }
                                aria-label={`${tr("用", "Replace with")} ${engineLabel(id)} ${tr("译文替换原文", "translation")}`}
                                disabled={
                                  !captured()?.can_replace ||
                                  state()?.status !== "done" ||
                                  busy()
                                }
                                onClick={() => void replace(state()!.text)}
                              >
                                <Icon name="replace" size={15} />
                              </button>
                              </Show>
                            </header>
                            <Show when={expanded()}>
                              <div class="result-body">
                                <EngineContent state={state()} onRetry={() => requestCurrent(id, "retry")} />
                              </div>
                            </Show>
                          </article>
                        );
                      }}
                    </For>
                  </div>
                }
              >
                <div class="engine-bar">
                  <div
                    class="engine-tabs"
                    role="tablist"
                    aria-label={tr("翻译引擎", "Translation engines")}
                    ref={engineTabsEl}
                    onWheel={scrollEngineTabs}
                  >
                    <For each={engineIds()}>
                      {(id) => (
                        <button
                          role="tab"
                          data-engine={id}
                          aria-selected={active() === id}
                          classList={{ active: active() === id }}
                          onClick={() => switchEngine(id)}
                        >
                          <span
                            class="engine-status"
                            data-status={
                              engines().find((e) => e.service === id)?.status ??
                              "idle"
                            }
                          />
                          <span class="engine-name" title={engineLabel(id)}>{engineLabel(id)}</span>
                        </button>
                      )}
                    </For>
                  </div>
                  <Show when={!dict() && !localDictionaryProblem()}>
                    <ResultActions
                      text={resultText()}
                      canReplace={
                        Boolean(captured()?.can_replace) &&
                        current()?.status === "done"
                      }
                      requiresVerification={captured()?.replace_requires_verification}
                      busy={busy()}
                      onCopy={copy}
                      onReplace={replace}
                    />
                  </Show>
                </div>
                <Show when={`${captured()?.request_id}:${active()}`} keyed>
                  {(_key) => (
                    <div class="translation" role="tabpanel">
                      <EngineContent state={current()} onRetry={() => requestCurrent(active(), "retry")}>
                        <Show when={alternateEngine()} keyed>
                          {id => <button type="button" onClick={() => switchEngine(id)}>
                            {tr("切换至", "Switch to ")}{engineLabel(id)}
                          </button>}
                        </Show>
                      </EngineContent>
                    </div>
                  )}
                </Show>
              </Show>
            </div>
          }
        >
          <section class="dict">
            <Show when={!dictPending()} fallback={
              <div class="dict-loading" role="status" aria-label={tr("正在查询词典", "Looking up dictionary")}>
                <h1 class="dict-word">{captured()!.text}</h1>
                <div class="loading-block"><i /><i /><i /></div>
                <p class="dict-loading-label">{tr("正在查询词典…", "Looking up dictionary…")}</p>
              </div>
            }>
              <Show when={dict()} keyed fallback={
                <div role="status">
                  <h1 class="dict-word">{captured()!.text}</h1>
                  <p class="dict-loading-label">{localDictionaryProblem() === "missing"
                    ? tr("这部词库未收录该词。", "This word is not in the local dictionary.")
                    : tr("无法读取本地词库，请在设置中检查文件。", "Could not read the local dictionary. Check the file in Settings.")}</p>
                </div>
              }>
                {(entry) => (
                  <>
                    <h1 class="dict-word">{entry.word}</h1>
                    <Show when={entry.local}>
                      <p class="dict-local-source">
                        <Show when={entry.local?.selected_form}>{word => <>{tr("选词 ", "Selected ")}{word()} · </>}</Show>
                        {entry.local?.title} · {tr("本地词库", "Local dictionary")}
                      </p>
                    </Show>
                    <div class="pronunciations">
                      <For each={entry.local?.recordings ?? [{ accent: "uk", key: "" }, { accent: "us", key: "" }] as const}>
                        {({ accent, key }) => {
                          const label = accent === "uk" ? tr("播放英式发音", "Play British pronunciation")
                            : accent === "us" ? tr("播放美式发音", "Play American pronunciation")
                            : tr("播放词典发音", "Play dictionary audio");
                          const phonetic = accent === "uk" ? entry.phonetic_uk
                            : accent === "us" ? entry.phonetic_us : null;
                          return (
                            <button
                              class="pronunciation"
                              classList={{ playing: speaking() === accent && audioPhase() === "playing" }}
                              aria-busy={speaking() === accent && audioPhase() === "loading"}
                              aria-pressed={speaking() === accent}
                              onClick={() => void pronounce(accent, key || undefined)}
                              title={label}
                              aria-label={label}
                            >
                              <span class="accent-label">{accent === "uk" ? tr("英", "UK")
                                : accent === "us" ? tr("美", "US") : tr("词典发音", "Dictionary audio")}</span>
                              <Show when={phonetic || !key}>
                                <span class="phonetic">{phonetic ? `/${phonetic}/` : tr("点击发音", "Play")}</span>
                              </Show>
                              <span class="sound-icon"><Icon name="sound" size={14} /></span>
                            </button>
                          );
                        }}
                      </For>
                      <Show when={entry.local && (!entry.local.recordings.length || localAudioFailed())}>
                        <button class="pronunciation" type="button" onClick={() => {
                          stopAudio();
                          void invoke("speak", { text: entry.word }).catch(() =>
                            feedback(tr("系统朗读不可用", "System speech is unavailable"), true));
                        }}>
                          <span class="sound-icon"><Icon name="sound" size={14} /></span>
                          {tr("系统朗读", "System speech")}
                        </button>
                      </Show>
                    </div>
                    <Show when={entry.local && (entry.phonetic_uk || entry.phonetic_us)}>
                      <div class="pronunciations">
                        <Show when={entry.phonetic_uk && !entry.local?.recordings.some((recording) => recording.accent === "uk")}>
                          <span class="phonetic">{tr("英", "UK")} /{entry.phonetic_uk}/</span>
                        </Show>
                        <Show when={entry.phonetic_us && !entry.local?.recordings.some((recording) => recording.accent === "us")}>
                          <span class="phonetic">{tr("美", "US")} /{entry.phonetic_us}/</span>
                        </Show>
                      </div>
                    </Show>
                    <Show when={entry.exam_types?.length}>
                      <div class="dict-exams">
                        <For each={entry.exam_types}>{(label) => <span>{label}</span>}</For>
                      </div>
                    </Show>
                    <div class="dict-senses">
                      <For each={entry.senses}>
                        {(sense) => (
                          <div class="dict-sense">
                            <span class="dict-pos">{sense.pos || tr("释义", "Definition")}</span>
                            <span classList={{ "dict-local-text": Boolean(entry.local) }}>{sense.definitions.join("；")}</span>
                          </div>
                        )}
                      </For>
                    </div>
                    <Show when={entry.local?.examples.length}>
                      <div class="dict-examples">
                        <span class="dict-pos">{tr("例句", "Examples")}</span>
                        <ul class="dict-local-text">
                          <For each={entry.local?.examples}>{(example) => <li>{example}</li>}</For>
                        </ul>
                      </div>
                    </Show>
                  </>
                )}
              </Show>
            </Show>
          </section>
        </Show>
        <Show when={notice()}>
          <div
            class="notice"
            classList={{ error: noticeError() }}
            role="status"
          >
            {!noticeError() && <Icon name="check" size={13} />}
            {notice()}
          </div>
        </Show>
      </div>
    </Show>
  );
}
function ResultActions(props: {
  text: string;
  canReplace: boolean;
  requiresVerification?: boolean;
  busy: boolean;
  onCopy: (text: string) => Promise<void>;
  onReplace: (text: string) => Promise<void>;
}) {
  return (
    <div class="result-actions" aria-label={tr("结果操作", "Result actions")}>
      <button
        class="icon-button"
        title={`${tr("复制当前结果", "Copy current result")} · ${isMac ? "⌘C" : "Ctrl+C"}`}
        aria-label={tr("复制当前结果", "Copy current result")}
        disabled={!props.text}
        onClick={() => void props.onCopy(props.text)}
      >
        <Icon name="copy" size={14} />
      </button>
      <button
        class="icon-button"
        title={
          props.canReplace
            ? props.requiresVerification
              ? tr("尝试替换原选区（先校验选中文本）", "Replace the original selection after verification")
              : tr("替换原选区", "Replace the original selection")
            : tr("原选区只读或无法确认可编辑", "The original selection is read-only or cannot be verified")
        }
        aria-label={tr("用当前结果替换原文", "Replace source with current result")}
        disabled={!props.text || !props.canReplace || props.busy}
        onClick={() => void props.onReplace(props.text)}
      >
        <Icon name="replace" size={15} />
      </button>
    </div>
  );
}
function EngineContent(props: { state?: EngineState; onRetry: () => void; children?: JSX.Element }) {
  return (
    <Show
      when={props.state?.text}
      fallback={
        <Show
          when={props.state?.status === "error"}
          fallback={
            <div class="loading-block" aria-label={tr("正在翻译", "Translating")}>
              <i />
              <i />
              <i />
            </div>
          }
        >
          <div class="error-row">
            <span>{friendlyError(props.state?.error)}</span>
            <div class="retry-actions">
              <button type="button" onClick={props.onRetry}>{tr("重新翻译", "Retry")}</button>
              {props.children}
            </div>
          </div>
        </Show>
      }
    >
      <span class="result-text">{props.state?.text}</span>
      <Show when={props.state?.status === "streaming"}>
        <span class="caret" />
      </Show>
      <Show when={props.state?.status === "error"}>
        <div class="partial-error retry-actions">
          {tr("连接中断，已保留收到的内容", "Connection interrupted; received content was kept")}
          <button type="button" onClick={props.onRetry}>{tr("重新翻译", "Retry")}</button>
        </div>
      </Show>
    </Show>
  );
}
function statusLabel(status?: EngineState["status"]) {
  if (!status) return tr("未请求", "Not requested");
  return status === "done"
    ? tr("翻译完成", "Complete")
    : status === "error"
      ? tr("暂不可用", "Unavailable")
      : status === "streaming"
        ? tr("正在生成", "Generating")
        : tr("正在翻译", "Translating");
}
function friendlyError(error = "") {
  if (error === "cooldown") return tr("此引擎连续失败，已暂停自动请求，可手动重试。", "Automatic requests paused after repeated failures. You can retry now.");
  if (error.startsWith("手动代理地址无效")) return tr("手动代理地址无效，请检查网络设置。", "Invalid manual proxy. Check Network settings.");
  if (/unsupported language pair.*youdao/i.test(error)) {
    return tr(
      "有道免 Key 接口仅支持中英互译，请切换其他引擎",
      "The keyless Youdao service only supports Chinese ↔ English. Try another engine.",
    );
  }
  if (/Youdao returned a different language direction/i.test(error)) {
    return tr(
      "有道返回了错误的语言方向，请切换其他引擎",
      "Youdao returned the wrong language direction. Try another engine.",
    );
  }
  if (error.startsWith("API ")) return localizedError(error, "Translation failed. Check credentials and quota.");
  if (error.startsWith("AI ")) {
    return /API Key|API key/.test(error)
      ? tr("请先配置 AI 密钥", "Configure an AI API key first")
      : localizedError(error, "AI translation failed");
  }
  if (/API Key|API key/.test(error)) return tr("请先配置 AI 密钥", "Configure an AI API key first");
  if (/network|dns|connect|timeout/i.test(error)) return tr("暂时无法连接翻译服务", "Could not connect to the translation service");
  return error === "empty"
    ? tr("此引擎未返回译文", "This engine returned no translation")
    : tr("此引擎暂不可用", "This engine is temporarily unavailable");
}
function captureDescription(p: CapturedPayload) {
  const method =
    p.source.kind === "uia"
      ? tr("直接读取选中文本，未使用剪贴板", "Selected text was read directly without using the clipboard")
      : p.source.restored
        ? tr("已读取选区并恢复原剪贴板", "The selection was read and the original clipboard was restored")
        : tr("通过剪贴板读取选中文本", "Selected text was read through the clipboard");
  return `${method}${p.target_exe ? ` · ${p.target_exe}` : ""}`;
}
function measureNaturalHeight(popup?: HTMLDivElement): number {
  if (!popup?.clientWidth) return 0;
  const probe = document.createElement("div");
  probe.style.cssText = `position:fixed;left:-10000px;top:0;width:${popup.offsetWidth}px;visibility:hidden;pointer-events:none;contain:layout style`;
  const clone = popup.cloneNode(true) as HTMLDivElement;
  clone.classList.add("measurement-probe");
  probe.appendChild(clone);
  document.body.appendChild(probe);
  const height = clone.getBoundingClientRect().height;
  probe.remove();
  const style = getComputedStyle(document.getElementById("root")!);
  return Math.ceil(
    height + parseFloat(style.paddingTop) + parseFloat(style.paddingBottom) + 2,
  );
}
