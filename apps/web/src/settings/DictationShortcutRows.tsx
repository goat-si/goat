import { useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { parseKeybindingShortcut } from "@goat2/client/keybinding-shortcut";
import { isMacPlatform } from "@goat2/client/runtime/shared/keybindings";
import { keybindingFromKeyboardEvent } from "../components/settings/KeybindingsSettings.logic";
import { useWebT } from "../i18n/index.ts";
import { formatShortcutLabel } from "../keybindings";
import { useResolvedKeybindings } from "../keybindingsStore";
import { INK, MUTED, text } from "../providers/ui.tsx";
import { defaultDictationShortcut, dictationKeyEvent, dictationShortcut, typesWithAltGr } from "../voice/dictationShortcut.ts";
import type { VoicePreferences } from "../voice/voicePreferences.ts";
import { dictationShortcutProblem, type DictationShortcutProblem } from "./dictationShortcutRules.ts";
import { DANGER_TEXT, MONO_TEXT, SECONDARY_BUTTON, SELECT_STYLE, SettingRow, disabledStyle } from "./projects/styles.tsx";

interface DictationShortcutRowsProps {
  readonly shortcut: string | null;
  readonly mode: VoicePreferences["shortcutMode"];
  readonly onChange: (patch: Partial<VoicePreferences>) => void;
}

const PROBLEM_KEYS = {
  modifier: "settings.voice.shortcutNeedsModifier",
  reserved: "settings.voice.shortcutReserved",
  taken: "settings.voice.shortcutTaken",
} as const;
const MODIFIER_KEYS: ReadonlySet<string> = new Set(["Control", "Shift", "Alt", "Meta", "AltGraph"]);

/** The modifiers held so far, as the finished shortcut will write them. */
function heldModifiers(event: ReactKeyboardEvent, mac: boolean): string {
  const parts = [
    event.ctrlKey ? (mac ? "⌃" : "Ctrl+") : "",
    event.altKey ? (mac ? "⌥" : "Alt+") : "",
    event.shiftKey ? (mac ? "⇧" : "Shift+") : "",
    event.metaKey && mac ? "⌘" : "",
  ].join("");
  return parts === "" ? "" : parts + "…";
}

export function DictationShortcutRows({ shortcut, mode, onChange }: DictationShortcutRowsProps) {
  const t = useWebT();
  const platform = navigator.platform;
  const keybindings = useResolvedKeybindings();
  const recorder = useRef<HTMLButtonElement>(null);
  const capturedCode = useRef<string | null>(null);
  const [recording, setRecording] = useState(false);
  const [held, setHeld] = useState("");
  const [refused, setRefused] = useState<{ readonly problem: DictationShortcutProblem; readonly label: string } | null>(null);

  const current = dictationShortcut(shortcut, platform);
  const label = current === null ? "" : formatShortcutLabel(current, platform);
  // A command moved onto the saved shortcut later shows up here too.
  const currentProblem = current === null ? null : dictationShortcutProblem(current, keybindings, platform);
  const problem = refused ?? (recording || currentProblem === null ? null : { problem: currentProblem, label });

  const finish = () => {
    setRecording(false);
    setHeld("");
  };
  const capture = (event: ReactKeyboardEvent<HTMLButtonElement>) => {
    if (!recording) return;
    const pressed = dictationKeyEvent(event.nativeEvent);
    const bare = !event.ctrlKey && !event.altKey && !event.metaKey && !event.shiftKey;
    if (pressed.key === "Tab" && !event.ctrlKey && !event.altKey && !event.metaKey) return;
    event.preventDefault();
    event.stopPropagation();
    if (event.repeat) return;
    if (MODIFIER_KEYS.has(pressed.key)) {
      setHeld(heldModifiers(event, isMacPlatform(platform)));
      return;
    }
    capturedCode.current = pressed.code;
    if (pressed.key === "Escape" && bare) {
      setRefused(null);
      finish();
      return;
    }
    const recorded = keybindingFromKeyboardEvent(pressed, platform, { layoutCharacter: true });
    const next = recorded === null ? null : parseKeybindingShortcut(recorded);
    const nextProblem = next === null || typesWithAltGr(event.nativeEvent, platform) ? "reserved" : dictationShortcutProblem(next, keybindings, platform);
    setHeld("");
    if (nextProblem !== null) {
      setRefused({ problem: nextProblem, label: next === null ? pressed.key : formatShortcutLabel(next, platform) });
      return;
    }
    setRefused(null);
    finish();
    onChange({ shortcut: recorded === defaultDictationShortcut(platform) ? null : recorded });
  };

  return (
    <>
      <div style={{ display: "flex", flexDirection: "column", gap: 8 }}>
        <SettingRow label={t("settings.voice.pushToTalkShortcutLabel")} description={t("settings.voice.shortcutHint")}>
          <button
            type="button"
            data-voice-shortcut-reset=""
            disabled={shortcut === null}
            onClick={() => {
              recorder.current?.focus();
              setRefused(null);
              finish();
              onChange({ shortcut: null });
            }}
            style={{ ...SECONDARY_BUTTON, ...disabledStyle(shortcut === null) }}
          >
            {t("settings.voice.shortcutReset")}
          </button>
          <button
            ref={recorder}
            type="button"
            data-voice-ptt-shortcut=""
            aria-label={recording ? t("settings.voice.shortcutRecording") : t("settings.voice.shortcutChange", { shortcut: label })}
            aria-pressed={recording}
            {...(recording ? { "data-keybinding-capture": "" } : {})}
            onClick={(event) => {
              // Safari does not focus a clicked button, and the keys go to the focused one.
              event.currentTarget.focus();
              setRefused(null);
              setRecording(true);
            }}
            onKeyDown={capture}
            onKeyUp={(event) => {
              if (recording) setHeld(heldModifiers(event, isMacPlatform(platform)));
              // Releasing Space would press the button again.
              if (recording || capturedCode.current === event.code) event.preventDefault();
              if (capturedCode.current === event.code) capturedCode.current = null;
            }}
            onBlur={() => {
              setRefused(null);
              finish();
            }}
            style={{ ...SECONDARY_BUTTON, ...text(12, recording ? MUTED : INK, 500), ...(recording && held === "" ? {} : MONO_TEXT), minWidth: 132, textAlign: "center" }}
          >
            {recording ? held || t("settings.voice.shortcutRecording") : label}
          </button>
        </SettingRow>
        {problem === null ? null : (
          <div role="alert" data-voice-shortcut-problem="" style={{ ...text(12, DANGER_TEXT), overflowWrap: "anywhere" }}>
            {t(PROBLEM_KEYS[problem.problem], { shortcut: problem.label, keys: isMacPlatform(platform) ? "⌃ / ⌘" : "Ctrl / Alt" })}
          </div>
        )}
      </div>
      <SettingRow label={t("settings.voice.shortcutModeLabel")} description={t("settings.voice.shortcutModeDescription")}>
        <select
          aria-label={t("settings.voice.shortcutModeLabel")}
          data-voice-shortcut-mode=""
          value={mode}
          onChange={(event) => onChange({ shortcutMode: event.target.value === "toggle" ? "toggle" : "hold" })}
          style={SELECT_STYLE}
        >
          <option value="hold">{t("settings.voice.shortcutModeHold")}</option>
          <option value="toggle">{t("settings.voice.shortcutModeToggle")}</option>
        </select>
      </SettingRow>
    </>
  );
}
