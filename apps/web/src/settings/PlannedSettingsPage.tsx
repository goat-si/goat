// A settings section GOAT 2 has not built yet: its title and the Planned tag (planned/registry.ts), nothing behind it.
import { Planned } from "../planned/Planned.tsx";
import { INK, MUTED, text } from "../providers/ui.tsx";
import { useWebT } from "../i18n/index.ts";

export function PlannedSettingsPage({ label }: { label: string }) {
  const webT = useWebT();
  return (
    <div data-settings-page="planned" style={{ backgroundColor: "var(--goat2-surface, #FFFFFF)", display: "flex", flex: "1 1 0%", justifyContent: "center", minWidth: 0, overflow: "auto" }}>
      <div style={{ display: "flex", flexDirection: "column", gap: 8, maxWidth: 1180, paddingBlock: 28, paddingInline: 36, width: "100%", boxSizing: "border-box" }}>
        <div style={{ alignItems: "center", display: "flex", gap: 10 }}>
          <h1 style={{ margin: 0, ...text(20, INK, 600) }}>{label}</h1>
          <Planned id="settings-section" />
        </div>
        <div style={text(13, MUTED)}>{webT("settings.planned.description")}</div>
      </div>
    </div>
  );
}

