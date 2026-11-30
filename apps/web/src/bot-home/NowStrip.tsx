// The bot home's 'Now' strip (owner 2026-11-30 decisions; no Paper board: built from Paper tokens and docs/DESIGN.md):
// compact cards above the pinned bots. A needs-you card shows the blue dot, the question on one line and Answer; a running
// card shows the thread's title, then Working, the machine (for another machine's card) and the provider logo. Tapping a
// card (or Answer) opens it: a bot's thread in bot home, any other thread in thread mode, where the composer dock asks.
import type { KeyboardEvent } from "react";
import type { ServerProviderEntry } from "@goat2/contracts-rs";
import { V1AgentProviderIcon } from "@v1/surfaces";
import { NeedsYouDot } from "../agents/AgentAvatar.tsx";
import type { ThreadCard } from "../host/wire.ts";
import { FAINT, INK, MUTED, text } from "../providers/ui.tsx";
import type { NowItem } from "./nowItems.ts";

const oneLine = { minWidth: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" } as const;

export function NowStrip({ items, providers, onOpen }: {
  readonly items: ReadonlyArray<NowItem>;
  readonly providers: ReadonlyArray<ServerProviderEntry> | null;
  readonly onOpen: (card: ThreadCard) => void;
}) {
  if (items.length === 0) return null;
  return (
    <section data-now-strip="" aria-label="Now" style={{ display: "flex", flexDirection: "column", gap: 6, padding: "4px 8px 10px" }}>
      {items.map((item) => {
        const { card } = item;
        const open = () => onOpen(card);
        const onKeyDown = (e: KeyboardEvent) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); open(); } };
        const provider = providers?.find((p) => p.instanceId === card.engine.providerInstanceId) ?? null;
        const machine = card.machine?.name ?? null;
        return (
          // A needs-you card's one control is its Answer button (a click anywhere on the card does the same for the
          // mouse); a running card has no inner control, so the card itself is the button (cc-03 P3: no button in a button).
          <div key={card.id} data-now-item={item.kind} data-now-thread={card.id} onClick={open}
            {...(item.kind === "running" ? { role: "button", tabIndex: 0, onKeyDown, "aria-label": `${card.title}, working` } : {})}
            style={{ backgroundColor: "#FFFFFF", border: "1px solid #ECECEC", borderRadius: 10, cursor: "pointer", display: "flex", flexDirection: "column", gap: 2, padding: "8px 10px" }}>
            {item.kind === "needs-you" ? (
              <>
                <div style={{ alignItems: "center", display: "flex", gap: 6, minWidth: 0 }}>
                  <NeedsYouDot />
                  <span style={{ ...text(13, INK, 500), ...oneLine, flex: 1 }}>{item.question}</span>
                  <button type="button" data-now-answer="" aria-label={`Answer: ${item.question} (${card.title})`} onClick={(e) => { e.stopPropagation(); open(); }}
                    style={{ ...text(12, INK, 500), backgroundColor: "#FFFFFF", border: "1px solid #E2E2E2", borderRadius: 999, cursor: "pointer", flexShrink: 0, padding: "1px 8px" }}>
                    Answer
                  </button>
                </div>
                <div style={{ ...text(12, MUTED), ...oneLine }}>{machine ? `${card.title} · ${machine}` : card.title}</div>
              </>
            ) : (
              <>
                <div style={{ ...text(13, INK, 500), ...oneLine }}>{card.title}</div>
                <div style={{ alignItems: "center", display: "flex", gap: 6, minWidth: 0 }}>
                  <span style={{ ...text(12, MUTED), flexShrink: 0 }}>Working</span>
                  {machine ? <span style={{ ...text(12, FAINT), ...oneLine }}>{machine}</span> : null}
                  <span style={{ marginLeft: "auto", display: "inline-flex", flexShrink: 0 }}>
                    <V1AgentProviderIcon provider={provider} driver={provider?.driver ?? null} />
                  </span>
                </div>
              </>
            )}
          </div>
        );
      })}
    </section>
  );
}
