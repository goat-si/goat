// Shell for a surface that is not built yet (docs/structure/60_planned.md): real layout from the board,
// control disabled, a small "Planned" tag and a one-line tooltip. No fake data behind it.
import type { El } from "../paper/parts.tsx";
import { PLANNED, type PlannedId } from "./registry.ts";
import { webT, useWebT } from "../i18n/index.ts";

const plannedKeys = {
  machines: "planned.machines", "settings-section": "planned.settings-section", activity: "planned.activity",
  "pull-requests": "planned.pull-requests", routines: "planned.routines", "files-office": "planned.files-office",
  "files-archive": "planned.files-archive", "panel-pull-requests": "planned.panel-pull-requests",
  "machines-run-agents": "planned.machines-run-agents", "machines-connect": "planned.machines-connect",
  "machines-phone-notifications": "planned.machines-phone-notifications", "machines-pairing": "planned.machines-pairing",
  "machines-add": "planned.machines-add",
} as const satisfies Record<PlannedId, Parameters<typeof webT>[0]>;

const translatedTooltip = (id: PlannedId) => webT("planned.tooltip", { what: webT(plannedKeys[id]) });

/** Props for a control that is unavailable and should not be exposed. */
export function hiddenProps(id: string): El {
  return { "data-goat2-hidden-control": id, "aria-hidden": true, tabIndex: -1 };
}

/** Props for a board control that is a shell: disabled, described, does nothing. */
export function plannedProps(id: PlannedId): El {
  return {
    "aria-disabled": true,
    "aria-label": translatedTooltip(id),
    title: translatedTooltip(id),
    "data-planned": id,
    onClick: (e) => e.preventDefault(),
  };
}

export function Planned({ id, style }: { id: PlannedId; style?: React.CSSProperties }) {
  const t = useWebT();
  const tooltip = t("planned.tooltip", { what: t(plannedKeys[id]) });
  return (
    <span title={tooltip} data-planned-tag={id} aria-label={t("planned.aria", { what: tooltip })}
      style={{ display: "inline-flex", alignItems: "center", height: 16, paddingInline: 5, borderRadius: 4, background: "var(--goat2-surface-muted, #F3F3F3)", color: "var(--goat2-faint, #8F8F8F)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 10.5, lineHeight: "16px", fontWeight: 500, letterSpacing: 0.1, whiteSpace: "nowrap", cursor: "default", ...style }}>
      {PLANNED[id].state === "undecided" ? t("planned.undecided") : t("settings.account.plannedBadge")}
    </span>
  );
}
