// W3-Chat S2g (Grok Bot hands-on RM-02/05/08/11): puts the bot chat's own controls into the rows the v1 timeline renders,
// without changing the v1 lift: small slot elements are added to each bot answer's row (Reply/Copy, Show more, the
// unread divider) and to each table (Copy table), and React portals render into them. The list virtualizes, so a
// MutationObserver places slots again as rows mount; slots are removed when the bot chat unmounts.
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { answerFor, botBubbleHasLiveVisual, isLongBotBubble, tableToTsv, type BotAnswer } from "./botChatText.ts";
import { scrolledToBottom } from "./botChatUnread.ts";
import { useCopyFeedback, writeClipboardText, type CopyState } from "./useCopyFeedback.ts";
import { useThreadFindQueryForId } from "../surfaces.ts";
import { HintTooltip } from "../HintTooltip.tsx";
import { EllipsisIcon } from "~/components/solar";
import { Menu, MenuGroup, MenuGroupLabel, MenuItem, MenuPopup, MenuTrigger } from "../components/ui/menu";
import {
  ArrowDownGlyph,
  BotActionChip,
  CheckGlyph,
  ChevronDownGlyph,
  CloseGlyph,
  CopyGlyph,
  ReplyGlyph,
  TableGlyph,
} from "./BotSvgChips.tsx";
import { useBotHomeCopy, type BotHomeCopy } from "./copy.ts";
import type { TimestampFormat } from "@goat2/contracts/settings";
import { useClientSettings } from "../hooks/useSettings";
import { useWebLocale, type WebLocale } from "../i18n/index.ts";
import { uiDateTimeFormat } from "../uiDateTime.ts";
import { useFoldLongBotAnswers } from "../ui-state/botAnswerFold.ts";
import type { BotChatPolish } from "./BotChatPolish.tsx";
import { prefersReducedMotion } from "~/lib/reducedMotion.ts";

type SlotKind = "actions" | "meta-actions" | "fold" | "table" | "divider" | "read-receipt";

interface SlotEntry {
  readonly id: number;
  readonly kind: SlotKind;
  readonly el: HTMLElement;
  readonly answerKey: string | null;
  readonly table: HTMLTableElement | null;
  /** An answer with another of its group under it: its actions are a menu beside the bubble. */
  readonly inGroup: boolean;
}

const ANSWER_ROW = '[data-timeline-row-kind="message"][data-message-role="assistant"]';
/** What ChatMarkdown draws for a live visual (LiveVisualFrame), a chart (ChartJsonCard) or an embedded page. */
const LIVE_VISUAL = "[data-live-visual], [data-chart-json], [data-genui-card], iframe";
const USER_ROW = '[data-timeline-row-kind="message"][data-message-role="user"]';
/** v1's per-answer meta row (MessagesTimeline AssistantMessageMeta) holds this button; Reply joins it there. Matched by
 * its data hook (MessageCopyButton), never its label: the label is translated. */
const V1_META_COPY = "button[data-message-copy]";
/** v1's table copy menu (MarkdownTable.tsx); the bot chat hides it beside its own Copy table. Its label is translated and
 * reads Copied for a moment after a copy, so the data hook finds it. */
const V1_TABLE_MENU = ':scope > button[aria-haspopup="menu"][data-table-copy-menu]';
const SCROLLER = ".messages-timeline-scroll";
const NO_SLOTS: readonly SlotEntry[] = [];

const slotIds = new WeakMap<HTMLElement, number>();
let nextSlotId = 1;
function slotId(el: HTMLElement): number {
  let id = slotIds.get(el);
  if (id === undefined) {
    id = nextSlotId++;
    slotIds.set(el, id);
  }
  return id;
}

function childSlot(parent: Element, kind: SlotKind): HTMLElement | null {
  for (const child of parent.children) {
    if (child instanceof HTMLElement && child.dataset.botSlot === kind) return child;
  }
  return null;
}

function makeSlot(kind: SlotKind, tag: "div" | "span" = "div"): HTMLElement {
  const el = document.createElement(tag);
  el.dataset.botSlot = kind;
  return el;
}

/** v1's answer body: the row's first child that is not one of this layer's slots (the divider is prepended). */
function rowBody(row: Element): HTMLElement | null {
  for (const child of row.children) {
    if (child instanceof HTMLElement && child.dataset.botSlot === undefined) return child;
  }
  return null;
}

function clearRow(row: Element) {
  for (const slot of row.querySelectorAll("[data-bot-slot]")) slot.remove();
  for (const tools of row.querySelectorAll("[data-bot-table-tools]")) tools.removeAttribute("data-bot-table-tools");
  for (const md of row.querySelectorAll<HTMLElement>("[data-bot-foldable]")) {
    md.removeAttribute("data-bot-foldable");
    md.removeAttribute("data-bot-folded");
  }
  for (const md of row.querySelectorAll("[data-bot-visual]")) md.removeAttribute("data-bot-visual");
  for (const meta of row.querySelectorAll("[data-bot-v1-meta]")) {
    meta.removeAttribute("data-bot-v1-meta");
    meta.removeAttribute("data-bot-has-badge");
  }
}

interface FoldOverride {
  readonly expanded: boolean;
  readonly query: string;
}

function isExpandedFold(
  foldKey: string,
  answerText: string,
  foldOverrides: ReadonlyMap<string, FoldOverride>,
  findQuery: string,
): boolean {
  const override = foldOverrides.get(foldKey);
  if (override !== undefined && override.query === findQuery) return override.expanded;
  if (findQuery.length > 0 && answerText.toLowerCase().includes(findQuery)) return true;
  if (override !== undefined) return override.expanded;
  return false;
}

function placeTableSlots(scope: Element, answerKey: string | null, out: SlotEntry[]) {
  for (const container of scope.querySelectorAll<HTMLElement>(".chat-markdown-table-container")) {
    const table = container.querySelector("table");
    if (!table) continue;
    const tools = [...container.children].find((child) => child.querySelector(V1_TABLE_MENU) !== null);
    let slot = container.querySelector<HTMLElement>('[data-bot-slot="table"]');
    if (tools) {
      tools.setAttribute("data-bot-table-tools", "");
      slot ??= makeSlot("table", "span");
      if (tools.firstElementChild !== slot) tools.prepend(slot);
    } else {
      slot ??= makeSlot("table");
      if (container.lastElementChild !== slot) container.append(slot);
    }
    out.push({ id: slotId(slot), kind: "table", el: slot, answerKey, table, inGroup: false });
  }
}

function metaRowCopy(root: HTMLElement, answer: BotAnswer): HTMLElement | null {
  for (const id of answer.ids) {
    const copy = root.querySelector<HTMLElement>(`[data-timeline-row-kind="assistant-meta"][data-message-id="${CSS.escape(id)}"] ${V1_META_COPY}`);
    if (copy) return copy;
  }
  return null;
}

/** Adds the missing slots for the rendered answers and the read receipt in page order. */
function placeSlots(
  root: HTMLElement,
  threadId: string | null,
  answers: readonly BotAnswer[],
  dividerKey: string | null,
  latestReadId: string | null,
  foldOverrides: ReadonlyMap<string, FoldOverride>,
  findQuery: string,
  /** Settings > Appearance "Fold long bot answers" (#4245): off shows every answer in full, with no Show more. */
  foldLong: boolean,
): SlotEntry[] {
  const out: SlotEntry[] = [];
  const push = (kind: SlotKind, el: HTMLElement, answerKey: string | null, inGroup = false) => out.push({ id: slotId(el), kind, el, answerKey, table: null, inGroup });

  for (const row of root.querySelectorAll<HTMLElement>(ANSWER_ROW)) {
    const answer = answerFor(answers, row.dataset.messageId);
    const body = rowBody(row);
    if (!answer || !body) {
      // Still streaming (or not a logged answer): v1's row stays as it is (never fold while streaming).
      clearRow(row);
      continue;
    }
    let divider = childSlot(row, "divider");
    if (answer.key === dividerKey) {
      divider ??= makeSlot("divider");
      if (row.firstElementChild !== divider) row.prepend(divider);
      push("divider", divider, answer.key);
    } else divider?.remove();

    const markdown = body.querySelector<HTMLElement>(":scope > [data-thread-find-text]");
    // goat-viz: a bubble holding a live visual takes the chat's width and never folds (botChatPolish.css).
    const visual = markdown !== null && (botBubbleHasLiveVisual(answer.text) || markdown.querySelector(LIVE_VISUAL) !== null);
    if (markdown && visual) markdown.dataset.botVisual = "true";
    else markdown?.removeAttribute("data-bot-visual");
    let fold = childSlot(body, "fold");
    if (markdown && !visual && foldLong && isLongBotBubble(answer.text)) {
      const expanded = isExpandedFold(`${threadId ?? ""}:${answer.key}`, answer.text, foldOverrides, findQuery);
      markdown.dataset.botFoldable = "true";
      markdown.dataset.botFolded = expanded ? "false" : "true";
      fold ??= makeSlot("fold");
      if (markdown.nextElementSibling !== fold) markdown.after(fold);
      push("fold", fold, answer.key);
    } else {
      if (markdown) {
        markdown.removeAttribute("data-bot-foldable");
        markdown.removeAttribute("data-bot-folded");
      }
      fold?.remove();
    }

    // Mark v1's bottom meta container so CSS hides duplicate Copy/time below the bubble (preserving any
    // AssistantStatusBadge such as Interrupted), and place the bot chat's own actions at the end of `body`. CSS puts them
    // under the last bubble of a group and beside the ones before it.
    const metaCopy = body.querySelector<HTMLElement>(V1_META_COPY) ?? metaRowCopy(root, answer);
    const v1Meta = metaCopy?.parentElement ?? null;
    if (v1Meta) {
      v1Meta.setAttribute("data-bot-v1-meta", "");
      const hasStatusBadge = v1Meta.querySelector("span.font-mono") !== null;
      if (hasStatusBadge) v1Meta.setAttribute("data-bot-has-badge", "true");
      else v1Meta.removeAttribute("data-bot-has-badge");
      const metaRow = v1Meta.closest<HTMLElement>('[data-timeline-row-kind="assistant-meta"]');
      if (metaRow) {
        if (hasStatusBadge) metaRow.removeAttribute("data-bot-v1-meta-row");
        else metaRow.setAttribute("data-bot-v1-meta-row", "hidden");
      }
    }
    body.querySelector('[data-bot-slot="meta-actions"]')?.remove();
    const slot = childSlot(body, "actions") ?? makeSlot("actions");
    if (body.lastElementChild !== slot) body.append(slot);
    push("actions", slot, answer.key, row.dataset.botGroup === "first" || row.dataset.botGroup === "middle");
    placeTableSlots(row, answer.key, out);
  }

  const unreadWork = dividerKey === null ? null : workRow(root, dividerKey);
  for (const row of root.querySelectorAll<HTMLElement>('[data-timeline-row-kind="bot-work"]')) {
    let divider = childSlot(row, "divider");
    if (row !== unreadWork) divider?.remove();
    else {
      divider ??= makeSlot("divider");
      if (row.firstElementChild !== divider) row.prepend(divider);
      push("divider", divider, dividerKey);
    }
  }

  for (const userRow of root.querySelectorAll<HTMLElement>(USER_ROW)) {
    const body = rowBody(userRow);
    const existing = userRow.querySelector<HTMLElement>('[data-bot-slot="read-receipt"]');
    const attribution = body?.dataset.userMessageAttribution;
    const isLatestRead =
      latestReadId !== null &&
      body !== null &&
      attribution !== "automation" &&
      attribution !== "agent" &&
      userRow.dataset.messageId === latestReadId;
    // v1's meta line under the bubble (time, then revert / copy buttons, shown on hover) and its time.
    const meta = userRow.querySelector<HTMLElement>("[data-user-message-meta]");
    const time = meta?.querySelector<HTMLElement>("[data-user-message-time]") ?? null;
    if (isLatestRead && body) {
      const slot = existing ?? makeSlot("read-receipt");
      const line = time?.parentElement ?? null;
      if (meta && time && line) {
        // The receipt and the send time are the same moment: "Read · 8:52 PM" stands in for the time on v1's meta line,
        // beside the copy button, so the bubble shows one meta line (as the mobile Bot chat's one caption). It goes last
        // on the line, so it ends at the bubble's right edge and screen readers meet it where it shows (owner 2026-12-07).
        if (line.lastElementChild !== slot) line.append(slot);
        meta.setAttribute("data-bot-read-meta", "");
        time.setAttribute("data-bot-read-time", "");
      } else {
        // No v1 meta line (a folded message): right under the bubble.
        const bubble = userBubble(body);
        if (bubble) {
          if (bubble.nextElementSibling !== slot) bubble.after(slot);
        } else if (body.lastElementChild !== slot) body.append(slot);
      }
      push("read-receipt", slot, null);
    } else {
      existing?.remove();
      meta?.removeAttribute("data-bot-read-meta");
      time?.removeAttribute("data-bot-read-time");
    }
  }
  return out;
}

/** v1's user bubble: the body child that carries the message's author heading (MessageAuthorHeading). */
function userBubble(body: HTMLElement): HTMLElement | null {
  for (const child of body.children) {
    if (child instanceof HTMLElement && child.dataset.botSlot === undefined && child.querySelector(":scope > h3") !== null) return child;
  }
  return null;
}

function sameSlots(a: readonly SlotEntry[], b: readonly SlotEntry[]): boolean {
  return a.length === b.length && a.every((entry, i) => {
    const other = b[i];
    return other !== undefined && other.el === entry.el && other.kind === entry.kind && other.answerKey === entry.answerKey && other.table === entry.table && other.inGroup === entry.inGroup;
  });
}

function insideSlot(node: Node): boolean {
  const el = node instanceof Element ? node : node.parentElement;
  return el?.closest("[data-bot-slot]") != null;
}

function answerRow(root: HTMLElement, answer: BotAnswer): HTMLElement | null {
  for (const id of answer.ids) {
    const row = root.querySelector<HTMLElement>(`[data-timeline-row-kind="message"][data-message-id="${CSS.escape(id)}"]`);
    if (row) return row;
  }
  return workRow(root, answer.key);
}

/** The folded work results (timeline/BotWorkRow.tsx) that hold a message. */
function workRow(root: HTMLElement, messageId: string): HTMLElement | null {
  return root.querySelector<HTMLElement>(`[data-timeline-row-kind="bot-work"][data-bot-work-ids~="${CSS.escape(messageId)}"]`);
}

function fill(template: string, values: Readonly<Record<string, string | number>>): string {
  return template.replace(/\{(\w+)\}/g, (match, key: string) => (key in values ? String(values[key]) : match));
}

function copyLabel(copy: BotHomeCopy, state: CopyState, idle: string): string {
  return state === "copied" ? copy.copied : state === "failed" ? copy.copyFailed : idle;
}

export function BotTimelineOverlay({ root, polish }: { readonly root: HTMLElement | null; readonly polish: BotChatPolish }) {
  const copy = useBotHomeCopy();
  const [slots, setSlots] = useState<readonly SlotEntry[]>(NO_SLOTS);
  const [scroller, setScroller] = useState<HTMLElement | null>(null);
  const [foldOverrides, setFoldOverrides] = useState<ReadonlyMap<string, FoldOverride>>(() => new Map());
  const { threadId, answers, latestReadUserMessageId, dispatchUnread } = polish;
  const findQuery = useThreadFindQueryForId(threadId);
  const foldLong = useFoldLongBotAnswers();
  const dividerKey = polish.unread.dividerKey;

  const toggleFold = (answerKey: string, nextExpanded: boolean) => {
    const foldKey = `${threadId ?? ""}:${answerKey}`;
    setFoldOverrides((prev) => {
      const current = prev.get(foldKey);
      if (current?.expanded === nextExpanded && current.query === findQuery) return prev;
      const next = new Map(prev);
      next.set(foldKey, { expanded: nextExpanded, query: findQuery });
      return next;
    });
  };

  // ratchet-allow react-effect-hooks -- watches the v1 timeline's DOM (rows mount and unmount as the list virtualizes) to place the bot chat's slots and auto-expand folded bubbles on beforematch
  useLayoutEffect(() => {
    if (!root) return;
    let disposed = false;
    let scheduled = false;
    let frame = 0;
    // The first pass runs before paint (layout effect); subsequent DOM mutations (e.g. streamed words) coalesce
    // into a single animation frame without synchronous flushSync calls.
    const scan = () => {
      if (disposed) return;
      const next = placeSlots(root, threadId, answers, dividerKey, latestReadUserMessageId, foldOverrides, findQuery, foldLong);
      // The slots this pass placed are not new rows.
      observer.takeRecords();
      const nextScroller = root.querySelector<HTMLElement>(SCROLLER);
      setSlots((prev) => (sameSlots(prev, next) ? prev : next));
      setScroller((prev) => (prev === nextScroller ? prev : nextScroller));
    };
    const scheduleScan = () => {
      if (disposed || scheduled) return;
      scheduled = true;
      const id = requestAnimationFrame(() => {
        scheduled = false;
        frame = 0;
        scan();
      });
      if (scheduled) frame = id;
    };
    const observer = new MutationObserver((records) => {
      if (records.every((record) => insideSlot(record.target))) return;
      scheduleScan();
    });
    scan();
    const onBeforeMatch = (event: Event) => {
      const target = event.target instanceof Element ? event.target : null;
      const row = target?.closest<HTMLElement>(ANSWER_ROW);
      if (!row) return;
      const answer = answerFor(answers, row.dataset.messageId);
      if (!answer) return;
      const foldKey = `${threadId ?? ""}:${answer.key}`;
      setFoldOverrides((prev) => {
        const current = prev.get(foldKey);
        if (current?.expanded === true && current.query === findQuery) return prev;
        const next = new Map(prev);
        next.set(foldKey, { expanded: true, query: findQuery });
        return next;
      });
    };
    root.addEventListener("beforematch", onBeforeMatch, true);
    // A dismissed unread divider joins two groups by a row's data-bot-group alone, and an answer's actions depend on it.
    observer.observe(root, { childList: true, subtree: true, attributeFilter: ["data-bot-group"] });
    return () => {
      disposed = true;
      if (scheduled && frame !== 0) cancelAnimationFrame(frame);
      scheduled = false;
      frame = 0;
      root.removeEventListener("beforematch", onBeforeMatch, true);
      observer.disconnect();
    };
  }, [root, threadId, answers, dividerKey, latestReadUserMessageId, foldOverrides, findQuery, foldLong]);

  // ratchet-allow react-effect-hooks -- removes the slots and attributes this layer added to v1's DOM when the bot chat goes away
  useEffect(() => {
    if (!root) return;
    return () => {
      for (const slot of root.querySelectorAll("[data-bot-slot]")) slot.remove();
      for (const tools of root.querySelectorAll("[data-bot-table-tools]")) tools.removeAttribute("data-bot-table-tools");
      for (const folded of root.querySelectorAll("[data-bot-foldable]")) {
        folded.removeAttribute("data-bot-foldable");
        folded.removeAttribute("data-bot-folded");
      }
      for (const visual of root.querySelectorAll("[data-bot-visual]")) visual.removeAttribute("data-bot-visual");
      for (const meta of root.querySelectorAll("[data-bot-v1-meta]")) {
        meta.removeAttribute("data-bot-v1-meta");
        meta.removeAttribute("data-bot-has-badge");
      }
      for (const metaRow of root.querySelectorAll("[data-bot-v1-meta-row]")) metaRow.removeAttribute("data-bot-v1-meta-row");
      for (const meta of root.querySelectorAll("[data-bot-read-meta]")) meta.removeAttribute("data-bot-read-meta");
      for (const time of root.querySelectorAll("[data-bot-read-time]")) time.removeAttribute("data-bot-read-time");
    };
  }, [root]);

  // ratchet-allow react-effect-hooks -- subscribes to the timeline scroller to know whether the person reads at the bottom
  useEffect(() => {
    if (!scroller) return;
    const update = () => dispatchUnread({ type: "scroll", atBottom: scrolledToBottom(scroller) });
    update();
    scroller.addEventListener("scroll", update, { passive: true });
    return () => scroller.removeEventListener("scroll", update);
  }, [scroller, dispatchUnread]);

  const count = polish.unread.unread.length;
  const jump = () => {
    const behavior: ScrollBehavior = prefersReducedMotion() ? "instant" : "smooth";
    const first = answers.find((answer) => answer.key === polish.unread.unread[0]);
    const row = root && first ? answerRow(root, first) : null;
    if (row) row.scrollIntoView({ block: "start", behavior });
    else scroller?.scrollTo({ top: scroller.scrollHeight, behavior });
    dispatchUnread({ type: "jumped" });
  };

  return (
    <>
      {slots.map((slot) =>
        createPortal(
          <SlotContent
            slot={slot}
            polish={polish}
            copy={copy}
            foldOverrides={foldOverrides}
            findQuery={findQuery}
            onToggleFold={toggleFold}
          />,
          slot.el,
          String(slot.id),
        ),
      )}
      {count > 0 && !polish.unread.atBottom ? (
        <UnreadPill count={count} copy={copy} onJump={jump} onDismiss={() => dispatchUnread({ type: "dismissed" })} />
      ) : null}
    </>
  );
}

function SlotContent({
  slot,
  polish,
  copy,
  foldOverrides,
  findQuery,
  onToggleFold,
}: {
  readonly slot: SlotEntry;
  readonly polish: BotChatPolish;
  readonly copy: BotHomeCopy;
  readonly foldOverrides: ReadonlyMap<string, FoldOverride>;
  readonly findQuery: string;
  readonly onToggleFold: (answerKey: string, nextExpanded: boolean) => void;
}) {
  if (slot.kind === "table") return slot.table ? <CopyTableButton table={slot.table} copy={copy} /> : null;
  if (slot.kind === "divider") return <UnreadDivider copy={copy} />;
  if (slot.kind === "read-receipt") return <ReadReceipt sentAt={polish.latestReadUserMessageSentAt} copy={copy} />;
  const answer = polish.answers.find((a) => a.key === slot.answerKey);
  if (!answer) return null;
  if (slot.kind === "fold") {
    const expanded = isExpandedFold(`${polish.threadId ?? ""}:${answer.key}`, answer.text, foldOverrides, findQuery);
    // A quiet ghost toggle tucked on the bubble's bottom edge, over its fade (botChatPolish.css), never a boxed chip.
    return (
      <BotActionChip
        className="bot-fold-toggle"
        data-bot-fold-toggle=""
        aria-expanded={expanded}
        onClick={() => onToggleFold(answer.key, !expanded)}
      >
        <span>{expanded ? copy.showLess : copy.showMore}</span>
        <span className="bot-chip-icon bot-fold-chevron"><ChevronDownGlyph size={12} /></span>
      </BotActionChip>
    );
  }
  const Actions = slot.inGroup ? MessageMenu : MessageActions;
  return <Actions answer={answer} copy={copy} onReply={() => polish.startReply(answer)} />;
}

function formatBubbleTime(at: string, locale: WebLocale, timestampFormat: TimestampFormat): string | null {
  if (!at) return null;
  const date = new Date(at);
  if (Number.isNaN(date.getTime())) return null;
  return uiDateTimeFormat({ hour: "numeric", minute: "2-digit" }, locale, timestampFormat).format(date);
}

/** "Read · 3:12 AM" / "읽음 · 오전 3:12", as the mobile Bot chat shows it; just "Read" when the send time is unknown. */
function ReadReceipt({ sentAt, copy }: { readonly sentAt: string | null; readonly copy: BotHomeCopy }) {
  const locale = useWebLocale();
  const timestampFormat = useClientSettings((s) => s.timestampFormat);
  const time = sentAt === null ? null : formatBubbleTime(sentAt, locale, timestampFormat);
  return <span className="bot-read-receipt">{time === null ? copy.readReceipt : fill(copy.readReceiptAt, { time })}</span>;
}

function CopyTableButton({ table, copy }: { readonly table: HTMLTableElement; readonly copy: BotHomeCopy }) {
  const feedback = useCopyFeedback();
  return (
    <BotActionChip
      variant="outline"
      data-bot-table-copy=""
      icon={feedback.state === "copied" ? <CheckGlyph /> : <TableGlyph />}
      onClick={() => feedback.run(() => writeClipboardText(tableToTsv(table)))}
    >
      <span aria-live="polite">{copyLabel(copy, feedback.state, copy.copyTable)}</span>
    </BotActionChip>
  );
}

interface MessageActionsProps {
  readonly answer: BotAnswer;
  readonly copy: BotHomeCopy;
  readonly onReply: () => void;
}

/** Copy, Reply and the time of an answer that is not the last of its group, behind one button beside its bubble. */
function MessageMenu({ answer, copy, onReply }: MessageActionsProps) {
  const feedback = useCopyFeedback();
  const locale = useWebLocale();
  const timestampFormat = useClientSettings((s) => s.timestampFormat);
  const timeText = formatBubbleTime(answer.at, locale, timestampFormat);
  const label = copyLabel(copy, feedback.state, copy.messageActions);
  // Reply puts the keyboard in the composer, so the button does not take it back.
  const replying = useRef(false);
  return (
    <Menu onOpenChange={(open) => { if (open) replying.current = false; }}>
      <HintTooltip label={label}>
        <MenuTrigger
          render={
            <BotActionChip
              variant="icon"
              className="bot-bubble-action-btn"
              data-bot-message-menu=""
              data-copy-active={feedback.state !== "idle" ? "true" : undefined}
              aria-label={label}
              icon={feedback.state === "copied" ? <CheckGlyph /> : <EllipsisIcon className="size-3.5" aria-hidden="true" />}
            />
          }
        >
          <span className="bot-chip-sep" aria-live="polite">{feedback.state === "idle" ? "" : label}</span>
        </MenuTrigger>
      </HintTooltip>
      <MenuPopup align="end" width="content" finalFocus={() => !replying.current} data-bot-message-menu-popup="">
        <MenuItem data-bot-copy="" onClick={() => feedback.run(() => writeClipboardText(answer.text))}><CopyGlyph />{copy.copy}</MenuItem>
        <MenuItem data-bot-reply="" onClick={() => { replying.current = true; onReply(); }}><ReplyGlyph />{copy.reply}</MenuItem>
        {timeText ? <MenuGroup><MenuGroupLabel data-bot-time="">{timeText}</MenuGroupLabel></MenuGroup> : null}
      </MenuPopup>
    </Menu>
  );
}

function MessageActions({ answer, copy, onReply }: MessageActionsProps) {
  const feedback = useCopyFeedback();
  const locale = useWebLocale();
  const timestampFormat = useClientSettings((s) => s.timestampFormat);
  const timeText = formatBubbleTime(answer.at, locale, timestampFormat);
  const copyTooltip = copyLabel(copy, feedback.state, copy.copy);
  const copyAria = copyLabel(copy, feedback.state, copy.copyMessageLabel);
  return (
    <div className="bot-bubble-actions">
      <HintTooltip label={copyTooltip}>
        <BotActionChip
          variant="icon"
          className="bot-bubble-action-btn"
          data-bot-copy=""
          data-copy-active={feedback.state !== "idle" ? "true" : undefined}
          aria-label={copyAria}
          icon={feedback.state === "copied" ? <CheckGlyph /> : <CopyGlyph />}
          onClick={() => feedback.run(() => writeClipboardText(answer.text))}
        >
          <span className="bot-chip-sep" aria-live="polite">{feedback.state === "idle" ? "" : copyTooltip}</span>
        </BotActionChip>
      </HintTooltip>
      <HintTooltip label={copy.reply}>
        <BotActionChip
          variant="icon"
          className="bot-bubble-action-btn"
          data-bot-reply=""
          aria-label={copy.replyLabel}
          icon={<ReplyGlyph />}
          onClick={onReply}
        />
      </HintTooltip>
      {timeText ? (
        <span className="bot-bubble-time" data-bot-time="">
          {timeText}
        </span>
      ) : null}
    </div>
  );
}

function UnreadDivider({ copy }: { readonly copy: BotHomeCopy }) {
  const rule = { backgroundColor: "var(--goat2-border-strong, #DADADA)", flex: 1, height: 1 } as const;
  return (
    <div
      data-bot-unread-divider=""
      role="separator"
      aria-label={copy.newDividerLabel}
      style={{ alignItems: "center", display: "flex", gap: 8, margin: "4px 4px 12px" }}
    >
      <span style={rule} />
      <span style={{ color: "var(--goat2-muted, #5D5D5D)", fontFamily: '"SF Pro", system-ui, sans-serif', fontSize: 12, fontWeight: 500, lineHeight: "16px" }}>{copy.newDivider}</span>
      <span style={rule} />
    </div>
  );
}

function UnreadPill({ count, copy, onJump, onDismiss }: {
  readonly count: number;
  readonly copy: BotHomeCopy;
  readonly onJump: () => void;
  readonly onDismiss: () => void;
}) {
  const label = fill(count === 1 ? copy.newMessagesOne : copy.newMessagesMany, { count });
  return (
    <div
      data-bot-unread-pill=""
      role="group"
      aria-label={label}
      style={{
        alignItems: "center",
        backgroundColor: "var(--goat2-surface, #FFFFFF)",
        borderRadius: 9999,
        boxShadow: "0 1px 2px rgb(0 0 0 / 8%), 0 6px 18px rgb(0 0 0 / 10%)",
        boxSizing: "border-box",
        display: "flex",
        gap: 2,
        left: "50%",
        padding: 2,
        position: "absolute",
        top: 12,
        transform: "translateX(-50%)",
        zIndex: 2,
      }}
    >
      <span aria-live="polite" style={{ height: 1, overflow: "hidden", position: "absolute", width: 1, clipPath: "inset(50%)", whiteSpace: "nowrap" }}>{label}</span>
      <BotActionChip variant="pill" data-bot-unread-jump="" aria-label={fill(copy.jumpToNewLabel, { count: label })} icon={<ArrowDownGlyph />} onClick={onJump}>
        <span>{label}</span>
      </BotActionChip>
      <BotActionChip variant="icon" aria-label={copy.dismissNew} onClick={onDismiss} style={{ borderRadius: 9999, height: 28, width: 28 }}>
        <CloseGlyph />
      </BotActionChip>
    </div>
  );
}
