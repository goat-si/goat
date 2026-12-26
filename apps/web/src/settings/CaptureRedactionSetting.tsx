// Settings > Browser > Agent browser: where browser captures hide passwords and secrets (browserCaptureRedaction). A
// person-only host setting; turning it off asks first, turning it back on does not.
import { useId } from "react";
import type { BrowserCaptureRedaction } from "@goat2/contracts-rs";
import { confirmWithDialogFallback } from "../confirmDialog.ts";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { FAINT, INK, MUTED, text } from "../providers/ui.tsx";
import { disabledStyle } from "./projects/styles.tsx";

const MODES: ReadonlyArray<{ readonly mode: BrowserCaptureRedaction; readonly label: WebTranslationKey; readonly hint: WebTranslationKey }> = [
  { mode: "all", label: "settings.computerUse.browser.capture.all", hint: "settings.computerUse.browser.capture.allHint" },
  { mode: "skip-localhost", label: "settings.computerUse.browser.capture.skip", hint: "settings.computerUse.browser.capture.skipHint" },
  { mode: "off", label: "settings.computerUse.browser.capture.off", hint: "settings.computerUse.browser.capture.offHint" },
];

export interface CaptureRedactionSettingProps {
  /** null: the machine's GOAT does not have the setting yet, or its settings are not loaded. */
  readonly mode: BrowserCaptureRedaction | null;
  readonly unsupported: boolean;
  readonly disabled: boolean;
  readonly onChange: (mode: BrowserCaptureRedaction) => void;
}

export function CaptureRedactionSetting({ mode, unsupported, disabled, onChange }: CaptureRedactionSettingProps) {
  const t = useWebT();
  const id = useId();
  const locked = disabled || unsupported;

  const choose = async (next: BrowserCaptureRedaction) => {
    if (locked || next === mode) return;
    if (next === "off") {
      const confirmed = await confirmWithDialogFallback(t("settings.computerUse.browser.capture.confirm"), {
        variant: "destructive",
        initialFocus: "cancel",
        labels: { confirm: t("settings.computerUse.browser.capture.confirmAction") },
      });
      if (!confirmed) return;
    }
    onChange(next);
  };

  return (
    <div id="agent-browser-capture" tabIndex={-1} data-agent-browser-capture="" style={{ display: "flex", flexDirection: "column", gap: 10, borderTop: "1px solid var(--border-subtle, var(--goat2-line, #F0F0F0))", paddingTop: 14 }}>
      <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
        <span id={id + "-title"} style={text(13, INK, 500)}>{t("settings.computerUse.browser.capture.title")}</span>
        <span id={id + "-description"} style={text(12, MUTED)}>{t("settings.computerUse.browser.capture.description")}</span>
      </div>
      <div role="radiogroup" aria-labelledby={id + "-title"} aria-describedby={id + "-description"} style={{ display: "flex", flexDirection: "column", gap: 10 }}>
        {MODES.map((option) => (
          <label key={option.mode} style={{ display: "flex", alignItems: "flex-start", gap: 10, cursor: locked ? "default" : "pointer", ...disabledStyle(locked) }}>
            <input
              type="radio"
              name={id}
              value={option.mode}
              checked={mode === option.mode}
              disabled={locked}
              aria-describedby={id + "-" + option.mode}
              onChange={() => void choose(option.mode)}
              style={{ accentColor: INK, margin: "2px 0 0", flexShrink: 0 }}
            />
            <span style={{ display: "flex", flexDirection: "column", gap: 2, minWidth: 0 }}>
              <span style={text(13, INK)}>{t(option.label)}</span>
              <span id={id + "-" + option.mode} style={text(12, MUTED)}>{t(option.hint)}</span>
            </span>
          </label>
        ))}
      </div>
      <p style={{ ...text(12, FAINT), margin: 0 }}>
        {t(unsupported ? "settings.computerUse.browser.capture.unsupported" : "settings.computerUse.browser.capture.always")}
      </p>
    </div>
  );
}
