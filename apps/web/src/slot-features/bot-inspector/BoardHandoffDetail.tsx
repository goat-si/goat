// Board handoff detail for one Bot Inspector task (Cycle 06), loaded only when the person opens it (its own chunk,
// <= 26,000 B gzip; apps/web/scripts/check-entry-bundle.mjs LAZY_FACADE_BUDGETS). It reads the bot's board once: the
// task's membership, the newest instruction addressed to it (what was handed off) and its newest report. Event text is
// plain React text; external text carries a neutral badge and its source.
import { useState, useSyncExternalStore, type KeyboardEvent } from "react";
import type { BoardEvent, BoardMembership } from "@goat2/contracts-rs";
import type { HostClient } from "../../host/client.ts";
import { Dialog, DialogPopup, DialogTitle } from "../../components/ui/dialog.tsx";
import { XIcon } from "../../components/solar/index.tsx";
import { useWebT } from "../../i18n/index.ts";
import "../../i18n/groups/board.ts";

type State =
  | { readonly status: "loading" }
  | { readonly status: "failed" }
  | { readonly status: "ready"; readonly member: BoardMembership | undefined; readonly events: readonly BoardEvent[] };
const loading: State = { status: "loading" };

function createStore(client: HostClient, boardId: string, memberId: string) {
  let state: State = loading;
  let version = 0;
  const listeners = new Set<() => void>();
  const publish = (next: State) => { state = next; listeners.forEach((listener) => listener()); };
  const load = () => {
    version += 1;
    const current = version;
    publish(loading);
    void Promise.all([
      client.boardAction({ action: "members", input: { boardId, includeInactive: false } }),
      client.boardAction({ action: "read", input: { boardId, limit: 50 } }),
    ]).then(([members, read]) => {
      if (current !== version) return;
      const m = members.ok ? members.value?.boardAction : undefined;
      const r = read.ok ? read.value?.boardAction : undefined;
      publish(m?.action === "members" && r?.action === "read"
        ? { status: "ready", member: m.result.members.find((item) => item.memberId === memberId), events: r.result.events }
        : { status: "failed" });
    }, () => { if (current === version) publish({ status: "failed" }); });
  };
  return {
    load,
    snapshot: () => state,
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      if (listeners.size === 1) load();
      return () => { listeners.delete(listener); if (listeners.size === 0) version += 1; };
    },
  };
}

const SECTION = { display: "flex", flexDirection: "column", gap: 4 } as const;
const LABEL = { margin: 0, color: "var(--fg-muted)", fontSize: 12, fontWeight: 500 } as const;
const TEXT = { margin: 0, whiteSpace: "pre-wrap", overflowWrap: "anywhere" } as const;
const BADGE = { alignSelf: "flex-start", border: "1px solid var(--border-bevel-inner)", borderRadius: "var(--radius-mark)", color: "var(--fg-secondary)", fontSize: 12, padding: "0 6px" } as const;
const BUTTON = { border: "1px solid var(--border-bevel-inner)", borderRadius: "calc(var(--radius-control) - 2px)", background: "var(--surface-bevel-inner)", color: "var(--fg-primary)", font: "inherit", fontSize: 12, height: 28, padding: "0 10px", cursor: "pointer" } as const;

/** The same IME check as ui-state/ime.ts (not importable from a feature). */
const composing = (event: KeyboardEvent) => event.nativeEvent.isComposing || event.keyCode === 229 || event.nativeEvent.keyCode === 229;

export function BoardHandoffDetail({ client, boardId, memberId, onClose }: { readonly client: HostClient; readonly boardId: string; readonly memberId: string; readonly onClose: () => void }) {
  const t = useWebT();
  const [store] = useState(() => createStore(client, boardId, memberId));
  const state = useSyncExternalStore(store.subscribe, store.snapshot, () => loading);
  const events = state.status === "ready" ? state.events : [];
  const latest = (keep: (event: BoardEvent) => boolean) => events.filter(keep).reduce<BoardEvent | undefined>((best, event) => (best && best.seq > event.seq ? best : event), undefined);
  const instruction = latest((event) => event.kind === "instruction" && event.to.includes(memberId));
  const report = latest((event) => event.author.kind === "member" && event.author.memberId === memberId);
  const body = (event: BoardEvent) => (
    <>
      {event.provenance.kind === "untrusted_data" ? <span style={BADGE} data-board-external="">{t("board.external") + " · " + event.provenance.source}</span> : null}
      <p style={TEXT}>{event.text}</p>
    </>
  );
  return (
    <Dialog open onOpenChange={(open) => { if (!open) onClose(); }}>
      <DialogPopup showCloseButton={false} data-board-handoff={memberId}
        onKeyDownCapture={(event) => {
          // An Escape that ends an IME composition must not close the dialog.
          if (composing(event)) { if (event.key === "Escape") event.stopPropagation(); return; }
          if (event.key === "Escape") { event.stopPropagation(); onClose(); }
        }}
        style={{ background: "var(--surface-popover)", border: "1px solid var(--border-subtle)", color: "var(--fg-primary)", display: "flex", flexDirection: "column", fontSize: 13, gap: 12, maxHeight: "calc(100dvh - 2rem)", padding: 16 }}>
        <div style={{ alignItems: "center", display: "flex", gap: 8 }}>
          <DialogTitle style={{ flex: "1 1 0%", fontSize: 14, fontWeight: 600, margin: 0 }}>{t("board.handoff")}</DialogTitle>
          <button type="button" className="goat2-btn goat2-btn--icon" onClick={onClose} aria-label={t("board.close")}><XIcon size={16} aria-hidden="true" /></button>
        </div>
        {state.status === "loading" ? <p role="status" style={{ ...TEXT, color: "var(--fg-muted)" }}>{t("board.loading")}</p> : null}
        {state.status === "failed" ? (
          <div role="alert" style={{ alignItems: "center", color: "var(--goat2-danger)", display: "flex", gap: 8 }}>
            <span>{t("board.loadFailed")}</span>
            <button type="button" style={BUTTON} onClick={store.load}>{t("board.retry")}</button>
          </div>
        ) : null}
        {state.status === "ready" ? (
          <div style={{ display: "grid", gap: 12, minHeight: 0, overflowY: "auto", overscrollBehavior: "contain" }}>
            {state.member ? <p style={{ ...LABEL, fontVariantNumeric: "tabular-nums" }}>{t("board.handoffFrom", { seq: state.member.joinedAtSeq })}</p> : null}
            {instruction ? <section style={SECTION} data-board-handoff-instruction={instruction.seq}><h4 style={LABEL}>{t("board.kind.instruction")}</h4>{body(instruction)}</section> : null}
            {report ? <section style={SECTION} data-board-handoff-report={report.seq}><h4 style={LABEL}>{t("board.latestReport")}</h4>{body(report)}</section> : null}
            {!instruction && !report ? <p style={{ ...TEXT, color: "var(--fg-muted)" }}>{t("board.noHandoff")}</p> : null}
          </div>
        ) : null}
      </DialogPopup>
    </Dialog>
  );
}

export default BoardHandoffDetail;
