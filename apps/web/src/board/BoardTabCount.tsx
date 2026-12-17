// The board's needs-you count (Cycle 06), loaded with the lazy board chunk (its store subscription included) and shown
// only while something needs the person: after the right panel's Board tab title ("tab"), pinned to the header's panel
// toggle while the panel is closed ("toggle"), or as a small "Board N" button that opens the Board tab when the open panel
// has none ("chip").
import "../i18n/groups/board.ts";
import "./board.css";
import type { MachineRef } from "@goat2/contracts-rs";
import { useWebT } from "../i18n/index.ts";
import { boardStoreOfThread, useBoardAttentionCount, type BoardStore } from "../features/board/index.ts";

export interface BoardTabCountProps {
  readonly client: unknown;
  readonly threadId: string;
  readonly machine?: MachineRef | null | undefined;
  /** The element id the Board tab or the panel toggle names in aria-describedby ("tab", "toggle"). */
  readonly id?: string | undefined;
  readonly placement: "tab" | "toggle" | "chip";
  /** "chip": opens the thread's Board tab. */
  readonly onOpen?: (() => void) | undefined;
}

function Count({ store, id, placement, onOpen }: Omit<BoardTabCountProps, "client" | "threadId"> & { readonly store: BoardStore }) {
  const t = useWebT();
  const count = useBoardAttentionCount(store);
  if (count <= 0) return null;
  const label = t("board.attention") + " " + count;
  if (placement === "chip") {
    return (
      <button type="button" className="board-count-chip" data-board-count={count} data-board-count-placement="chip"
        aria-label={t("board.open") + ", " + label} onClick={onOpen}>
        <span aria-hidden="true">{t("board.title")}</span>
        <span aria-hidden="true" className="board-count-chip__count">{count}</span>
      </button>
    );
  }
  return (
    <span id={id} className={"board-count board-count--" + placement} data-board-count={count} data-board-count-placement={placement}>
      <span aria-hidden="true">{count}</span>
      <span className="board-count__label">{label}</span>
    </span>
  );
}

export function BoardTabCount({ client, threadId, machine, ...rest }: BoardTabCountProps) {
  const store = boardStoreOfThread(client, threadId, null, machine);
  return store ? <Count store={store} {...rest} /> : null;
}
