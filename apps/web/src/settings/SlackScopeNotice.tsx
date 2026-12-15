import type { SlackScopeReport } from "@goat2/contracts-rs";
import { useWebT, type WebTranslationKey } from "../i18n/index.ts";
import { MUTED, text } from "../providers/ui.tsx";
import { WARN, colGap } from "./slackSettingsStyles.ts";

const FEATURES: Readonly<Record<string, WebTranslationKey>> = {
  "users:read": "settings.slack.permissions.people",
  "im:write": "settings.slack.permissions.dm",
  "channels:join": "settings.slack.permissions.join",
  "chat:write.public": "settings.slack.permissions.post",
  "mpim:read": "settings.slack.permissions.groupDm",
  "mpim:history": "settings.slack.permissions.groupDm",
  "team:read": "settings.slack.permissions.workspace",
};

export function SlackScopeNotice({ report, managed }: { readonly report?: SlackScopeReport | undefined; readonly managed?: boolean }) {
  const t = useWebT();
  if (!report || !report.granted) return <div data-slack-scope-state="unknown" style={text(12, MUTED)}>{t("settings.slack.permissions.unknown")}</div>;
  const { missingRequired, missingFeature } = report;
  if (!missingRequired.length && !missingFeature.length) return <div data-slack-scope-state="complete" style={text(12, MUTED)}>{t("settings.slack.permissions.complete")}</div>;
  return <div data-slack-scope-state="missing" style={colGap(8)}>
    {missingRequired.length ? <div role="alert" data-slack-scope-required="" style={text(12, WARN)}>{t("settings.slack.permissions.required", { scopes: missingRequired.join(", ") })}</div> : null}
    {missingFeature.length ? <div data-slack-scope-feature="" style={text(12, MUTED)}>
      <div>{t("settings.slack.permissions.feature")}</div>
      <ul>{missingFeature.map((scope) => <li key={scope}>{scope}{FEATURES[scope] ? ` — ${t(FEATURES[scope])}` : ""}</li>)}</ul>
    </div> : null}
    {managed ? <div style={text(12, MUTED)}>{t("settings.slack.permissions.reauthorize")}</div> : (
      <details style={text(12, MUTED)}><summary>{t("settings.slack.permissions.how")}</summary>{t("settings.slack.permissions.fix")}</details>
    )}
  </div>;
}
