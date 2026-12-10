// GOAT 2 seam: the GOAT folders row of Settings › Storage › Disk usage (storageMeasurement.ts has the host call).
import { formatBytes } from "../../lib/formatBytes";
import { SettingsRow } from "../../components/settings/settingsLayout";
import { Button } from "../../components/ui/button";
import { useWebT, type WebTranslationKey } from "../../../i18n/index.ts";
import { storageMeasurementRows, type StorageMeasurementControl } from "./storageMeasurement";

const CATEGORY_KEYS: Readonly<Record<string, WebTranslationKey>> = {
  threads: "settings.storage.folders.category.threads",
  assets: "settings.storage.folders.category.assets",
  logs: "settings.storage.folders.category.logs",
  temp: "settings.storage.folders.category.temp",
  index: "settings.storage.folders.category.index",
  keys: "settings.storage.folders.category.keys",
  worktrees: "settings.storage.folders.category.worktrees",
  caches: "settings.storage.folders.category.caches",
  voice_models: "settings.storage.folders.category.voiceModels",
  models: "settings.storage.folders.category.models",
  recovery: "settings.storage.folders.category.recovery",
};

export function StorageMeasurementRow({ control }: { readonly control: StorageMeasurementControl }) {
  const t = useWebT();
  const { state, measure } = control;
  const shown = state.kind === "measured" ? state.measurement : state.kind === "idle" ? null : state.last;
  const measuring = state.kind === "measuring";
  const rows = shown ? storageMeasurementRows(shown) : [];
  const description = measuring
    ? t("settings.storage.folders.measuring")
    : shown === null
      ? t("settings.storage.folders.idle")
      : shown.status === "unsupported"
        ? t("settings.storage.folders.unsupported")
        : t("settings.storage.folders.total", { size: formatBytes(shown.totalBytes ?? rows.reduce((sum, row) => sum + row.bytes, 0)) });
  return (
    <SettingsRow
      title={t("settings.storage.folders.title")}
      data-storage-measurement=""
      data-storage-measurement-status={shown?.status ?? state.kind}
      aria-busy={measuring || undefined}
      description={description}
      control={
        <Button variant="outline" size="xs" disabled={measuring} onClick={measure}>
          {measuring
            ? t("settings.storage.folders.measuringAction")
            : shown === null
              ? t("settings.storage.folders.measure")
              : t("settings.storage.folders.measureAgain")}
        </Button>
      }
    >
      {state.kind === "failed" ? (
        <p role="alert" className="mt-2 text-xs text-destructive-foreground">
          {state.reason === "not_authorized" ? t("settings.storage.folders.notAuthorized") : state.message || t("settings.storage.folders.failed")}
        </p>
      ) : null}
      {rows.length > 0 ? (
        <div className="mt-2 flex flex-col gap-2 text-xs">
          <ul className="grid grid-cols-[1fr_auto] gap-x-4 gap-y-0.5">
            {rows.map((row) => {
              const key = CATEGORY_KEYS[row.category];
              return (
              <li key={row.category} className="contents" data-storage-measurement-category={row.category}>
                <span className="text-muted-foreground">{key ? t(key) : row.category}</span>
                <span className="tabular-nums">{formatBytes(row.bytes)}</span>
              </li>
              );
            })}
          </ul>
          <p className="text-muted-foreground">
            {shown?.status === "partial" ? t("settings.storage.folders.partial") + " " : ""}
            {t("settings.storage.folders.sharedNote")}
          </p>
        </div>
      ) : null}
    </SettingsRow>
  );
}
