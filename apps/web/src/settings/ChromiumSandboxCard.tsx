// Settings › Security & System on Linux: shown only while this app runs without Chromium's sandbox, with the one step that
// turns it back on.
import { useSyncExternalStore } from "react";
import { useCopyFeedback, writeClipboardText } from "../bot-home/useCopyFeedback.ts";
import { TriangleAlertIcon } from "../components/solar/index.tsx";
import "../i18n/groups/desktopSandbox.ts";
import { useWebT } from "../i18n/index.ts";
import { INK, MUTED, text } from "../providers/ui.tsx";
import {
  chromiumSandboxStatusSnapshot,
  subscribeChromiumSandboxStatus,
  type ChromiumSandboxStatus,
} from "./chromiumSandboxStatus.ts";
import { CARD_STYLE, MONO_TEXT, SECONDARY_BUTTON, SUBTLE_BOX_STYLE } from "./projects/styles.tsx";

function stepKey(status: ChromiumSandboxStatus) {
  if (status.helper === "ready") return "desktop.sandbox.ready";
  if (status.helper === "blocked") return "desktop.sandbox.blocked";
  if (status.fixCommand === null) return "desktop.sandbox.missing";
  return status.lostInUpdate ? "desktop.sandbox.lostInUpdate" : "desktop.sandbox.notSetUp";
}

export function ChromiumSandboxCard() {
  const t = useWebT();
  const copy = useCopyFeedback();
  const status = useSyncExternalStore(subscribeChromiumSandboxStatus, chromiumSandboxStatusSnapshot, () => null);
  if (status === null || status.sandboxed) return null;
  const { fixCommand } = status;
  return (
    <section id="chromium-sandbox" data-chromium-sandbox="" aria-labelledby="chromium-sandbox-title" style={{ ...CARD_STYLE, gap: 10 }}>
      <div style={{ alignItems: "flex-start", display: "flex", gap: 10 }}>
        <TriangleAlertIcon aria-hidden="true" className="mt-0.5 size-4 shrink-0" style={{ color: "var(--signal-warning)" }} />
        <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
          <h2 id="chromium-sandbox-title" style={{ ...text(14, INK, 600), margin: 0 }}>{t("desktop.sandbox.title")}</h2>
          <p style={{ ...text(13, MUTED), margin: 0 }}>{t("desktop.sandbox.description")}</p>
          <p style={{ ...text(13, INK), margin: 0 }}>{t(stepKey(status))}</p>
        </div>
      </div>
      {fixCommand !== null ? (
        <div style={{ ...SUBTLE_BOX_STYLE, alignItems: "center", flexDirection: "row", justifyContent: "space-between", gap: 12 }}>
          <code style={{ ...text(12, INK), ...MONO_TEXT, minWidth: 0, userSelect: "all" }}>{fixCommand}</code>
          <button type="button" aria-live="polite" onClick={() => copy.run(() => writeClipboardText(fixCommand))} style={SECONDARY_BUTTON}>
            {t(copy.state === "copied" ? "botHome.copied" : copy.state === "failed" ? "botHome.copyFailed" : "botHome.copy")}
          </button>
        </div>
      ) : null}
    </section>
  );
}
