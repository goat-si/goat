// Adapted from GOAT 1 PullRequestReactions.tsx @ 916b5ccc1b2; writes use the GOAT 2 seam.
import { useState } from "react";
import type { PullRequestReaction, PullRequestReactionContent } from "@goat2/contracts";
import { PULL_REQUEST_REACTION_ORDER, pullRequestReactionEmoji } from "@goat2/client/pull-request-reactions";
import { SmilePlusIcon } from "../solar";
import { cn } from "../../lib/utils";
import { Popover, PopoverPopup, PopoverTrigger } from "../ui/popover";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import { useWebLocale, useWebT } from "../../i18n/index";
import "../../i18n/groups/prDetail";
import { REACTION_NAME_KEYS, reactionTooltip } from "../../forge/pullRequestReactionText";

const PILL_CLASS = "inline-flex h-6 shrink-0 items-center gap-1 rounded-full border px-2 text-xs outline-none transition-colors focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring";
export function PullRequestReactionBar({ reactions, canReact, pending, onToggle, className }: { reactions: ReadonlyArray<PullRequestReaction>; canReact: boolean; pending: boolean; onToggle: (content: PullRequestReactionContent, reacted: boolean) => Promise<boolean>; className?: string }) {
  const t = useWebT();
  const locale = useWebLocale();
  const [pickerOpen, setPickerOpen] = useState(false);
  if (!reactions.length && !canReact) return null;
  return <div className={cn("flex min-w-0 max-w-full flex-wrap items-center gap-1", className)}>{reactions.map((reaction) => <Tooltip key={reaction.content}><TooltipTrigger render={<button type="button" aria-pressed={reaction.viewerHasReacted} aria-label={`${t(REACTION_NAME_KEYS[reaction.content])}, ${reaction.count}`} disabled={!canReact || pending} className={cn(PILL_CLASS, reaction.viewerHasReacted ? "border-primary/60 bg-primary/10 text-foreground" : "border-border/70 bg-muted/40 text-muted-foreground", canReact ? "hover:border-primary/60" : "cursor-default")} onClick={() => void onToggle(reaction.content, !reaction.viewerHasReacted)} />}><span aria-hidden>{pullRequestReactionEmoji(reaction.content)}</span><span className="tabular-nums">{reaction.count}</span></TooltipTrigger><TooltipPopup side="top">{reactionTooltip(reaction, t, locale)}</TooltipPopup></Tooltip>)}
    {canReact ? <Popover open={pickerOpen} onOpenChange={setPickerOpen}><PopoverTrigger render={<button type="button" disabled={pending} aria-label={t("prDetail.addReaction")} className={cn(PILL_CLASS, "border-border/70 px-1.5 text-muted-foreground hover:border-primary/60 hover:text-foreground")} />}><SmilePlusIcon aria-hidden className="size-3.5" /></PopoverTrigger><PopoverPopup align="start" side="top" padding="compact"><div className="flex items-center gap-0.5">{PULL_REQUEST_REACTION_ORDER.map((content) => { const reacted = reactions.find((reaction) => reaction.content === content)?.viewerHasReacted ?? false; return <button key={content} type="button" aria-pressed={reacted} aria-label={t(REACTION_NAME_KEYS[content])} className={cn("flex size-7 items-center justify-center rounded-md text-base outline-none hover:bg-accent focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring", reacted && "bg-primary/10")} onClick={() => { setPickerOpen(false); void onToggle(content, !reacted); }}><span aria-hidden>{pullRequestReactionEmoji(content)}</span></button>; })}</div></PopoverPopup></Popover> : null}</div>;
}
