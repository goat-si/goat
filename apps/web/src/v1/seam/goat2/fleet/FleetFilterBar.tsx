import type { CSSProperties } from "react";
import type { FleetStatusFilter } from "./fleetHelpers";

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

const FILTER_OPTIONS: ReadonlyArray<{ readonly id: FleetStatusFilter; readonly label: string }> = [
  { id: "all", label: "All" },
  { id: "online", label: "Online" },
  { id: "offline", label: "Offline" },
  { id: "attention", label: "Attention" },
];

export function FleetFilterBar(props: {
  readonly query: string;
  readonly onQueryChange: (value: string) => void;
  readonly statusFilter: FleetStatusFilter;
  readonly onStatusFilterChange: (filter: FleetStatusFilter) => void;
  readonly totalCount: number;
  readonly matchedCount: number;
}) {
  const { query, onQueryChange, statusFilter, onStatusFilterChange, totalCount, matchedCount } = props;
  const filtered = query.trim() !== "" || statusFilter !== "all";

  return (
    <div
      data-fleet-filter-bar=""
      style={{
        alignItems: "center",
        boxSizing: "border-box",
        display: "flex",
        flexWrap: "wrap",
        gap: 10,
        justifyContent: "space-between",
        width: "100%",
      }}
    >
      <label
        style={{
          alignItems: "center",
          backgroundColor: "var(--goat2-input-bg, #EDEDED)",
          borderRadius: 8,
          boxSizing: "border-box",
          display: "flex",
          flex: "1 1 220px",
          gap: 8,
          height: 32,
          maxWidth: 340,
          minWidth: 180,
          paddingInline: 10,
        }}
      >
        <svg width="14" height="14" viewBox="0 0 24 24" aria-hidden style={{ flexShrink: 0 }}>
          <circle cx="11" cy="11" r="7" fill="none" stroke={FAINT} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
          <path d="m20 20-3.5-3.5" fill="none" stroke={FAINT} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
        <input
          type="search"
          value={query}
          onChange={(event) => onQueryChange(event.target.value)}
          placeholder="Search hosts…"
          aria-label="Filter hosts by name"
          data-fleet-host-search=""
          style={{ all: "unset", flex: "1 1 0%", minWidth: 0, ...textStyle(12, 17, INK) }}
        />
      </label>

      <div style={{ alignItems: "center", display: "flex", flexWrap: "wrap", gap: 10 }}>
        {filtered ? (
          <span
            data-fleet-filter-count=""
            style={{ ...textStyle(12, 16, FAINT), fontVariantNumeric: "tabular-nums", whiteSpace: "nowrap" }}
          >
            Showing {matchedCount} of {totalCount}
          </span>
        ) : null}

        <div
          role="group"
          aria-label="Filter hosts by status"
          data-fleet-status-filters=""
          style={{
            backgroundColor: "var(--goat2-seg-track, #F3F3F3)",
            borderRadius: 8,
            boxSizing: "border-box",
            display: "inline-flex",
            padding: 2,
          }}
        >
          {FILTER_OPTIONS.map((option) => {
            const active = statusFilter === option.id;
            return (
              <button
                key={option.id}
                type="button"
                aria-pressed={active}
                data-fleet-status-filter={option.id}
                onClick={() => onStatusFilterChange(option.id)}
                style={{
                  all: "unset",
                  borderRadius: 6,
                  boxSizing: "border-box",
                  cursor: "pointer",
                  paddingBlock: 4,
                  paddingInline: 9,
                  whiteSpace: "nowrap",
                  ...(active
                    ? {
                        backgroundColor: "var(--goat2-seg-active, #FFFFFF)",
                        boxShadow: "var(--goat2-shadow-pill, #0000001F 0px 1px 2px)",
                      }
                    : {}),
                  ...textStyle(12, 16, active ? INK : MUTED, 500),
                }}
              >
                {option.label}
              </button>
            );
          })}
        </div>
      </div>
    </div>
  );
}
