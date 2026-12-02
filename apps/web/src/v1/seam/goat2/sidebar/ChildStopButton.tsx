import type { ScopedThreadRef } from "@goat/contracts";

/** A row action remains in the tab order while visually collapsed. */
export function ChildStopButton(props: {
  readonly threadRef: ScopedThreadRef;
  readonly title: string;
  readonly parentTitle: string;
  readonly selected: boolean;
  readonly stopping: boolean;
  readonly disabled: boolean;
  readonly onStop: (ref: ScopedThreadRef) => void;
}) {
  return (
    <span className={props.selected || props.stopping
      ? "inline-flex items-center"
      : "pointer-events-none flex w-0 overflow-hidden opacity-0 group-any-hover/sidebar-row:pointer-events-auto group-any-hover/sidebar-row:w-auto group-any-hover/sidebar-row:opacity-100 group-has-[:focus-visible]/sidebar-row:pointer-events-auto group-has-[:focus-visible]/sidebar-row:w-auto group-has-[:focus-visible]/sidebar-row:opacity-100"}>
      <button type="button" aria-label={`Stop ${props.title} under ${props.parentTitle} (${props.threadRef.threadId})`}
        disabled={props.disabled} onPointerDown={(event) => event.stopPropagation()}
        onClick={(event) => { event.stopPropagation(); props.onStop(props.threadRef); }}
        className="rounded px-1 text-xs text-secondary-label hover:bg-sidebar-row-hover hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-60">
        {props.stopping ? "Stopping…" : "Stop"}
      </button>
    </span>
  );
}
