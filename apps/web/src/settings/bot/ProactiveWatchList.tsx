// What the main bot looks out for: words in the channels it reads, or news at a web address. Rules change one by one
// through their own actions, so an old copy of the settings can never bring a removed rule back.
import { useState, type CSSProperties, type ReactNode } from "react";
import type { ProactiveAction, ProactiveBotSettings, ProactiveWatchRule } from "@goat2/contracts-rs";
import { HintTooltip } from "../../HintTooltip.tsx";
import { useWebLocale, useWebT } from "../../i18n/index.ts";
import { Button } from "../../providers/ui.tsx";
import { useImeSafeFormProps } from "../../ui-state/imeForm.ts";
import { uiDateTimeFormat } from "../../uiDateTime.ts";
import { unsavedDraftAttr } from "../slackSettingsStyles.ts";

type AddWatch = Extract<ProactiveAction, { action: "add_watch" }>;

/** Words separated by commas, with at most one web address among them. Null when there is nothing to add. */
export function parseWatch(draft: string): Pick<AddWatch, "terms" | "url"> | null {
  // Only a comma separates, so a phrase stays one entry.
  const parts = [...new Set(draft.split(/[,，、]/u).map((part) => part.trim()).filter((part) => part !== ""))];
  const url = parts.find((part) => /^https?:\/\//iu.test(part));
  const terms = parts.filter((part) => part !== url);
  if (parts.length === 0) return null;
  return url === undefined ? { terms } : { terms, url };
}

/** The end of a day the person picked, on this machine's clock. */
function endOfDay(day: string): number | undefined {
  const at = new Date(day + "T23:59:59").getTime();
  return Number.isNaN(at) ? undefined : at;
}

/** The address without its query, which can hold something private. */
function shownAddress(url: string): string {
  try {
    const { host, pathname } = new URL(url);
    return host + pathname.replace(/\/+$/u, "");
  } catch {
    return url;
  }
}

function labelOf(rule: ProactiveWatchRule): string {
  const words = rule.terms.join(", ");
  if (rule.url === undefined) return words;
  const address = shownAddress(rule.url);
  return words === "" ? address : address + " (" + words + ")";
}

export function ProactiveWatchList({ settings, disabled, now, inputStyle, onAction }: {
  readonly settings: ProactiveBotSettings;
  readonly disabled: boolean;
  readonly now: Date;
  readonly inputStyle: CSSProperties;
  /** Runs an action; false when nothing was changed. */
  readonly onAction: (action: ProactiveAction) => Promise<boolean>;
}): ReactNode {
  const tr = useWebT();
  const locale = useWebLocale();
  const imeForm = useImeSafeFormProps();
  const [draft, setDraft] = useState("");
  const [end, setEnd] = useState("");
  const rules = settings.sources.watches ?? [];
  const added = parseWatch(draft);

  const submit = async () => {
    if (disabled || added === null) return;
    const expiresAtMs = end === "" ? undefined : endOfDay(end);
    if (await onAction({ action: "add_watch", ...added, ...(expiresAtMs === undefined ? {} : { expiresAtMs }) })) {
      setDraft("");
      setEnd("");
    }
  };

  const noteOf = (rule: ProactiveWatchRule) => {
    const notes: string[] = [];
    if (rule.muted) notes.push(tr("settings.bot.proactive.channels.muted"));
    if (rule.expiresAtMs !== undefined) {
      const date = uiDateTimeFormat({ day: "numeric", month: "short", year: "numeric" }, locale).format(rule.expiresAtMs);
      notes.push(tr(rule.expiresAtMs <= now.getTime() ? "settings.bot.proactive.watches.ended" : "settings.bot.proactive.watches.ends", { date }));
    }
    return notes.join(" · ");
  };

  return (
    <div
      data-proactive-watches=""
      data-settings-unsaved-draft={unsavedDraftAttr(draft !== "", end !== "")}
      style={{ display: "flex", flexDirection: "column", gap: 8 }}
    >
      <div style={{ display: "flex", flexDirection: "column", gap: 2 }}>
        <span style={{ color: "var(--fg-primary)", fontSize: 13 }}>{tr("settings.bot.proactive.watches.title")}</span>
        <span style={{ color: "var(--fg-muted)", fontSize: 12, lineHeight: "17px" }}>
          {tr("settings.bot.proactive.watches.description")}
        </span>
      </div>
      {rules.length > 0 ? (
        <ul style={{ display: "flex", flexDirection: "column", gap: 6, listStyle: "none", margin: 0, padding: 0 }}>
          {rules.map((rule) => {
            const label = labelOf(rule);
            const note = noteOf(rule);
            const quiet = rule.muted || (rule.expiresAtMs !== undefined && rule.expiresAtMs <= now.getTime());
            return (
              <li key={rule.id} data-proactive-watch={rule.id} style={{ alignItems: "center", display: "flex", gap: 8, minHeight: 28 }}>
                <span style={{ alignItems: "baseline", display: "flex", flex: "1 1 auto", gap: 8, minWidth: 0 }}>
                  <HintTooltip label={label} describe>
                    <span style={{ color: quiet ? "var(--fg-muted)" : "var(--fg-primary)", fontSize: 13, lineHeight: "18px", overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
                      {label}
                    </span>
                  </HintTooltip>
                  {note === "" ? null : (
                    <span style={{ color: "var(--fg-muted)", flexShrink: 0, fontSize: 12, lineHeight: "17px" }}>{note}</span>
                  )}
                </span>
                <Button
                  disabled={disabled}
                  label={tr(rule.muted ? "settings.bot.proactive.channels.unmuteNamed" : "settings.bot.proactive.channels.muteNamed", { name: label })}
                  onClick={() => void onAction({ action: "set_watch_muted", watchId: rule.id, muted: !rule.muted })}
                >
                  {tr(rule.muted ? "settings.bot.proactive.unmute" : "settings.bot.proactive.channels.mute")}
                </Button>
                <Button
                  disabled={disabled}
                  label={tr("settings.bot.proactive.channels.removeNamed", { name: label })}
                  onClick={() => void onAction({ action: "remove_watch", watchId: rule.id })}
                >
                  {tr("settings.bot.proactive.channels.remove")}
                </Button>
              </li>
            );
          })}
        </ul>
      ) : null}
      <form
        {...imeForm}
        style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 8 }}
        onSubmit={(event) => {
          event.preventDefault();
          void submit();
        }}
      >
        <input
          type="text"
          autoComplete="off"
          aria-label={tr("settings.bot.proactive.watches.inputLabel")}
          data-proactive-watch-input=""
          value={draft}
          placeholder={tr("settings.bot.proactive.watches.placeholder")}
          disabled={disabled}
          onChange={(event) => setDraft(event.currentTarget.value)}
          style={{ ...inputStyle, flex: "1 1 220px", minWidth: 0 }}
        />
        <HintTooltip label={tr("settings.bot.proactive.watches.endLabel")}>
          <input
            type="date"
            aria-label={tr("settings.bot.proactive.watches.endLabel")}
            data-proactive-watch-end=""
            value={end}
            disabled={disabled}
            onChange={(event) => setEnd(event.currentTarget.value)}
            style={inputStyle}
          />
        </HintTooltip>
        <Button disabled={disabled || added === null} onClick={() => void submit()}>
          {tr("settings.bot.proactive.channels.add")}
        </Button>
      </form>
    </div>
  );
}
