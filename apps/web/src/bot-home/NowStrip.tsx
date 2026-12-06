// Bot home 'Now' strip: compact cards above pinned bots. A needs-you card shows the attention dot,
// one-line question, and Answer affordance; a running card shows title, live Working duration, remote
// machine name when applicable, and provider glyph. Clicking any card opens the thread.
import { useEffect, useState } from "react";
import type { ServerProviderEntry } from "@goat2/contracts-rs";
import { V1AgentProviderIcon } from "@v1/surfaces";
import { NeedsYouDot } from "../agents/AgentAvatar.tsx";
import type { ThreadCard } from "../host/wire.ts";
import { FAINT, INK, MUTED, text } from "../providers/ui.tsx";
import type { NowItem } from "./nowItems.ts";
import { threadKey } from "../host/threadIdentity.ts";
import { useWebT } from "../i18n/index.ts";

const oneLine = { minWidth: 0, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" } as const;

/** Format an elapsed millisecond duration into a compact working label ("12s", "3m", "1h 5m"). */
export function workingDurationLabel(elapsedMs: number): string {
  const seconds = Number.isFinite(elapsedMs) ? Math.max(0, Math.floor(elapsedMs / 1000)) : 0;
  if (seconds < 60) return seconds + "s";
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return minutes + "m";
  return Math.floor(minutes / 60) + "h " + (minutes % 60) + "m";
}

/** "Working 3m" from the run's start (card.activeRunStartedAt), plain "Working" while unknown; pauses when hidden. */
function WorkingFor({ startedAt }: { readonly startedAt: string | null | undefined }) {
  const t = useWebT();
  const startedMs = Date.parse(startedAt ?? "");
  const known = Number.isFinite(startedMs);
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!known) return;
    const id = setInterval(() => { if (document.visibilityState === "visible") setNow(Date.now()); }, 1000);
    return () => clearInterval(id);
  }, [known]);
  return <span data-now-working="" style={{ ...text(12, MUTED), flexShrink: 0 }}>{known ? t("botHome.nowWorkingDuration", { duration: workingDurationLabel(now - startedMs) }) : t("botHome.nowWorking")}</span>;
}

export function NowStrip({ items, providers, onOpen }: {
  readonly items: ReadonlyArray<NowItem>;
  readonly providers: ReadonlyArray<ServerProviderEntry> | null;
  readonly onOpen: (card: ThreadCard) => void;
}) {
  const t = useWebT();
  if (items.length === 0) return null;
  return (
    <section data-now-strip="" aria-label={t("botHome.nowLabel")} style={{ display: "flex", flexDirection: "column", gap: 6, padding: "4px 8px 10px" }}>
      {items.map((item) => {
        const { card } = item;
        const open = () => onOpen(card);
        const provider = providers?.find((p) => p.instanceId === card.engine.providerInstanceId) ?? null;
        const machine = card.machine?.name ?? null;
        const ariaLabel =
          item.kind === "needs-you"
            ? t("botHome.nowAnswerAria", { question: item.question, title: card.title })
            : t("botHome.nowWorkingAria", { title: card.title });
        return (
          <button
            key={threadKey(card.id, card.machine)}
            type="button"
            data-now-item={item.kind}
            data-now-thread={card.id}
            aria-label={ariaLabel}
            onClick={open}
            style={{
              appearance: "none",
              backgroundColor: "var(--goat2-surface, #FFFFFF)",
              border: "1px solid var(--goat2-border, #ECECEC)",
              borderRadius: 10,
              boxSizing: "border-box",
              cursor: "pointer",
              display: "flex",
              flexDirection: "column",
              gap: 2,
              padding: "8px 10px",
              textAlign: "left",
              width: "100%",
            }}
          >
            {item.kind === "needs-you" ? (
              <>
                <span style={{ alignItems: "center", display: "flex", gap: 6, minWidth: 0, width: "100%" }}>
                  <NeedsYouDot />
                  <span style={{ ...text(13, INK, 500), ...oneLine, flex: 1 }}>{item.question}</span>
                  <span
                    data-now-answer=""
                    style={{
                      ...text(12, INK, 500),
                      backgroundColor: "var(--goat2-surface, #FFFFFF)",
                      border: "1px solid var(--goat2-card-border, #E2E2E2)",
                      borderRadius: 999,
                      flexShrink: 0,
                      padding: "1px 8px",
                    }}
                  >
                    {t("botHome.nowAnswer")}
                  </span>
                </span>
                <span style={{ ...text(12, MUTED), ...oneLine, display: "block", width: "100%" }}>{machine ? `${card.title} · ${machine}` : card.title}</span>
              </>
            ) : (
              <>
                <span style={{ ...text(13, INK, 500), ...oneLine, display: "block", width: "100%" }}>{card.title}</span>
                <span style={{ alignItems: "center", display: "flex", gap: 6, minWidth: 0, width: "100%" }}>
                  <WorkingFor startedAt={card.activeRunStartedAt} />
                  {machine ? <span style={{ ...text(12, FAINT), ...oneLine }}>{machine}</span> : null}
                  <span style={{ marginLeft: "auto", display: "inline-flex", flexShrink: 0 }}>
                    <V1AgentProviderIcon provider={provider} driver={provider?.driver ?? null} />
                  </span>
                </span>
              </>
            )}
          </button>
        );
      })}
    </section>
  );
}
