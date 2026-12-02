// Adapted from GOAT 1 PreviewSessionStack / AgentScreenCard @ aff016ec4486.
import { useEffect, useState } from "react";
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { ThreadId, type AssetResource } from "@goat/contracts";
import type { ScreenCellImageRef } from "@goat2/contracts-rs";
import { useWebT } from "../../../../i18n/index.ts";
import { useRightPanelStore } from "../../../rightPanelStore.ts";
import { buildNativeAppIconRef, NativeAppLogo } from "../../assets/NativeAppLogo.tsx";
import { useAssetUrls } from "../../assets/assetUrls.ts";
import { readGoat2ThreadBrowser } from "../../previewStateStore.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { sanitizeMediaUrl } from "../timeline/assetUrl.ts";
import { TimelineThreadContext } from "../timeline/threadContext.ts";
import { useComputerUseSessions } from "./useComputerUseSessions.ts";

export interface PreviewCard {
  readonly id: string;
  readonly threadId?: string;
  readonly target: string;
  readonly thread: string;
  readonly status: "working" | "waiting" | "paused" | "stopped";
  readonly kind: "desktop" | "browser";
  readonly image?: string;
  readonly imageRef?: ScreenCellImageRef;
  readonly bundleId?: string;
  readonly tabId?: string;
}

interface CardsProps {
  readonly cards: readonly PreviewCard[];
  readonly stopped: boolean;
  readonly onStop: (card: PreviewCard) => void;
  readonly onTakeOver: (card: PreviewCard) => void;
  readonly onResume: () => void;
}

function CardImage({ card }: { readonly card: PreviewCard }) {
  const resources: AssetResource[] = card.imageRef ? [{ _tag: "attachment", attachmentId: card.imageRef.attachmentId, fileName: "screen.png", mimeType: card.imageRef.mimeType } as AssetResource] : [];
  const [url] = useAssetUrls(GOAT2_ENVIRONMENT_ID, resources);
  const src = sanitizeMediaUrl(card.image ?? url);
  if (src) return <img src={src} alt={card.target} className="h-full w-full object-contain" />;
  const fallback = <span aria-hidden="true" className="text-2xl">{card.kind === "browser" ? "◎" : "▣"}</span>;
  return card.kind === "desktop" ? <NativeAppLogo app={buildNativeAppIconRef({ bundleId: card.bundleId, name: card.target })} className="size-10" fallback={fallback} /> : fallback;
}

export function PreviewSessionCards({ cards, stopped, onStop, onTakeOver, onResume }: CardsProps) {
  const t = useWebT();
  const [expanded, setExpanded] = useState<string | null>(null);
  const [pinned, setPinned] = useState<ReadonlyMap<string, PreviewCard>>(new Map());
  useEffect(() => {
    if (!expanded) return;
    const onEscape = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.isComposing) return;
      event.preventDefault();
      event.stopPropagation();
      setExpanded(null);
    };
    window.addEventListener("keydown", onEscape, true);
    return () => window.removeEventListener("keydown", onEscape, true);
  }, [expanded]);
  useEffect(() => {
    setPinned((old) => {
      let changed = false;
      const next = new Map(old);
      for (const card of cards) if (old.has(card.id) && JSON.stringify(old.get(card.id)) !== JSON.stringify(card)) { next.set(card.id, card); changed = true; }
      return changed ? next : old;
    });
  }, [cards]);
  const visible = [...cards, ...[...pinned.values()].filter((card) => !cards.some((active) => active.id === card.id)).map((card) => ({ ...card, status: "stopped" as const }))];
  if (!visible.length) return null;
  return <aside aria-label={t("previewSessions.title")} className="pointer-events-none absolute right-3 top-3 z-40 flex max-h-[80%] flex-col items-end gap-2 overflow-y-auto">
    {visible.map((card) => {
      const large = expanded === card.id;
      const isPinned = pinned.has(card.id);
      const status = stopped ? "paused" : card.status;
      return <section key={card.id} data-expanded={large} className="pointer-events-auto rounded-xl border border-border bg-popover p-3 text-popover-foreground shadow-lg" style={{ width: large ? "min(480px, 75vw)" : 240 }}>
        <div className="flex items-start justify-between gap-2 text-xs">
          <div className="min-w-0"><div className="truncate font-medium">{card.target}</div><div className="truncate text-muted-foreground">{card.thread} · {t(stopped ? "previewSessions.inControl" : `previewSessions.${status}`)}</div></div>
          <div className="flex gap-1">
            <button className="rounded focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-blue-600" type="button" aria-label={t(isPinned ? "previewSessions.unpin" : "previewSessions.pin")} aria-pressed={isPinned} onClick={() => setPinned((old) => { const next = new Map(old); if (next.has(card.id)) next.delete(card.id); else next.set(card.id, card); return next; })}>{isPinned ? "●" : "○"}</button>
            <button className="rounded focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-blue-600" type="button" aria-label={t(large ? "previewSessions.collapse" : "previewSessions.expand")} aria-expanded={large} onClick={() => setExpanded(large ? null : card.id)}>{large ? "−" : "+"}</button>
          </div>
        </div>
        <div className="mt-2 flex aspect-[16/10] items-center justify-center overflow-hidden rounded-lg bg-muted text-muted-foreground">
          <TimelineThreadContext.Provider value={card.threadId ?? null}><CardImage card={card} /></TimelineThreadContext.Provider>
        </div>
        <div className="mt-2 flex gap-2 text-xs">
          {card.status !== "stopped" && <button className="rounded focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-blue-600" type="button" aria-label={t("previewSessions.stop")} onClick={() => onStop(card)}>{t("previewSessions.stop")}</button>}
          {stopped ? <button className="rounded focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-blue-600" type="button" aria-label={t("previewSessions.resume")} onClick={onResume}>{t("previewSessions.resume")}</button> : card.status !== "stopped" ? <button className="rounded focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-blue-600" type="button" aria-label={t("handoff.action.takeOver")} onClick={() => onTakeOver(card)}>{t("handoff.action.takeOver")}</button> : null}
        </div>
      </section>;
    })}
  </aside>;
}

export function PreviewSessionStack({ onOpenThread }: { readonly onOpenThread: (threadId: string) => void }) {
  const { cards, stopped, client } = useComputerUseSessions();
  const takeOver = (card: PreviewCard) => {
    if (!client) return;
    void client.stopComputerUse("Taken over by you");
    if (card.kind !== "browser" || !card.threadId) return;
    const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(card.threadId));
    const tabs = Object.values(readGoat2ThreadBrowser(ref).tabs);
    const matches = tabs.filter((tab) => {
      if (card.tabId) return tab.tabId === card.tabId || tab.runtimeTabId === card.tabId;
      try { return tab.url !== null && new URL(tab.url).hostname === card.target; } catch { return false; }
    });
    if (matches.length !== 1) return;
    onOpenThread(card.threadId);
    useRightPanelStore.getState().openBrowser(ref, matches[0]!.tabId);
  };
  return <PreviewSessionCards cards={cards} stopped={stopped} onStop={(card) => { if (client && card.threadId) void client.command({ type: "stop_thread", threadId: card.threadId }); }} onTakeOver={takeOver} onResume={() => { void client?.resumeComputerUse(); }} />;
}
