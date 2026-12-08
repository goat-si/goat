// FLEET-WIRE-3 (#4502): one live head row of the status view: a thread running or waiting on another machine whose
// card is not loaded here. It shows the host's short title and the machine; a click opens the machine-scoped key.
import type { FleetLiveHeadRow } from "@goat2/client";

export function SidebarLiveHeadRow(props: {
  readonly row: FleetLiveHeadRow;
  readonly active: boolean;
  readonly onOpen: (key: string) => void;
}) {
  const { row } = props;
  return (
    <li className="list-none" data-live-head-row={row.key} data-live-head-status={row.status}>
      <button
        type="button"
        data-sidebar-row={row.key}
        aria-current={props.active ? "page" : undefined}
        onClick={() => props.onOpen(row.key)}
        className={`flex h-9 w-full min-w-0 cursor-pointer items-center gap-2 rounded-md px-2.5 text-left text-sm text-sidebar-foreground hover:bg-sidebar-row-hover focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring ${
          props.active ? "bg-sidebar-row-selected" : ""
        }`}
      >
        <span dir="auto" className={`min-w-0 flex-1 truncate ${row.unreadAttention ? "font-semibold" : ""}`}>
          {row.title || row.threadId}
        </span>
        <span className="max-w-[45%] shrink-0 truncate text-xs text-sidebar-muted-foreground">{row.machine.name}</span>
      </button>
    </li>
  );
}
