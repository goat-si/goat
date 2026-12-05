import type { CSSProperties } from "react";
import { useWebT } from "../../../../i18n/index.ts";
import type { Goat2FleetView } from "./fleetAdapter";
import { shouldShowRelayCap } from "../../../../fleet/fleetControlMeta.ts";
import { formatRelayBytes, type FleetHostControlMode } from "./fleetHelpers";

const FONT = '"SF Pro", system-ui, sans-serif';
const INK = "var(--goat2-ink, #0D0D0D)";
const MUTED = "var(--goat2-muted, #5D5D5D)";
const FAINT = "var(--goat2-faint, #8F8F8F)";

const textStyle = (size: number, line: number, color: string, weight?: number): CSSProperties => ({
  boxSizing: "border-box",
  color,
  fontFamily: FONT,
  fontSize: size,
  lineHeight: `${line}px`,
  ...(weight === undefined ? {} : { fontWeight: weight, fontVariationSettings: `"wght" ${weight}` }),
});

export function FleetSummaryStrip(props: {
  readonly view: Goat2FleetView;
  readonly cordonedCount?: number | undefined;
  readonly drainingCount?: number | undefined;
  readonly drainedCount?: number | undefined;
  readonly compact?: boolean | undefined;
}) {
  const webT = useWebT();
  const { view, cordonedCount = 0, drainingCount = 0, drainedCount = 0, compact = false } = props;
  const isSingleMachine = view.snapshot.machines.length <= 1;
  const showRelay = !isSingleMachine || view.relayTotalBytesToday !== null;
  const showHome = !isSingleMachine || view.homeMachineName !== null;
  const showControls = cordonedCount > 0 || drainingCount > 0 || drainedCount > 0;

  if (!showRelay && !showHome && !showControls) {
    return null;
  }

  const relayLabel = view.relayTotalBytesToday === null ? "—" : formatRelayBytes(view.relayTotalBytesToday);
  const homeLabel = view.homeMachineName ?? webT("fleet.strip.notReported");

  return (
    <div
      data-fleet-summary-strip=""
      style={{
        alignItems: "center",
        backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
        borderRadius: compact ? 0 : 10,
        boxShadow: compact
          ? "var(--goat2-analysis-rule, #E6EBEF) 0px -1px 0px inset"
          : "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
        boxSizing: "border-box",
        display: "flex",
        flexShrink: 0,
        flexWrap: "wrap",
        gap: "8px 20px",
        justifyContent: "space-between",
        paddingBlock: compact ? 8 : 9,
        paddingInline: compact ? 28 : 14,
        width: "100%",
      }}
    >
      {showRelay || showHome ? (
        <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: "6px 20px", minWidth: 0 }}>
          {showRelay ? (
            <div
              data-fleet-relay-today=""
              style={{ alignItems: "baseline", display: "inline-flex", flexWrap: "wrap", gap: 6 }}
            >
              <span style={textStyle(12, 16, FAINT, 500)}>{webT("fleet.table.pathRelay")}</span>
              <span style={textStyle(12, 16, MUTED)}>{webT("relay.scope")}</span>
              <span
                style={{
                  ...textStyle(13, 18, view.relayTotalBytesToday === null ? MUTED : INK, 600),
                  fontVariantNumeric: "tabular-nums",
                }}
              >
                {relayLabel}
              </span>
              {view.relay?.capBytes != null && shouldShowRelayCap(view.relay) ? <span data-fleet-relay-warning="">{webT("relay.fleetWarning", { threshold: formatRelayBytes(view.relay.capBytes) })}</span> : null}
            </div>
          ) : null}
          {showRelay && showHome ? (
            <div
              aria-hidden
              style={{ backgroundColor: "var(--goat2-border, #ECECEC)", flexShrink: 0, height: 12, width: 1 }}
            />
          ) : null}
          {showHome ? (
            <div
              data-fleet-home-summary=""
              style={{ alignItems: "baseline", display: "inline-flex", gap: 6, minWidth: 0 }}
            >
              <span style={textStyle(12, 16, FAINT, 500)}>{webT("fleet.strip.homePrefix")}</span>
              <span
                style={{
                  ...textStyle(13, 18, view.homeMachineName === null ? MUTED : INK, 500),
                  overflow: "hidden",
                  textOverflow: "ellipsis",
                  whiteSpace: "nowrap",
                }}
              >
                {homeLabel}
              </span>
            </div>
          ) : null}
        </div>
      ) : null}

      {showControls ? (
        <div
          data-fleet-control-summary=""
          style={{ alignItems: "center", display: "inline-flex", gap: 10, ...textStyle(12, 16, MUTED) }}
        >
          {cordonedCount > 0 ? (
            <span style={{ fontVariantNumeric: "tabular-nums" }}>
              {webT("fleet.controls.cordonedCount", { count: cordonedCount })}
            </span>
          ) : null}
          {drainingCount > 0 ? (
            <span style={{ fontVariantNumeric: "tabular-nums" }}>
              {webT("fleet.controls.drainingCount", { count: drainingCount })}
            </span>
          ) : null}
          {drainedCount > 0 ? (
            <span style={{ fontVariantNumeric: "tabular-nums" }}>
              {webT("fleet.controls.drainedCount", { count: drainedCount })}
            </span>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

/** Neutral inline tag on the Home host row (never a colored pill or one-sided accent bar). */
export function HomeHostTag() {
  const webT = useWebT();
  return (
    <span
      data-fleet-home-tag=""
      style={{
        backgroundColor: "var(--goat2-surface-muted, #F3F3F3)",
        borderRadius: 6,
        boxShadow: "var(--goat2-border, #ECECEC) 0px 0px 0px 1px inset",
        boxSizing: "border-box",
        color: MUTED,
        flexShrink: 0,
        fontFamily: FONT,
        fontSize: 11,
        fontWeight: 500,
        lineHeight: "15px",
        paddingBlock: 2,
        paddingInline: 6,
        whiteSpace: "nowrap",
      }}
    >
      {webT("fleet.strip.homeTag")}
    </span>
  );
}

/** Subtle neutral status chip shown when a host is cordoned, draining, or drained. */
export function HostControlTag({ mode }: { readonly mode: FleetHostControlMode }) {
  const webT = useWebT();
  if (mode === "active") return null;
  const label =
    mode === "cordoned"
      ? webT("fleet.controls.cordonedTag")
      : mode === "draining"
        ? webT("fleet.controls.drainingTag")
        : webT("fleet.controls.drainedTag");
  return (
    <span
      data-fleet-control-tag={mode}
      style={{
        backgroundColor: "var(--goat2-surface-subtle, #FAFAFA)",
        borderRadius: 6,
        boxShadow: "var(--goat2-border-strong, #DADADA) 0px 0px 0px 1px inset",
        boxSizing: "border-box",
        color: MUTED,
        flexShrink: 0,
        fontFamily: FONT,
        fontSize: 11,
        fontWeight: 500,
        lineHeight: "15px",
        paddingBlock: 2,
        paddingInline: 6,
        whiteSpace: "nowrap",
      }}
    >
      {label}
    </span>
  );
}
