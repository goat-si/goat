// The control that leads from Settings back to the screen it was opened from.
import type { BotRowData } from "../host/store.ts";
import type { WebTranslationKey } from "../i18n/index.ts";
import { buildReturnPatch, type SettingsReturnContext, type UiState, type UiStore } from "../ui-state/uiState.ts";
import type { SettingsNavReturnProps } from "./SettingsNav.tsx";

const MODE_LABEL_KEYS: Readonly<Record<SettingsReturnContext["mode"], WebTranslationKey>> = {
  bots: "settings.section.bots",
  threads: "nav.threads",
  inbox: "nav.inbox",
  fleet: "nav.fleet",
  usage: "nav.usage",
  routines: "nav.routines",
  pulls: "nav.pulls",
  media: "mediaGen.nav",
  artifacts: "artifacts.nav",
  terminals: "nav.terminals",
  apps: "nav.apps",
};

export function resolveReturnControl(
  ui: UiState,
  rows: readonly BotRowData[],
  setUi: UiStore["set"],
  webT: (key: WebTranslationKey) => string,
): SettingsNavReturnProps | null {
  const ctx: SettingsReturnContext | null =
    ui.returnContext ?? (ui.returnTo ? { mode: "bots", botId: ui.returnTo.botId } : null);
  if (!ctx) return null;
  const matchedBot = ctx.mode === "bots" && ctx.botId ? rows.find((r) => r.botId === ctx.botId) : null;
  const label = matchedBot?.name ?? webT(MODE_LABEL_KEYS[ctx.mode]);
  return {
    label,
    targetId: ctx.mode === "bots" ? (ctx.botId ?? "main") : ctx.mode,
    onReturn: () => setUi(buildReturnPatch(ctx)),
    onDismiss: () => setUi({ returnContext: null, returnTo: null }),
  };
}
