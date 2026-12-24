// Dedicated Master-Detail Inbox mode (`mode: "inbox"`): mounts the unified InboxSidebar inside
// <P.Frame sidebar={...}> (with shared resizable sidebar width) and the interactive InboxDetail
// inside the main floating well, matching Bots, Threads, Settings, UsageMode, and PullsMode.
import { useState, type ReactNode } from "react";
import {
  V1Boundary,
  V1InboxDetail,
  V1InboxSidebar,
  type V1InboxFilter,
} from "../surfaces.ts";
import * as P from "../paper/parts.tsx";
import "../motion/microMotion.css";

export interface InboxModeProps {
  readonly top: ReactNode;
  readonly rail: ReactNode;
  readonly onOpenThread: (threadId: string) => void;
  readonly onOpenComputerUseSettings?: () => void;
  /** Optional wrapper from App.tsx (`wrapFrameSidebar`) for responsive overlay + resize handle. Pass `null` to hide sidebar when collapsed. */
  readonly wrapSidebar?: ((content: ReactNode) => ReactNode) | null;
}

export function InboxMode({
  top,
  rail,
  onOpenThread,
  onOpenComputerUseSettings,
  wrapSidebar,
}: InboxModeProps) {
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<V1InboxFilter>("all");
  const [skipOrder, setSkipOrder] = useState<ReadonlyArray<string>>([]);

  const handleSkipItem = (id: string, activeIds?: ReadonlyArray<string>) => {
    setSkipOrder((prev) => {
      const active = activeIds ? new Set(activeIds) : null;
      return [...prev.filter((item) => item !== id && (active === null || active.has(item))), id];
    });
  };

  const sidebarPanel = (
    <P.Sidebar>
      <V1Boundary
        data-inbox-sidebar-root=""
        style={{
          display: "flex",
          flex: 1,
          flexDirection: "column",
          minHeight: 0,
          minWidth: 0,
          height: "100%",
        }}
      >
        <V1InboxSidebar
          selectedKey={selectedKey}
          onSelectKey={setSelectedKey}
          query={query}
          onQueryChange={setQuery}
          filter={filter}
          onFilterChange={setFilter}
          skipOrder={skipOrder}
        />
      </V1Boundary>
    </P.Sidebar>
  );

  const sidebar =
    wrapSidebar === null
      ? null
      : wrapSidebar
        ? wrapSidebar(sidebarPanel)
        : sidebarPanel;

  return (
    <P.Frame
      floor="page"
      top={top}
      rail={rail}
      sidebar={sidebar}
      main={
        <V1Boundary
          data-inbox-main=""
          data-goat-view-enter=""
          style={{
            display: "flex",
            flex: 1,
            flexDirection: "column",
            minHeight: 0,
            minWidth: 0,
            height: "100%",
          }}
        >
          <V1InboxDetail
            selectedKey={selectedKey}
            onSelectKey={setSelectedKey}
            query={query}
            filter={filter}
            onClearFilters={() => {
              setQuery("");
              setFilter("all");
            }}
            skipOrder={skipOrder}
            onSkipItem={handleSkipItem}
            onOpenThread={onOpenThread}
            {...(onOpenComputerUseSettings ? { onOpenComputerUseSettings } : {})}
          />
        </V1Boundary>
      }
    />
  );
}
