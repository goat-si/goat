// The words App Connections picks from the state: an app's one line, the line that replaces it while something needs the
// person, and what went wrong in plain language.
import type { useWebT, WebTranslationKey } from "../i18n/index.ts";
import "../i18n/groups/appConnections.ts";
import type { AppEntry, AppProblem, AppState } from "./appConnectionsModel.ts";

type Translate = ReturnType<typeof useWebT>;

const DESCRIPTION: Readonly<Record<string, WebTranslationKey>> = {
  "github": "appConnections.app.github",
  "notion": "appConnections.app.notion",
  "linear": "appConnections.app.linear",
  "figma": "appConnections.app.figma",
  "sentry": "appConnections.app.sentry",
  "supabase": "appConnections.app.supabase",
  "cloudflare": "appConnections.app.cloudflare",
  "gmail": "appConnections.app.gmail",
  "google-calendar": "appConnections.app.googleCalendar",
  "google-drive": "appConnections.app.googleDrive",
  "google-docs": "appConnections.app.googleDocs",
  "google-sheets": "appConnections.app.googleSheets",
  "google-slides": "appConnections.app.googleSlides",
  "apple-apps": "appConnections.app.appleApps",
  "slack": "appConnections.app.slack",
  "discord": "appConnections.app.discord",
  "telegram": "appConnections.app.telegram",
};

export function appDescription(entry: AppEntry, t: Translate): string {
  const key = DESCRIPTION[entry.presetId];
  return key ? t(key) : entry.hostDescription || t("appConnections.app.custom");
}

/** Said beside the description of an app whose button reads Set up, so the extra step is no surprise after the click. */
export function setupCue(entry: AppEntry): WebTranslationKey | null {
  if (entry.state === "connected" || entry.state === "unavailable") return null;
  if (entry.kind === "channel") return "appConnections.cue.settings";
  return entry.needsClient ? "appConnections.cue.setup" : null;
}

/** Default states say nothing extra: the row keeps the app's own line. */
export const STATE_LINE: Readonly<Partial<Record<AppState, WebTranslationKey>>> = {
  connecting: "appConnections.state.connecting",
  review: "appConnections.state.review",
  needs_login: "appConnections.state.needsLogin",
  failed: "appConnections.state.failed",
  cancelled: "appConnections.state.cancelled",
  off: "appConnections.state.off",
  approval: "appConnections.state.approval",
  added: "appConnections.state.added",
  unavailable: "appConnections.state.unavailable",
};

const PROBLEM: Readonly<Partial<Record<AppProblem, WebTranslationKey>>> = {
  network: "appConnections.problem.network",
  busy: "appConnections.problem.busy",
  too_many_sign_ins: "appConnections.problem.busy",
  store: "appConnections.problem.store",
  store_locked: "appConnections.problem.store",
  registration: "appConnections.problem.refused",
  registration_unavailable: "appConnections.problem.refused",
  dcr_forbidden: "appConnections.problem.refused",
  not_answering: "appConnections.problem.notAnswering",
  discovery: "appConnections.problem.notAnswering",
  invalid_state: "appConnections.problem.expired",
  access_denied: "appConnections.state.cancelled",
  google_ai_transfer_fingerprint_stale: "appConnections.problem.aiChanged",
  google_ai_transfer_blocked: "appConnections.problem.aiBlocked",
  google_ai_transfer_consent_required: "appConnections.problem.aiConsent",
  google_ai_transfer_unavailable: "appConnections.problem.aiUnavailable",
};

export function problemText(entry: AppEntry, t: Translate): string {
  return t((entry.problem && PROBLEM[entry.problem]) || "appConnections.problem.other", { name: entry.name });
}
