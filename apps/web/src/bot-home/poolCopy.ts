// Copy for the Pool's primary computer card, the failover notice and the tray's failover line (W2-Pool Step 3). The text
// lives in the GOAT 2 web catalogs under botPool.*; this module builds the object for one language at call time.
import { t, useWebLocale, type WebLocale } from "../i18n/index.ts";

function buildPoolCopy(locale: WebLocale) {
  return {
    title: t("botPool.title", undefined, locale),
    hint: t("botPool.hint", undefined, locale),
    answeringNow: t("botPool.answeringNow", undefined, locale),
    answeringNobody: t("botPool.answeringNobody", undefined, locale),
    primaryLabel: t("botPool.primaryLabel", undefined, locale),
    auto: t("botPool.auto", undefined, locale),
    autoHubHint: t("botPool.autoHubHint", undefined, locale),
    autoHubLabel: t("botPool.autoHubLabel", undefined, locale),
    autoHubOpenMachines: t("botPool.autoHubOpenMachines", undefined, locale),
    autoNamed: t("botPool.autoNamed", undefined, locale),
    thisComputer: t("botPool.thisComputer", undefined, locale),
    asleep: t("botPool.asleep", undefined, locale),
    selectLabel: t("botPool.selectLabel", undefined, locale),
    confirmNamed: t("botPool.confirmNamed", undefined, locale),
    confirmAuto: t("botPool.confirmAuto", undefined, locale),
    confirm: t("botPool.confirm", undefined, locale),
    cancel: t("botPool.cancel", undefined, locale),
    pending: t("botPool.pending", undefined, locale),
    done: t("botPool.done", undefined, locale),
    doneAuto: t("botPool.doneAuto", undefined, locale),
    switchBack: t("botPool.switchBack", undefined, locale),
    switchBackAuto: t("botPool.switchBackAuto", undefined, locale),
    failed: t("botPool.failed", undefined, locale),
    failedNoReason: t("botPool.failedNoReason", undefined, locale),
    retry: t("botPool.retry", undefined, locale),
    failoverStandIn: t("botPool.failoverStandIn", undefined, locale),
    failoverNobody: t("botPool.failoverNobody", undefined, locale),
    failoverDismiss: t("botPool.failoverDismiss", undefined, locale),
    failoverDismissLabel: t("botPool.failoverDismissLabel", undefined, locale),
    trayFailoverStandIn: t("botPool.trayFailoverStandIn", undefined, locale),
    trayFailoverNobody: t("botPool.trayFailoverNobody", undefined, locale),
  };
}

export type PoolCopy = { readonly [K in keyof ReturnType<typeof buildPoolCopy>]: string };

export function poolCopy(locale: WebLocale): PoolCopy {
  return buildPoolCopy(locale);
}

export function usePoolCopy(): PoolCopy {
  return poolCopy(useWebLocale());
}
