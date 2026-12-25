// Settings > Computer use, on a Mac running the desktop app: GOAT beside the app an agent holds in front.
import { useSyncExternalStore, type CSSProperties } from "react";
import { useWebT } from "../i18n/index.ts";
import { INK, MUTED, Toggle, text } from "../providers/ui.tsx";

interface AutoStage {
  readonly supported: boolean;
  readonly enabled: boolean;
  readonly saving: boolean;
  readonly failed: boolean;
}

let state: AutoStage | null = null;
const listeners = new Set<() => void>();
const publish = (next: AutoStage | null) => {
  state = next;
  for (const listener of [...listeners]) listener();
};
const desktop = () => (typeof window === "undefined" ? undefined : window.goat2Desktop);

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  // Read again each time the page opens: another window may have changed it.
  if (listeners.size === 1) {
    void desktop()?.getAutoStage?.().then(
      (saved) => publish({ ...saved, saving: false, failed: false }),
      () => publish(null),
    );
  }
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) state = null;
  };
}

function choose(enabled: boolean) {
  const save = desktop()?.setAutoStage;
  if (state === null || state.saving || !save) return;
  const before = state;
  publish({ ...before, enabled, saving: true, failed: false });
  void save(enabled).then(
    (saved) => publish({ ...saved, saving: false, failed: saved.enabled !== enabled }),
    () => publish({ ...before, saving: false, failed: true }),
  );
}

export function AutoStageCard({ cardStyle }: { readonly cardStyle: CSSProperties }) {
  const t = useWebT();
  const stage = useSyncExternalStore(subscribe, () => state, () => null);
  if (!stage?.supported) return null;
  const title = t("settings.computerUse.autoStage.title");
  return (
    <section id="computer-use-auto-stage" aria-label={title} data-cua-auto-stage-card="" style={cardStyle}>
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 16 }}>
        <div style={{ display: "flex", flexDirection: "column", gap: 4, minWidth: 0 }}>
          <h2 style={{ ...text(15, INK, 600), margin: 0 }}>{title}</h2>
          <p style={{ ...text(12, MUTED), margin: 0 }}>{t("settings.computerUse.autoStage.description")}</p>
        </div>
        <Toggle label={title} on={stage.enabled} disabled={stage.saving} onChange={choose} />
      </div>
      {stage.failed ? (
        <p role="alert" style={{ ...text(12, "var(--signal-danger)"), margin: 0 }}>
          {t("settings.computerUse.saveFailed")}
        </p>
      ) : null}
    </section>
  );
}
