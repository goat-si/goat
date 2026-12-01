import type { Goat2FleetView } from "./fleetAdapter";

export type FleetStatusFilter = "all" | "online" | "offline" | "attention";

export type FleetHostControlMode = "active" | "cordoned" | "draining";

export type FleetHostControlState = Readonly<Record<string, FleetHostControlMode>>;

export const FLEET_VIRTUALIZE_THRESHOLD = 12;

export function formatRelayBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"] as const;
  let value = bytes;
  let unitIndex = 0;
  while (value >= 1024 && unitIndex < units.length - 1) {
    value /= 1024;
    unitIndex += 1;
  }
  const unit = units[unitIndex] ?? "TB";
  if (unitIndex === 0) return `${Math.round(value)} ${unit}`;
  const formatted = value >= 100 ? Math.round(value).toString() : value.toFixed(1).replace(/\.0$/, "");
  return `${formatted} ${unit}`;
}

export function machineMatchesQuery(label: string, id: string, query: string): boolean {
  const normalized = query.trim().toLowerCase();
  if (normalized === "") return true;
  return label.toLowerCase().includes(normalized) || id.toLowerCase().includes(normalized);
}

export function machineMatchesStatusFilter(
  view: Goat2FleetView,
  machineId: string,
  live: boolean,
  filter: FleetStatusFilter,
): boolean {
  if (filter === "all") return true;
  const state = view.records.get(machineId)?.status.state;
  const machine = view.snapshot.machines.find((item) => item.id === machineId);
  if (filter === "online") {
    return live && state === "online";
  }
  if (filter === "offline") {
    return !live || state === "offline" || state === "goat_off";
  }
  return live && (state === "update_needed" || state === "blocked" || (machine?.attention ?? 0) > 0);
}

export interface VirtualWindow {
  readonly virtualized: boolean;
  readonly startIndex: number;
  readonly endIndex: number;
  readonly topSpacerHeight: number;
  readonly bottomSpacerHeight: number;
  readonly totalHeight: number;
}

export function computeVirtualWindow(
  totalCount: number,
  scrollTop: number,
  viewportHeight: number,
  rowHeight: number,
  overscan = 3,
): VirtualWindow {
  if (totalCount <= FLEET_VIRTUALIZE_THRESHOLD) {
    return {
      virtualized: false,
      startIndex: 0,
      endIndex: totalCount,
      topSpacerHeight: 0,
      bottomSpacerHeight: 0,
      totalHeight: totalCount * rowHeight,
    };
  }
  const safeRowHeight = Math.max(1, rowHeight);
  const totalHeight = totalCount * safeRowHeight;
  const maxScrollTop = Math.max(0, totalHeight - viewportHeight);
  const clampedScrollTop = Math.min(Math.max(0, scrollTop), maxScrollTop);
  const firstVisible = Math.floor(clampedScrollTop / safeRowHeight);
  const visibleCount = Math.max(1, Math.ceil(viewportHeight / safeRowHeight));
  const startIndex = Math.max(0, firstVisible - overscan);
  const endIndex = Math.min(totalCount, firstVisible + visibleCount + overscan);
  return {
    virtualized: true,
    startIndex,
    endIndex,
    topSpacerHeight: startIndex * safeRowHeight,
    bottomSpacerHeight: Math.max(0, (totalCount - endIndex) * safeRowHeight),
    totalHeight,
  };
}
