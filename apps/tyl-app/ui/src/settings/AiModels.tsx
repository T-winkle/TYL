import { createSignal, onCleanup, onMount, Show } from "solid-js";
import { invoke } from "@tauri-apps/api/core";
import { Icon } from "../shared/Icon";
import { localizedError, tr } from "../shared/i18n";

export interface AiModel {
  id: string;
  name: string;
  base_url: string;
  api_key: string;
  model: string;
}

export type AiModelEdit = { action: "save"; model: AiModel } | { action: "remove"; id: string };
export type AiModelUpdate = { models: AiModel[]; engines: string[] };

export const modelLabel = (model: AiModel) =>
  model.name.trim() || model.model.trim() || tr("未命名引擎", "Untitled engine");

function validAddress(value: string) {
  if (!/^https?:\/\//i.test(value.trim())) return false;
  try {
    const url = new URL(value.trim());
    return Boolean(url.hostname && !url.username && !url.password);
  } catch {
    return false;
  }
}

export const modelReady = (model: AiModel) =>
  Boolean(model.model.trim() && validAddress(model.base_url) && model.api_key.trim());

export function newModel(): AiModel {
  const suffix = Array.from(crypto.getRandomValues(new Uint8Array(16)), (value) =>
    value.toString(16).padStart(2, "0"),
  ).join("");
  return { id: `llm:${suffix}`, name: "", base_url: "https://api.openai.com/v1", api_key: "", model: "" };
}

export function AiModelDialog(props: {
  initial: AiModel;
  existing: boolean;
  onUpdate: (edit: AiModelEdit) => Promise<void>;
  onClose: () => void;
}) {
  const [draft, setDraft] = createSignal({ ...props.initial });
  const [showKey, setShowKey] = createSignal(false);
  const [testing, setTesting] = createSignal(false);
  const [result, setResult] = createSignal<{ text: string; error: boolean }>();
  const [validating, setValidating] = createSignal(false);
  const [saving, setSaving] = createSignal(false);
  const [saveError, setSaveError] = createSignal("");
  let dialog!: HTMLDialogElement;
  let connectionRevision = 0;
  onMount(() => dialog.showModal());
  onCleanup(() => { connectionRevision++; });
  const close = () => {
    if (saving()) return;
    dialog.close();
    props.onClose();
  };

  const patch = (key: "name" | "base_url" | "api_key" | "model", value: string) => {
    if (key !== "name") {
      connectionRevision++;
      setResult(undefined);
    }
    setDraft((prev) => ({ ...prev, [key]: value }));
    setSaveError("");
  };
  const valid = () => {
    setValidating(true);
    const ready = modelReady(draft());
    if (!ready) dialog.querySelector<HTMLInputElement>("input[aria-invalid='true']")?.focus();
    return ready;
  };
  const modelError = () => validating() && !draft().model.trim();
  const urlError = () => validating() && !validAddress(draft().base_url);
  const keyError = () => validating() && !draft().api_key.trim();
  const changed = () => (["name", "base_url", "api_key", "model"] as const)
    .some((key) => draft()[key] !== props.initial[key]);
  const reportTest = (revision: number, feedback: { text: string; error: boolean }) => {
    if (revision !== connectionRevision) return;
    setResult(feedback);
    dialog.querySelector(".connection-result")?.scrollIntoView({ block: "nearest" });
  };
  const test = async () => {
    if (testing() || !valid()) return;
    const { base_url, api_key, model } = draft();
    const revision = connectionRevision;
    setTesting(true);
    setResult(undefined);
    try {
      const ms = await invoke<number>("test_llm", { config: { base_url, api_key, model } });
      reportTest(revision, {
        text: `${tr("连接成功，已收到译文", "Connected and received a translation")} (${(ms / 1000).toFixed(1)} ${tr("秒", "s")})`,
        error: false,
      });
    } catch (error) {
      reportTest(revision, { text: localizedError(error, "Could not connect to the AI provider"), error: true });
    } finally {
      setTesting(false);
    }
  };
  const save = async () => {
    if (saving() || !valid()) return;
    setSaving(true);
    setSaveError("");
    try {
      await props.onUpdate({ action: "save", model: draft() });
    } catch (error) {
      setSaveError(localizedError(error, "Could not save this AI engine"));
      return;
    } finally { setSaving(false); }
    close();
  };

  return (
    <dialog ref={dialog} class="model-dialog" aria-labelledby="model-dialog-title"
      onCancel={(event) => { event.preventDefault(); close(); }}>
      <form class="model-form" noValidate onSubmit={(event) => {
        event.preventDefault();
        if (!props.existing || changed()) void save();
      }}>
        <header class="model-head">
          <div class="model-heading-copy">
            <span class="model-heading-icon"><Icon name="ai" size={19} /></span>
            <div>
              <h2 id="model-dialog-title">{props.existing ? tr("编辑 AI 引擎", "Edit AI engine") : tr("添加 AI 引擎", "Add AI engine")}</h2>
              <div class="model-subtitle">{tr("OpenAI 兼容接口", "OpenAI-compatible endpoint")}</div>
            </div>
          </div>
          <button type="button" class="icon-btn model-close" aria-label={tr("关闭引擎配置", "Close engine settings")} disabled={saving()} onClick={close}>
            <Icon name="close" />
          </button>
        </header>
        <div class="model-body">
          <div class="ai-fields">
            <label class="field">
              <span class="field-label">{tr("显示名称", "Display name")}</span>
              <input class="input" type="text" maxLength={60} value={draft().name} autofocus
                placeholder={tr("不填则使用模型 ID", "Defaults to model ID")}
                onInput={(e) => patch("name", e.currentTarget.value)} />
            </label>
            <div class="field">
              <label class="field-label" for="model-id">{tr("模型 ID", "Model ID")}</label>
              <input id="model-id" class="input" type="text" value={draft().model} placeholder="deepseek-chat / gpt-4o-mini"
                aria-invalid={modelError()} aria-describedby={modelError() ? "model-id-error" : undefined}
                spellcheck={false} onInput={(e) => patch("model", e.currentTarget.value)} />
              <Show when={modelError()}><span class="model-error" id="model-id-error">{tr("请输入模型 ID。", "Enter a model ID.")}</span></Show>
            </div>
          </div>
          <div class="field">
            <label class="field-label" for="model-base-url">Base URL</label>
            <input id="model-base-url" class="input" type="text" value={draft().base_url} placeholder="https://api.deepseek.com/v1"
              aria-invalid={urlError()} aria-describedby={urlError() ? "model-url-error" : "model-url-hint"}
              spellcheck={false} onInput={(e) => patch("base_url", e.currentTarget.value)} />
            <Show when={urlError()} fallback={
              <span class="hint" id="model-url-hint">{tr("支持 Base URL 或完整 /chat/completions 地址。", "Supports a Base URL or a complete /chat/completions endpoint.")}</span>
            }><span class="model-error" id="model-url-error">{tr("请输入不含账号密码的 HTTP(S) 地址。", "Enter an HTTP(S) URL without embedded credentials.")}</span></Show>
          </div>
          <div class="field">
            <label class="field-label" for="llm-api-key">API Key</label>
            <div class="secret-input">
              <input id="llm-api-key" class="input" type={showKey() ? "text" : "password"} autocomplete="off"
                spellcheck={false} placeholder="sk-••••••••" value={draft().api_key}
                aria-invalid={keyError()} aria-describedby={keyError() ? "model-key-error" : undefined}
                onInput={(e) => patch("api_key", e.currentTarget.value)} />
              <button type="button" class="secret-toggle" aria-pressed={showKey()}
                aria-label={showKey() ? tr("隐藏 API Key", "Hide API Key") : tr("显示 API Key", "Show API Key")}
                title={showKey() ? tr("隐藏 API Key", "Hide API Key") : tr("显示 API Key", "Show API Key")}
                onClick={() => setShowKey(!showKey())}>
                <Icon name={showKey() ? "eyeOff" : "eye"} size={18} />
              </button>
            </div>
            <Show when={keyError()}><span class="model-error" id="model-key-error">{tr("请输入 API Key。", "Enter an API key.")}</span></Show>
          </div>
          <div class="model-meta">
            <div class="connection-result" classList={{ error: result()?.error, success: result()?.error === false }} role="status">
              <Show when={!testing()}><span class="connection-dot" aria-hidden="true" /></Show>
              {result()?.text ?? (testing() ? "" : tr("未测试连接", "Connection not tested"))}
            </div>
            <span class="model-auto-enable">{props.existing
              ? tr("仅保存此引擎的配置", "Saves only this engine")
              : tr("保存即启用，无需再点「保存更改」", "Enabled immediately. No separate save needed.")}</span>
          </div>
          <Show when={saveError()}><p class="model-error" role="alert">{saveError()}</p></Show>
        </div>
        <footer class="model-footer">
          <button type="button" class="test-connection model-test" disabled={testing() || saving()}
            title={tr("发送固定短句，可能消耗少量额度；不保存设置。", "Sends a fixed sample using API credit without saving settings.")}
            onClick={() => void test()}>
            {testing() ? tr("正在测试…", "Testing…") : tr("测试连接", "Test connection")}
          </button>
          <div class="model-actions">
            <button type="button" class="model-cancel" disabled={saving()} onClick={close}>{tr("取消", "Cancel")}</button>
            <button class="primary" type="submit" disabled={saving() || (props.existing && !changed())}>
              {saving() ? tr("保存中…", "Saving…") : tr("保存引擎", "Save engine")}
            </button>
          </div>
        </footer>
      </form>
    </dialog>
  );
}

export function DeleteAiModelDialog(props: {
  model: AiModel;
  onUpdate: (edit: AiModelEdit) => Promise<void>;
  onClose: () => void;
}) {
  const [deleting, setDeleting] = createSignal(false);
  const [error, setError] = createSignal("");
  let dialog!: HTMLDialogElement;
  onMount(() => dialog.showModal());
  const close = () => {
    if (deleting()) return;
    dialog.close();
    props.onClose();
  };
  const remove = async () => {
    if (deleting()) return;
    setDeleting(true);
    setError("");
    try {
      await props.onUpdate({ action: "remove", id: props.model.id });
    } catch (error) {
      setError(localizedError(error, "Could not delete this AI engine"));
      return;
    } finally { setDeleting(false); }
    close();
  };
  return (
    <dialog ref={dialog} class="model-dialog delete-model-dialog" aria-labelledby="delete-model-title"
      aria-describedby="delete-model-detail" onCancel={(event) => { event.preventDefault(); close(); }}>
      <div class="model-form">
        <header class="model-head">
          <div class="model-heading-copy">
            <span class="model-heading-icon is-danger"><Icon name="trash" size={18} /></span>
            <h2 id="delete-model-title">{tr("删除 AI 引擎？", "Delete AI engine?")}</h2>
          </div>
        </header>
        <div class="model-body">
          <p id="delete-model-detail">
            <strong>{modelLabel(props.model)}</strong>{tr(" 将从列表中移除，连接配置也会删除。", " will be removed from the list, along with its connection settings.")}
          </p>
          <Show when={error()}><p class="model-error" role="alert">{error()}</p></Show>
        </div>
        <footer class="model-footer">
          <div class="model-actions">
            <button class="model-cancel" type="button" autofocus disabled={deleting()} onClick={close}>{tr("取消", "Cancel")}</button>
            <button class="test-connection model-danger" type="button" disabled={deleting()} onClick={() => void remove()}>
              {deleting() ? tr("正在删除…", "Deleting…") : tr("确认删除", "Delete engine")}
            </button>
          </div>
        </footer>
      </div>
    </dialog>
  );
}
