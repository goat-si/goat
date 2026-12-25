// The URL card of one terminal (TerminalUrlHoverCard.tsx, its own chunk): shown while a URL is hovered in a visible terminal.
import { useState, type ReactNode } from "react";
import { deferredSurface } from "../deferredSurface.ts";
import { useStableCallback } from "../lib/useLatest.ts";
import { isTerminalUrl } from "../terminal-links";
import type { TerminalUrlHoverCardProps } from "./TerminalUrlHoverCard.tsx";

// The link opens with or without its card, so a card that did not load is left out.
const Card = deferredSurface<TerminalUrlHoverCardProps>(() => import("./TerminalUrlHoverCard.tsx").then((m) => m.TerminalUrlHoverCard), { failed: () => null });

export function useTerminalUrlCard(
  surface: { readonly current: { linkHoverRect(): TerminalUrlHoverCardProps["at"] | null } | null },
  visible: boolean,
): { readonly hover: (text: string | null) => void; readonly card: ReactNode } {
  const [shown, setShown] = useState<TerminalUrlHoverCardProps | null>(null);
  // A hidden terminal hears no pointer leave.
  if (!visible && shown !== null) setShown(null);
  const hover = useStableCallback((text: string | null) => {
    const at = text !== null && isTerminalUrl(text) ? (surface.current?.linkHoverRect() ?? null) : null;
    setShown(text !== null && at !== null ? { text, at } : null);
  });
  return { hover, card: shown === null ? null : <Card {...shown} /> };
}
