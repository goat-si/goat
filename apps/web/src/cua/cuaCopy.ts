// Copy for GOAT 2 Computer Use surfaces, read from the GOAT 2 web catalog (cua.* keys) in all 9 languages.
// Plain, verb-first product microcopy with zero em-dashes and max one middot per metadata line.
import {
  normalizeWebLocale,
  t,
  useWebCatalogRevision,
  type WebLocale,
  type WebTranslationKey,
  type WebTranslationVars,
} from "../i18n/index.ts";

export type CuaLocale = WebLocale;

export type ComputerUseSessionStatus =
  | "agent_controlling"
  | "user_controlling"
  | "waiting_for_you"
  | "private_paused"
  | "screen_locked"
  | "permission_needed"
  | "stopped";

export type ComputerUseApprovalCategory =
  | "app"
  | "site"
  | "sensitive_action"
  | "bring_to_front";

export type ComputerUseReceiptDecision =
  | "allowed_once"
  | "always_allowed"
  | "denied"
  | "cancelled";

export interface CuaCopyCatalog {
  readonly locale: CuaLocale;
  readonly statusPills: {
    readonly labels: Readonly<Record<ComputerUseSessionStatus, string>>;
    readonly escToStop: string;
    readonly returnToBot: (botName: string) => string;
    readonly humanPausedPrefix: string;
    readonly resume: string;
    readonly openSettings: string;
    readonly stopControlAria: string;
  };
  readonly escStop: {
    readonly headline: string;
    readonly detail: string;
    readonly resume: string;
    readonly resuming: string;
    readonly dismiss: string;
    readonly historyLine: (target?: string | null) => string;
  };
  readonly approvalDock: {
    readonly headline: (input: {
      readonly category: ComputerUseApprovalCategory;
      readonly botName: string;
      readonly target: string;
      readonly actionLabel?: string | null;
    }) => string;
    readonly screenSubcopy: string;
    readonly foregroundSubcopy: string;
    readonly bringToFrontSubcopy: string;
    readonly sensitiveSubcopy: string;
    readonly allowOnce: string;
    readonly alwaysAllow: string;
    readonly deny: string;
    readonly requestedBy: (botName: string) => string;
    readonly morePending: (extraCount: number) => string;
    readonly receiptLine: (input: {
      readonly decision: ComputerUseReceiptDecision;
      readonly botName: string;
      readonly target: string;
    }) => string;
  };
  readonly permissionDock: {
    readonly headline: string;
    readonly summary: (missingPermissions?: string | null, platform?: "macos" | "windows" | "linux" | "unknown") => string;
    readonly openSettings: string;
    readonly notNow: string;
    readonly helperUnreachableHeadline: string;
    readonly helperUnreachableSummary: string;
    readonly helperUnreachableSummaryForPlatform: (platform?: "macos" | "windows" | "linux" | "unknown") => string;
    readonly checkAgain: string;
  };
  readonly resumeDock: {
    readonly headline: string;
    readonly summary: string;
    readonly resume: string;
    readonly keepPaused: string;
  };
  readonly cursorSettings: {
    readonly sectionTitle: string;
    readonly sectionSubtitle: string;
    readonly showAgentCursorLabel: string;
    readonly showAgentCursorDescription: string;
    readonly nameLabelTitle: string;
    readonly nameLabelDescription: string;
    readonly nameLabelMinimal: string;
    readonly nameLabelAlways: string;
    readonly windowBorderTitle: string;
    readonly windowBorderDescription: string;
    readonly reduceMotionTitle: string;
    readonly reduceMotionDescription: string;
    readonly reduceMotionOsOn: string;
    readonly reduceMotionOsOff: string;
    readonly saving: string;
    readonly loading: string;
    readonly hostOffline: string;
    readonly offlineHint: string;
    readonly loadingHint: string;
    readonly saveErrorFallback: string;
  };
}

const STATUS_KEYS: Readonly<Record<ComputerUseSessionStatus, WebTranslationKey>> = {
  agent_controlling: "cua.status.agentControlling",
  user_controlling: "cua.status.userControlling",
  waiting_for_you: "cua.status.waitingForYou",
  private_paused: "cua.status.privatePaused",
  screen_locked: "cua.status.screenLocked",
  permission_needed: "cua.status.permissionNeeded",
  stopped: "cua.status.stopped",
};

const RECEIPT_KEYS: Readonly<Record<ComputerUseReceiptDecision, WebTranslationKey>> = {
  allowed_once: "cua.approvalDock.receipt.allowedOnce",
  always_allowed: "cua.approvalDock.receipt.alwaysAllowed",
  denied: "cua.approvalDock.receipt.denied",
  cancelled: "cua.approvalDock.receipt.cancelled",
};

/** Builds the copy from the GOAT 2 web catalog at call time, so a language switch shows the new language. */
function buildCuaCopy(locale: CuaLocale): CuaCopyCatalog {
  const tr = (key: WebTranslationKey, vars?: WebTranslationVars) => t(key, vars, locale);
  const labels = Object.fromEntries(
    (Object.keys(STATUS_KEYS) as ComputerUseSessionStatus[]).map((status) => [status, tr(STATUS_KEYS[status])]),
  ) as Record<ComputerUseSessionStatus, string>;
  return {
    locale,
    statusPills: {
      labels,
      escToStop: tr("cua.statusPills.escToStop"),
      returnToBot: (botName) => tr("cua.statusPills.returnToBot", { botName }),
      humanPausedPrefix: tr("cua.statusPills.humanPausedPrefix"),
      resume: tr("cua.statusPills.resume"),
      openSettings: tr("cua.statusPills.openSettings"),
      stopControlAria: tr("cua.statusPills.stopControlAria"),
    },
    escStop: {
      headline: tr("cua.escStop.headline"),
      detail: tr("cua.escStop.detail"),
      resume: tr("cua.escStop.resume"),
      resuming: tr("cua.escStop.resuming"),
      dismiss: tr("cua.escStop.dismiss"),
      historyLine: (target) =>
        target && target.trim().length > 0
          ? tr("cua.escStop.historyLineWithTarget", { target: target.trim() })
          : tr("cua.escStop.historyLine"),
    },
    approvalDock: {
      headline: ({ category, botName, target, actionLabel }) => {
        switch (category) {
          case "app":
            return tr("cua.approvalDock.headline.app", { botName, target });
          case "site":
            return tr("cua.approvalDock.headline.site", { botName, target });
          case "sensitive_action":
            return actionLabel && actionLabel.trim().length > 0
              ? tr("cua.approvalDock.headline.sensitiveAction", { botName, action: actionLabel.trim(), target })
              : tr("cua.approvalDock.headline.sensitiveGeneric", { botName, target });
          case "bring_to_front":
            return tr("cua.approvalDock.headline.bringToFront", { botName, target });
        }
      },
      screenSubcopy: tr("cua.approvalDock.screenSubcopy"),
      foregroundSubcopy: tr("cua.approvalDock.foregroundSubcopy"),
      bringToFrontSubcopy: tr("cua.approvalDock.bringToFrontSubcopy"),
      sensitiveSubcopy: tr("cua.approvalDock.sensitiveSubcopy"),
      allowOnce: tr("cua.approvalDock.allowOnce"),
      alwaysAllow: tr("cua.approvalDock.alwaysAllow"),
      deny: tr("cua.approvalDock.deny"),
      requestedBy: (botName) => tr("cua.approvalDock.requestedBy", { botName }),
      morePending: (extraCount) => tr("cua.approvalDock.morePending", { count: extraCount }),
      receiptLine: ({ decision, botName, target }) => tr(RECEIPT_KEYS[decision], { botName, target }),
    },
    permissionDock: {
      headline: tr("cua.permissionDock.headline"),
      summary: (missingPermissions, platform) => {
        if (missingPermissions && missingPermissions.trim().length > 0) {
          return tr("cua.permissionDock.summaryWithPermissions", { permissions: missingPermissions.trim() });
        }
        if (platform === "windows") return tr("cua.permissionDock.summaryWindows");
        if (platform === "linux") return tr("cua.permissionDock.summaryLinux");
        if (platform === "unknown") return tr("cua.permissionDock.summaryGeneric");
        return tr("cua.permissionDock.summary");
      },
      openSettings: tr("cua.permissionDock.openSettings"),
      notNow: tr("cua.permissionDock.notNow"),
      helperUnreachableHeadline: tr("cua.permissionDock.helperUnreachableHeadline"),
      helperUnreachableSummary: tr("cua.permissionDock.helperUnreachableSummary"),
      helperUnreachableSummaryForPlatform: (platform) =>
        platform === "windows" || platform === "linux" || platform === "unknown"
          ? tr("cua.permissionDock.helperUnreachableSummaryGeneric")
          : tr("cua.permissionDock.helperUnreachableSummary"),
      checkAgain: tr("cua.permissionDock.checkAgain"),
    },
    resumeDock: {
      headline: tr("cua.resumeDock.headline"),
      summary: tr("cua.resumeDock.summary"),
      resume: tr("cua.resumeDock.resume"),
      keepPaused: tr("cua.resumeDock.keepPaused"),
    },
    cursorSettings: {
      sectionTitle: tr("cua.cursorSettings.sectionTitle"),
      sectionSubtitle: tr("cua.cursorSettings.sectionSubtitle"),
      showAgentCursorLabel: tr("cua.cursorSettings.showAgentCursorLabel"),
      showAgentCursorDescription: tr("cua.cursorSettings.showAgentCursorDescription"),
      nameLabelTitle: tr("cua.cursorSettings.nameLabelTitle"),
      nameLabelDescription: tr("cua.cursorSettings.nameLabelDescription"),
      nameLabelMinimal: tr("cua.cursorSettings.nameLabelMinimal"),
      nameLabelAlways: tr("cua.cursorSettings.nameLabelAlways"),
      windowBorderTitle: tr("cua.cursorSettings.windowBorderTitle"),
      windowBorderDescription: tr("cua.cursorSettings.windowBorderDescription"),
      reduceMotionTitle: tr("cua.cursorSettings.reduceMotionTitle"),
      reduceMotionDescription: tr("cua.cursorSettings.reduceMotionDescription"),
      reduceMotionOsOn: tr("cua.cursorSettings.reduceMotionOsOn"),
      reduceMotionOsOff: tr("cua.cursorSettings.reduceMotionOsOff"),
      saving: tr("cua.cursorSettings.saving"),
      loading: tr("cua.cursorSettings.loading"),
      hostOffline: tr("cua.cursorSettings.hostOffline"),
      offlineHint: tr("cua.cursorSettings.offlineHint"),
      loadingHint: tr("cua.cursorSettings.loadingHint"),
      saveErrorFallback: tr("cua.cursorSettings.saveErrorFallback"),
    },
  };
}

function normalizeLocaleTag(raw: string | null | undefined): CuaLocale | null {
  if (typeof raw !== "string") return null;
  const locale = normalizeWebLocale(raw);
  // normalizeWebLocale falls back to English; only a tag that names English counts as English here.
  if (locale === "en" && !/^en(?:$|[-_])/i.test(raw.trim())) return null;
  return locale;
}

export function resolveCuaLocale(explicit?: CuaLocale | string | null): CuaLocale {
  const direct = normalizeLocaleTag(explicit);
  if (direct) return direct;
  if (typeof document !== "undefined") {
    const docLang = normalizeLocaleTag(document.documentElement?.lang);
    if (docLang) return docLang;
  }
  if (typeof navigator !== "undefined") {
    const navLang = normalizeLocaleTag(navigator.language);
    if (navLang) return navLang;
  }
  return "en";
}

export function getCuaCopy(locale?: CuaLocale | string | null): CuaCopyCatalog {
  return buildCuaCopy(resolveCuaLocale(locale));
}

/** getCuaCopy for components: re-renders when the language changes or its catalog finishes loading. */
export function useCuaCopy(locale?: CuaLocale | string | null): CuaCopyCatalog {
  // The revision is an argument on purpose: React Compiler memoizes this call on its arguments, and a hook value that is
  // read and dropped kept the first (often English) copy after the catalog loaded (#5632).
  return getCuaCopyAtRevision(locale, useWebCatalogRevision());
}

function getCuaCopyAtRevision(locale: CuaLocale | string | null | undefined, _revision: number): CuaCopyCatalog {
  return getCuaCopy(locale);
}
