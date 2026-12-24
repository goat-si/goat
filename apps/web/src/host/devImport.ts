// Live Dev-to-Nightly/Release import status (from host_status.devImport) and person-only actions.
import { useSyncExternalStore } from "react";
import type { HostClient } from "./client.ts";
import type { DevImportReport, DevImportSectionStatus, DevImportStatus } from "./wire.ts";
import type { WebTranslationKey, WebTranslationVars } from "../i18n/index.ts";
import { webT } from "../i18n/index.ts";

interface DevImportStatusStore {
  subscribe(listener: () => void): () => void;
  getSnapshot(): DevImportStatus | null;
}

const stores = new WeakMap<HostClient, DevImportStatusStore>();

function statusEqual(a: DevImportStatus | null, b: DevImportStatus | null): boolean {
  if (a === b) return true;
  if (!a || !b) return false;
  return a.available === b.available && a.offerPrompt === b.offerPrompt;
}

function getStatusStore(client: HostClient): DevImportStatusStore {
  const existing = stores.get(client);
  if (existing) return existing;

  let snapshot: DevImportStatus | null = null;
  let stopWatch: (() => void) | null = null;
  const listeners = new Set<() => void>();

  const store: DevImportStatusStore = {
    subscribe(listener) {
      listeners.add(listener);
      if (listeners.size === 1) {
        stopWatch = client.watchHostStatus((hostStatus) => {
          const next = hostStatus?.devImport ?? null;
          if (!statusEqual(snapshot, next)) {
            snapshot = next;
            for (const cb of listeners) cb();
          }
        });
      }
      return () => {
        listeners.delete(listener);
        if (listeners.size === 0) {
          stopWatch?.();
          stopWatch = null;
          snapshot = null;
        }
      };
    },
    getSnapshot() {
      return snapshot;
    },
  };
  stores.set(client, store);
  return store;
}

/** Subscribes to `host_status.devImport` without an effect hook. */
export function useDevImportStatus(client: HostClient): DevImportStatus | null {
  const store = getStatusStore(client);
  return useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
}

export type DevImportCommandOutcome =
  | { readonly ok: true; readonly report: DevImportReport }
  | { readonly ok: false; readonly message: string };

export async function runImportFromDev(client: HostClient): Promise<DevImportCommandOutcome> {
  const res = await client.command({ type: "import_from_dev" });
  if (!res.ok) {
    return {
      ok: false,
      message: res.error?.message ?? webT("devImport.importErrorFallback"),
    };
  }
  const report = res.value?.devImport;
  if (!report) {
    return {
      ok: false,
      message: webT("appError.importNoSummary"),
    };
  }
  return { ok: true, report };
}

export async function dismissDevImportOffer(
  client: HostClient,
): Promise<{ readonly ok: true } | { readonly ok: false; readonly message: string }> {
  const res = await client.command({ type: "dismiss_dev_import_offer" });
  if (!res.ok) {
    return {
      ok: false,
      message: res.error?.message ?? webT("devImport.dismissErrorFallback"),
    };
  }
  return { ok: true };
}

export interface DevImportSummaryItem {
  readonly id: "settings" | "providerInstances" | "projects" | "approvedSetupScripts";
  readonly label: string;
  readonly detail: string;
  readonly status: DevImportSectionStatus;
}

type TranslateFn = (key: WebTranslationKey, params?: WebTranslationVars) => string;

export function formatDevImportSummary(
  report: DevImportReport,
  t: TranslateFn,
): ReadonlyArray<DevImportSummaryItem> {
  const settingsDetail =
    report.settings === "imported"
      ? t("devImport.status.imported")
      : report.settings === "skipped_existing"
        ? t("devImport.status.skippedExisting")
        : t("devImport.status.notFound");

  const providersDetail =
    report.providerInstances === "imported"
      ? t("devImport.status.countImported", { count: report.providerInstancesImported })
      : report.providerInstances === "skipped_existing"
        ? t("devImport.status.skippedExisting")
        : t("devImport.status.notFound");

  const projectsDetail =
    report.projects === "imported"
      ? report.projectsSkipped > 0
        ? t("devImport.status.projectsImportedWithSkipped", {
            count: report.projectsImported,
            skipped: report.projectsSkipped,
          })
        : t("devImport.status.projectsImported", { count: report.projectsImported })
      : report.projects === "skipped_existing"
        ? t("devImport.status.skippedExisting")
        : report.projectsSkipped > 0
          ? t("devImport.status.projectsAllSkipped", { skipped: report.projectsSkipped })
          : t("devImport.status.notFound");

  const scriptsDetail =
    report.approvedSetupScripts === "imported"
      ? t("devImport.status.countImported", { count: report.approvedSetupScriptsImported })
      : report.approvedSetupScripts === "skipped_existing"
        ? t("devImport.status.skippedExisting")
        : t("devImport.status.notFound");

  return [
    {
      id: "settings",
      label: t("devImport.item.settings"),
      detail: settingsDetail,
      status: report.settings,
    },
    {
      id: "providerInstances",
      label: t("devImport.item.providerInstances"),
      detail: providersDetail,
      status: report.providerInstances,
    },
    {
      id: "projects",
      label: t("devImport.item.projects"),
      detail: projectsDetail,
      status: report.projects,
    },
    {
      id: "approvedSetupScripts",
      label: t("devImport.item.approvedSetupScripts"),
      detail: scriptsDetail,
      status: report.approvedSetupScripts,
    },
  ];
}
