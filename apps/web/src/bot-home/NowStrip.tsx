// The bot home's 'Now' strip (owner 2026-11-30 decisions; no Paper board: built from Paper tokens and docs/DESIGN.md):
// compact cards above the pinned bots. A needs-you card shows the blue dot, the question on one line and Answer; a running
// card shows the thread's title, then Working, the machine (for another machine's card) and the provider logo. Tapping a
// card (or Answer) opens it: a bot's thread in bot home, any other thread in thread mode, where the composer dock asks.
import { useEffect, useState, type KeyboardEvent } from "react";
import type { ServerProviderEntry } from "@goat2/contracts-rs";
import { V1AgentProviderIcon } from "@v1/surfaces";
import { NeedsYouDot } from "../agents/AgentAvatar.tsx";
import type { ThreadCard } from "../host/wire.ts";
import { FAINT, INK, MUTED, text } from "../providers/ui.tsx";
import type { NowItem } from "./nowItems.ts";

const oneLine = { minWidth: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" } as const;

/** v1 client-runtime formatWorkingDurationLabel (state/models.ts:443-449 @916b5ccc1b2). */
export function workingDurationLabel(elapsedMs: number): string {
  const seconds = Number.isFinite(elapsedMs) ? Math.max(0, Math.floor(elapsedMs / 1000)) : 0;
  if (seconds < 60) return seconds + "s";
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return minutes + "m";
  return Math.floor(minutes / 60) + "h " + (minutes % 60) + "m";
}

/** "Working 3m" from the run's start (card.activeRunStartedAt), plain "Working" while unknown; the clock rests while
 * the window is hidden (as v1's useVisibleSecondClock). */
function WorkingFor({ startedAt }: { readonly startedAt: string | null | undefined }) {
  const startedMs = Date.parse(startedAt ?? "");
  const known = Number.isFinite(startedMs);
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!known) return;
    const id = setInterval(() => { if (document.visibilityState === "visible") setNow(Date.now()); }, 1000);
    return () => clearInterval(id);
  }, [known]);
  return <span data-now-working="" style={{ ...text(12, MUTED), flexShrink: 0 }}>{known ? "Working " + workingDurationLabel(now - startedMs) : "Working"}</span>;
}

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
            style={{ backgroundColor: "var(--goat2-surface, #FFFFFF)", border: "1px solid var(--goat2-border, #ECECEC)", borderRadius: 10, cursor: "pointer", display: "flex", flexDirection: "column", gap: 2, padding: "8px 10px" }}>
            {item.kind === "needs-you" ? (
              <>
                <div style={{ alignItems: "center", display: "flex", gap: 6, minWidth: 0 }}>
                  <NeedsYouDot />
                  <span style={{ ...text(13, INK, 500), ...oneLine, flex: 1 }}>{item.question}</span>
                  <button type="button" data-now-answer="" aria-label={`Answer: ${item.question} (${card.title})`} onClick={(e) => { e.stopPropagation(); open(); }}
                    style={{ ...text(12, INK, 500), backgroundColor: "var(--goat2-surface, #FFFFFF)", border: "1px solid var(--goat2-card-border, #E2E2E2)", borderRadius: 999, cursor: "pointer", flexShrink: 0, padding: "1px 8px" }}>
                    Answer
                  </button>
                </div>
                <div style={{ ...text(12, MUTED), ...oneLine }}>{machine ? `${card.title} · ${machine}` : card.title}</div>
              </>
            ) : (
              <>
                <div style={{ ...text(13, INK, 500), ...oneLine }}>{card.title}</div>
                <div style={{ alignItems: "center", display: "flex", gap: 6, minWidth: 0 }}>
                  <WorkingFor startedAt={card.activeRunStartedAt} />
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
