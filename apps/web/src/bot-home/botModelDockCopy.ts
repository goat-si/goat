// The bot model dock's words in all nine web languages (Wave 6 PR-045). The shared @goat2/contracts-rs copy has only
// English and Korean; the web reads the same causes and actions from its own catalog (botHome.json) instead.
import type { ModelDockAction, ModelDockPlan } from "@goat2/contracts-rs";
import { t, type WebLocale } from "../i18n/index.ts";

export interface WebModelDockFacts {
  readonly provider: string;
  readonly model: string;
  readonly options: string;
  /** The owning machine's name; null for this machine. */
  readonly machine: string | null;
  readonly lastChecked: string | null;
}

export interface WebModelDockText {
  readonly title: string;
  readonly detail: string | null;
}

export function webModelDockText(variant: ModelDockPlan["variant"], f: WebModelDockFacts, locale: WebLocale): WebModelDockText {
  const k = (key: string, vars?: Record<string, string>) => t(("botHome.modelDock." + key) as Parameters<typeof t>[0], vars, locale);
  switch (variant) {
    case "checking":
    case "unknown":
      return { title: k("checking.title"), detail: k("checking.detail") };
    case "offline":
      // The provider is off or its check failed on that machine; the machine itself is not said to be down.
      return {
        title: f.machine ? k("offline.title", { provider: f.provider, machine: f.machine }) : k("offline.titleHere", { provider: f.provider }),
        detail: k("offline.detail"),
      };
    case "machine_offline": {
      const machine = f.machine ?? k("thisMachine");
      return {
        title: f.lastChecked ? k("machineOffline.titleChecked", { machine, checked: f.lastChecked }) : k("machineOffline.title", { machine }),
        detail: k("machineOffline.detail"),
      };
    }
    case "unauthenticated":
      return { title: k("unauthenticated.title", { provider: f.provider }), detail: k("unauthenticated.detail") };
    case "not_installed":
      return { title: k("notInstalled.title", { provider: f.provider }), detail: null };
    case "model_unavailable":
      return { title: k("modelUnavailable.title", { model: f.model }), detail: k("modelUnavailable.detail") };
    case "options_unsupported":
      return { title: k("optionsUnsupported.title", { model: f.model, options: f.options }), detail: k("optionsUnsupported.detail") };
    case "worker_only_model":
      return { title: k("workerOnly.title"), detail: k("workerOnly.detail") };
    case "cross_provider_unsupported":
      return { title: k("crossProvider.title"), detail: k("crossProvider.detail") };
    case "refusal_other":
      return { title: k("refusalOther.title", { model: f.model }), detail: null };
  }
}

const ACTION_KEYS = {
  sign_in: "botHome.modelDock.action.signIn",
  setup_guide: "botHome.modelDock.action.setupGuide",
  use_for_reply: "botHome.modelDock.action.useForReply",
  view_models: "botHome.modelDock.action.viewModels",
  choose_chat_model: "botHome.modelDock.action.chooseChatModel",
  bot_settings: "botHome.modelDock.action.botSettings",
  reconnect_machine: "botHome.modelDock.action.reconnectMachine",
  check_again: "botHome.modelDock.action.checkAgain",
} as const satisfies Record<ModelDockAction, string>;

export const webModelDockActionLabel = (action: ModelDockAction, locale: WebLocale): string => t(ACTION_KEYS[action], undefined, locale);

export const webReplyOverrideModelLabel = (locale: WebLocale): string => t("botHome.modelDock.replyOverrideModel", undefined, locale);

/** The caption's label for how this reply came to run on another model than the bot's own. */
export const webReplyFallbackLabel = (kind: "approved_fallback" | "reply_override", locale: WebLocale): string =>
  t(kind === "approved_fallback" ? "botHome.modelDock.fallback.approved" : "botHome.modelDock.fallback.replyOverride", undefined, locale);

export const webReplyCaptionAriaPrefix = (locale: WebLocale): string => t("botHome.modelDock.captionAria", undefined, locale);

