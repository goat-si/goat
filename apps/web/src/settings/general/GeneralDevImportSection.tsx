// Settings › General: re-runnable Dev-to-Nightly/Release settings import section (N10).
import { useState } from "react";
import { V1SettingsButton, V1SettingsRow, V1SettingsSection } from "../../surfaces.settings.ts";
import { useClient } from "../../host/HostProvider.tsx";
import {
  formatDevImportSummary,
  runImportFromDev,
  useDevImportStatus,
} from "../../host/devImport.ts";
import type { DevImportReport } from "../../host/wire.ts";
import { useWebT } from "../../i18n/index.ts";
import { HostErrorText } from "../../i18n/HostErrorText.tsx";

export function GeneralDevImportSection() {
  const client = useClient();
  const status = useDevImportStatus(client);
  const webT = useWebT();
  const [importing, setImporting] = useState(false);
  const [report, setReport] = useState<DevImportReport | null>(null);
  const [error, setError] = useState<string | null>(null);

  if (!status?.available) return null;

  const handleImport = async () => {
    if (importing) return;
    setImporting(true);
    setError(null);
    await (async () => {
      try {
        const outcome = await runImportFromDev(client);
        if (outcome.ok) {
          setReport(outcome.report);
        } else {
          setError(outcome.message);
        }
      } catch (err) {
        setError(err instanceof Error ? err.message : webT("settings.general.devImportError"));
      }
    })().finally(() => setImporting(false));
  };

  const summaryItems = report ? formatDevImportSummary(report, webT) : null;

  return (
    <div data-dev-import-settings="">
      <V1SettingsSection id="import-from-dev" title={webT("devImport.sectionTitle")}>
        <V1SettingsRow
          id="import-from-dev-action"
          title={webT("devImport.rowTitle")}
          description={webT("devImport.rowDescription")}
          control={
            <span data-dev-import-settings-button="" className="inline-flex">
              <V1SettingsButton
                variant="outline"
                size="compact"
                disabled={importing}
                ariaLabel={webT("devImport.action")}
                onClick={() => void handleImport()}
              >
                {importing ? webT("devImport.importing") : webT("devImport.action")}
              </V1SettingsButton>
            </span>
          }
        >
          {error ? (
            <p role="alert" className="mt-2.5 text-xs text-destructive-foreground">
              <HostErrorText message={error} />
            </p>
          ) : null}

          {summaryItems ? (
            <div
              data-dev-import-summary=""
              className="mt-3 rounded-lg border border-border/70 bg-muted/30 px-3.5 py-3"
            >
              <p className="text-xs font-medium text-foreground">
                {webT("devImport.summaryHeading")}
              </p>
              <ul className="mt-2 flex flex-col gap-1.5 text-xs">
                {summaryItems.map((item) => (
                  <li
                    key={item.id}
                    data-dev-import-item={item.id}
                    className="flex items-baseline justify-between gap-4"
                  >
                    <span className="font-medium text-foreground">{item.label}</span>
                    <span
                      className={
                        item.status === "imported"
                          ? "tabular-nums text-foreground"
                          : "tabular-nums text-muted-foreground"
                      }
                    >
                      {item.detail}
                    </span>
                  </li>
                ))}
              </ul>
              <p className="mt-2.5 text-xs leading-relaxed text-muted-foreground">
                {webT("devImport.summaryNote")}
              </p>
            </div>
          ) : null}
        </V1SettingsRow>
      </V1SettingsSection>
    </div>
  );
}
