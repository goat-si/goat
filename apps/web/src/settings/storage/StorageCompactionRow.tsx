// The Compact storage row of Settings › Storage › Disk usage (storageCompaction.ts has the host call). After a pass
// the GOAT folders row measures again, so its sizes show what the pass freed.
import type { StorageCompaction } from "@goat2/contracts-rs";
import { SettingsRow } from "../../components/settings/settingsLayout";
import { Button } from "../../components/ui/button";
import { useWebT } from "../../i18n/index.ts";
import { formatBytes } from "../../lib/formatBytes";
import type { StorageCompactionControl } from "./storageCompaction.ts";

function useCompactionSummary(): (compaction: StorageCompaction) => string {
  const t = useWebT();
  return (c) => {
    if (c.candidates === 0) return t("settings.storage.compact.nothing");
    const parts = [
      t("settings.storage.compact.done", {
        count: c.threadsCompacted,
        total: c.candidates,
        files: c.looseFilesRemoved,
        before: formatBytes(c.logBytesBefore),
        after: formatBytes(c.logBytesAfter),
      }),
    ];
    if (c.threadsSkipped + c.threadsFailed > 0) parts.push(t("settings.storage.compact.leftAlone", { count: c.threadsSkipped + c.threadsFailed }));
    if (c.remaining > 0) parts.push(t("settings.storage.compact.remaining", { count: c.remaining }));
    return parts.join(" ");
  };
}

export function StorageCompactionRow({ control, onCompacted }: { readonly control: StorageCompactionControl; readonly onCompacted: () => void }) {
  const t = useWebT();
  const summary = useCompactionSummary();
  const { state, compact } = control;
  const compacting = state.kind === "compacting";
  const description = compacting
    ? t("settings.storage.compact.running")
    : state.kind === "compacted"
      ? summary(state.compaction)
      : t("settings.storage.compact.idle");
  const run = () => {
    void compact().then((done) => {
      if (done) onCompacted();
    });
  };
  return (
    <SettingsRow
      title={t("settings.storage.compact.title")}
      data-storage-compaction=""
      data-storage-compaction-state={state.kind}
      aria-busy={compacting || undefined}
      description={description}
      control={
        <Button variant="outline" size="xs" disabled={compacting} onClick={run}>
          {compacting ? t("settings.storage.compact.runningAction") : state.kind === "compacted" ? t("settings.storage.compact.again") : t("settings.storage.compact.action")}
        </Button>
      }
    >
      {state.kind === "failed" ? (
        <p role="alert" className="mt-2 text-xs text-destructive-foreground">
          {state.reason === "not_authorized" ? t("settings.storage.compact.notAuthorized") : state.message || t("settings.storage.compact.failed")}
        </p>
      ) : null}
    </SettingsRow>
  );
}
