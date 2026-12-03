// Adapted from GOAT 1 PreviewSessionStack / AgentScreenCard @ aff016ec4486.
import { useEffect, useState } from "react";
import { selectActiveRightPanel } from "../../../rightPanelStore.ts";
import { PreviewSessionStackSurface } from "./PreviewSessionStackSurface.tsx";
import { usePreviewSessionStack } from "./previewSessionStackStore.ts";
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
  readonly threadId?: string | undefined;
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
  readonly threadId?: string | undefined;
}

function CardImage({ card }: { readonly card: PreviewCard }) {
  const resources: AssetResource[] = card.imageRef ? [{ _tag: "attachment", attachmentId: card.imageRef.attachmentId, fileName: "screen.png", mimeType: card.imageRef.mimeType } as AssetResource] : [];
  const [url] = useAssetUrls(GOAT2_ENVIRONMENT_ID, resources);
  const src = sanitizeMediaUrl(card.image ?? url);
  if (src) return <img src={src} alt={card.target} className="h-full w-full object-contain" />;
  const fallback = <span aria-hidden="true" className="text-2xl">{card.kind === "browser" ? "◎" : "▣"}</span>;
  return card.kind === "desktop" ? <NativeAppLogo app={buildNativeAppIconRef({ bundleId: card.bundleId, name: card.target })} className="size-10" fallback={fallback} /> : fallback;
}

export function PreviewSessionCards({ cards, stopped, onStop, onTakeOver, onResume, threadId }: CardsProps) {
  const t = useWebT();
  const hidden = usePreviewSessionStack((state) => threadId ? state.hidden[threadId] ?? EMPTY : EMPTY);
  const dismiss = usePreviewSessionStack((state) => state.dismiss);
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
  const visible = [...cards.filter((card) => !hidden.includes(card.id)), ...[...pinned.values()].filter((card) => !cards.some((active) => active.id === card.id)).map((card) => ({ ...card, status: "stopped" as const }))];
  if (!visible.length) return null;
  return <aside aria-label={t("previewSessions.title")} className="pointer-events-none flex max-h-[80vh] flex-col items-end gap-2 overflow-y-auto">
    {visible.map((card) => {
      const large = expanded === card.id;
      const isPinned = pinned.has(card.id);
      const status = stopped ? "paused" : card.status;
      const buttonClass = "absolute flex size-7 items-center justify-center rounded-lg bg-black/65 text-white shadow-sm outline-none hover:bg-black/85 focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-blue-600";
      return <article key={card.id} data-expanded={large} data-size={large ? "large" : "card"} data-stack-interactive="" aria-label={`${card.target}: ${t(`previewSessions.${status}`)}`} className="group/card pointer-events-auto shrink-0 overflow-hidden rounded-2xl border bg-popover/95 p-3 text-popover-foreground shadow-lg backdrop-blur-sm" style={{ width: large ? "min(480px, 75vw)" : 240 }}>
        <div className="relative flex h-[46px] items-center gap-2.5 px-0.5 pb-2.5">
          <span aria-hidden="true" className="flex size-7 shrink-0 items-center justify-center rounded-lg bg-muted text-muted-foreground">{card.kind === "browser" ? "◎" : "▣"}</span>
          <span className="flex min-w-0 flex-1 flex-col"><span className="truncate font-medium text-sm leading-5">{card.target}</span><span className="truncate text-muted-foreground text-xs leading-4">{card.thread} · {t(stopped ? "previewSessions.inControl" : `previewSessions.${status}`)}</span></span>
          <span role="img" aria-label={t(`previewSessions.${status}`)} className="size-2 shrink-0 rounded-full bg-muted-foreground" />
          <button type="button" className="rounded focus-visible:outline focus-visible:outline-2" aria-label={t(isPinned ? "previewSessions.unpin" : "previewSessions.pin")} aria-pressed={isPinned} onClick={() => setPinned((old) => { const next = new Map(old); if (next.has(card.id)) next.delete(card.id); else next.set(card.id, card); return next; })}>{isPinned ? "●" : "○"}</button>
          {threadId && <button type="button" className="rounded focus-visible:outline focus-visible:outline-2" aria-label={t("previewSessions.close")} onClick={() => dismiss(threadId, card.id)}>×</button>}
        </div>
        <div className={`relative aspect-[16/10] overflow-hidden rounded-xl bg-muted/70 ring-1 ring-inset ring-border ${large ? "p-4" : "p-2"}`}>
          <div className="flex size-full items-center justify-center overflow-hidden text-muted-foreground"><TimelineThreadContext.Provider value={card.threadId ?? null}><CardImage card={card} /></TimelineThreadContext.Provider></div>
          {card.status !== "stopped" && <button className={`${buttonClass} right-2 top-2`} type="button" aria-label={t("previewSessions.stop")} onClick={() => onStop(card)}>■</button>}
          {stopped ? <button className={`${buttonClass} bottom-2 left-2`} type="button" aria-label={t("previewSessions.resume")} onClick={onResume}>↩</button> : card.status !== "stopped" ? <button className={`${buttonClass} bottom-2 left-2`} type="button" aria-label={t("handoff.action.takeOver")} onClick={() => onTakeOver(card)}>↖</button> : null}
          <button className={`${buttonClass} bottom-2 right-2`} type="button" aria-label={t(large ? "previewSessions.collapse" : "previewSessions.expand")} aria-expanded={large} onClick={() => setExpanded(large ? null : card.id)}>{large ? "−" : "+"}</button>
        </div>
      </article>;
    })}
  </aside>;
}

const EMPTY: readonly string[] = [];

export function PreviewSessionStack({ onOpenThread, threadId }: { readonly onOpenThread: (threadId: string) => void; readonly threadId?: string }) {
  const { cards, stopped, client } = useComputerUseSessions();
  const ref = threadId ? scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(threadId)) : null;
  const panelOpen = useRightPanelStore((state) => ref ? selectActiveRightPanel(state.byThreadKey, ref) !== null : false);
  const shown = usePreviewSessionStack((state) => threadId ? state.shown[threadId] !== false : true);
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
  const selectedCards = threadId ? cards.filter((card) => card.threadId === threadId) : cards;
  if (panelOpen || !shown) return null;
  return <PreviewSessionStackSurface anchorKey={threadId}><PreviewSessionCards threadId={threadId} cards={selectedCards} stopped={stopped} onStop={(card) => { if (client && card.threadId) void client.command({ type: "stop_thread", threadId: card.threadId }); }} onTakeOver={takeOver} onResume={() => { void client?.resumeComputerUse(); }} /></PreviewSessionStackSurface>;
}
