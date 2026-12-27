import { invoke } from "@tauri-apps/api/core";
import { Show } from "solid-js";
import { locale, localizedError, tr } from "./i18n";

export function MacAccessibilityHelp(props: { onError: (message: string) => void; onRecheck?: () => void }) {
  const open = (reveal: boolean) => {
    void invoke("open_accessibility_settings", { reveal, language: locale() }).catch((error) =>
      props.onError(localizedError(error, reveal ? "Could not show TYL in Finder" : "Could not open Accessibility settings")));
  };
  return (
    <>
      <span>{tr(
        "在「辅助功能」中启用 TYL 以读取选区。若未列出，请将浮窗中的图标拖入列表。",
        "Enable TYL in Accessibility to read selected text. If missing, drag the icon from the floating window into the list.",
      )}</span>
      <div class="capture-actions">
        <button class="test-connection" type="button" onClick={() => open(false)}>
          {tr("打开辅助功能设置", "Open Accessibility Settings")}
        </button>
        <button class="test-connection" type="button" onClick={() => open(true)}>
          {tr("在访达中显示 TYL", "Show TYL in Finder")}
        </button>
        <Show when={props.onRecheck}>
          <button class="test-connection" type="button" onClick={() => props.onRecheck?.()}>
            {tr("重新检查", "Check again")}
          </button>
        </Show>
      </div>
      <details>
        <summary>{tr("已开启但仍无法使用？", "Already enabled but still not working?")}</summary>
        {tr(
          "更新或移动应用后，请移除旧条目，再拖入浮窗里的 TYL 并开启。",
          "Remove the old entry, drag TYL back into the list and turn it on.",
        )}
      </details>
    </>
  );
}
