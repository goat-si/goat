import type { PullRequestWatchPolicy, PullRequestWatchWakeMode } from "@goat2/contracts-rs";
import { HostErrorText } from "../i18n/HostErrorText";
import { useWebT } from "../i18n/index.ts";
import { MUTED, text } from "../providers/ui.tsx";
import { CARD_STYLE, CardHeader, INPUT_STYLE, SELECT_STYLE, SettingRow, disabledStyle } from "./projects/styles.tsx";

export const DEFAULT_WATCH_POLICY: PullRequestWatchPolicy = {
  checksFailed: "react", checksPassed: "react", humanRemarks: "react", botRemarks: "ignore",
  allowedBotLogins: [], conflicts: "react", conflictMaxIdleDays: 3,
};

type ModeKey = "checksFailed" | "checksPassed" | "humanRemarks" | "botRemarks" | "conflicts";

export function PullRequestWatchPolicyCard({ value, disabled, unsupported = false, save, error }: {
  readonly value: PullRequestWatchPolicy;
  readonly disabled: boolean;
  readonly unsupported?: boolean;
  readonly save: (value: PullRequestWatchPolicy) => void;
  readonly error: string | null;
}) {
  const t = useWebT();
  const rows: ReadonlyArray<{ key: ModeKey; label: string }> = [
    { key: "checksFailed", label: t("settings.sourceControl.watchChecksFailed") },
    { key: "checksPassed", label: t("settings.sourceControl.watchChecksPassed") },
    { key: "humanRemarks", label: t("settings.sourceControl.watchHumanRemarks") },
    { key: "botRemarks", label: t("settings.sourceControl.watchBotRemarks") },
    { key: "conflicts", label: t("settings.sourceControl.watchConflicts") },
  ];
  return (
    <section aria-label={t("settings.sourceControl.watchTitle")} style={CARD_STYLE} data-watch-policy="">
      <CardHeader title={t("settings.sourceControl.watchTitle")} description={t("settings.sourceControl.watchDescription")} />
      {rows.map(({ key, label }, index) => (
        <SettingRow key={key} first={index === 0} label={label}>
          <select aria-label={label} disabled={disabled} style={{ ...SELECT_STYLE, ...disabledStyle(disabled) }} value={value[key]}
            onChange={(event) => save({ ...value, [key]: event.currentTarget.value as PullRequestWatchWakeMode })}>
            <option value="react">{t("settings.sourceControl.watchReact")}</option>
            <option value="keep_as_context">{t("settings.sourceControl.watchContext")}</option>
            <option value="ignore">{t("settings.sourceControl.watchIgnore")}</option>
          </select>
        </SettingRow>
      ))}
      <SettingRow label={t("settings.sourceControl.watchAllowedBots")} description={t("settings.sourceControl.watchAllowedBotsHint")}>
        <input key={value.allowedBotLogins.join(",")} aria-label={t("settings.sourceControl.watchAllowedBots")} disabled={disabled}
          style={{ ...INPUT_STYLE, width: 200, ...disabledStyle(disabled) }} defaultValue={value.allowedBotLogins.join(", ")}
          onBlur={(event) => {
            const allowedBotLogins = event.currentTarget.value.split(",").map((entry) => entry.trim()).filter(Boolean);
            if (allowedBotLogins.join(",") !== value.allowedBotLogins.join(",")) save({ ...value, allowedBotLogins });
          }} />
      </SettingRow>
      <SettingRow label={t("settings.sourceControl.watchIdleDays")} description={t("settings.sourceControl.watchIdleHint")}>
        <input key={value.conflictMaxIdleDays ?? "any"} aria-label={t("settings.sourceControl.watchIdleDays")} disabled={disabled}
          style={{ ...INPUT_STYLE, width: 112, fontVariantNumeric: "tabular-nums", ...disabledStyle(disabled) }} type="number" min={1} max={90} placeholder={t("settings.sourceControl.watchAnyTime")}
          defaultValue={value.conflictMaxIdleDays ?? ""}
          onBlur={(event) => {
            const raw = event.currentTarget.value;
            const days = raw === "" ? null : Number(raw);
            if (days !== null && (!Number.isInteger(days) || days < 1 || days > 90)) { event.currentTarget.setCustomValidity(t("settings.sourceControl.watchIdleInvalid")); event.currentTarget.reportValidity(); return; }
            event.currentTarget.setCustomValidity("");
            if (days !== value.conflictMaxIdleDays) save({ ...value, conflictMaxIdleDays: days });
          }} />
      </SettingRow>
      {unsupported ? <p role="status" style={{ ...text(12, MUTED), margin: 0 }}>{t("settings.sourceControl.watchUnsupported")}</p> : null}
      {error ? <div role="alert" style={text(12, "var(--goat2-danger-text, var(--goat2-danger, #B42318))")}><HostErrorText message={error} /></div> : null}
    </section>
  );
}
