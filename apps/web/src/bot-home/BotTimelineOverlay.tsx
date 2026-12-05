// W3-Chat S2g (Grok Bot hands-on RM-02/05/08/11): puts the bot chat's own controls into the rows the v1 timeline renders,
// without changing the v1 lift: small slot elements are added to each bot answer's row (Reply/Copy, the document card,
// the unread divider) and to each table (Copy table), and React portals render into them. The list virtualizes, so a
// MutationObserver places slots again as rows mount; slots are removed when the bot chat unmounts.
import { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { answerFor, documentOutline, documentWordCount, isLongBotBubble, tableToTsv, type BotAnswer, type DocumentOutline } from "./botChatText.ts";
import { scrolledToBottom } from "./botChatUnread.ts";
import { useCopyFeedback, writeClipboardText, type CopyState } from "./useCopyFeedback.ts";
import { useThreadFindQueryForId } from "@v1/surfaces";
import {
  ArrowDownGlyph,
  BotActionChip,
  BotMetaChip,
  CheckGlyph,
  CloseGlyph,
  CopyGlyph,
  DocumentGlyph,
  OpenViewerGlyph,
  ReplyGlyph,
  SectionsGlyph,
  TableGlyph,
  WordsGlyph,
} from "./BotSvgChips.tsx";
import { useBotHomeCopy, type BotHomeCopy } from "./copy.ts";
import type { BotChatPolish } from "./BotChatPolish.tsx";

type SlotKind = "actions" | "meta-actions" | "doc" | "fold" | "table" | "divider" | "read-receipt";

interface SlotEntry {
  readonly id: number;
  readonly kind: SlotKind;
  readonly el: HTMLElement;
  readonly answerKey: string | null;
  readonly table: HTMLTableElement | null;
}

const ANSWER_ROW = '[data-timeline-row-kind="message"][data-message-role="assistant"]';
const USER_ROW = '[data-timeline-row-kind="message"][data-message-role="user"]';
/** v1's per-answer meta row (MessagesTimeline AssistantMessageMeta) holds this button; Reply joins it there. */
const V1_META_COPY = 'button[aria-label="Copy message"]';
/** v1's table copy menu (MarkdownTable.tsx); the bot chat hides it beside its own Copy table. */
const V1_TABLE_MENU = ':scope > button[aria-haspopup="menu"][aria-label="Copy table"]';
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

/** Stamps `data-bot-group="single|first|middle|last"` on consecutive bot bubbles and marks non-last `assistant-meta` rows. */
function stampBotBubbleGroups(root: HTMLElement, answers: readonly BotAnswer[], dividerKey: string | null) {
  const rows = [...root.querySelectorAll<HTMLElement>("[data-timeline-row-kind]")];
  const groups: Array<{ readonly bubbles: HTMLElement[]; readonly nonLastMeta: HTMLElement[] }> = [];
  let current: { bubbles: HTMLElement[]; pendingMeta: HTMLElement[]; nonLastMeta: HTMLElement[] } | null = null;

  const flushGroup = () => {
    if (!current) return;
    groups.push({ bubbles: current.bubbles, nonLastMeta: current.nonLastMeta });
    current = null;
  };

  for (const row of rows) {
    const kind = row.dataset.timelineRowKind;
    if (kind === "assistant-meta") {
      row.removeAttribute("data-bot-group-meta");
      if (current) current.pendingMeta.push(row);
      continue;
    }
    if (kind === "message" && row.dataset.messageRole === "assistant") {
      const answer = answerFor(answers, row.dataset.messageId);
      const startsAfterDivider = dividerKey !== null && answer?.key === dividerKey;
      if (startsAfterDivider) flushGroup();
      if (!current) {
        current = { bubbles: [row], pendingMeta: [], nonLastMeta: [] };
      } else {
        if (current.pendingMeta.length > 0) {
          current.nonLastMeta.push(...current.pendingMeta);
          current.pendingMeta = [];
        }
        current.bubbles.push(row);
      }
      continue;
    }
    flushGroup();
  }
  flushGroup();

  for (const group of groups) {
    const len = group.bubbles.length;
    for (let i = 0; i < len; i++) {
      const bubble = group.bubbles[i];
      if (!bubble) continue;
      bubble.dataset.botGroup = len === 1 ? "single" : i === 0 ? "first" : i === len - 1 ? "last" : "middle";
    }
    for (const meta of group.nonLastMeta) {
      meta.dataset.botGroupMeta = "hidden";
    }
  }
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
    out.push({ id: slotId(slot), kind: "table", el: slot, answerKey, table });
  }
}

function metaRowCopy(root: HTMLElement, answer: BotAnswer): HTMLElement | null {
  for (const id of answer.ids) {
    const copy = root.querySelector<HTMLElement>(`[data-timeline-row-kind="assistant-meta"][data-message-id="${CSS.escape(id)}"] ${V1_META_COPY}`);
    if (copy) return copy;
  }
  return null;
}

/** Adds the missing slots for the rendered answers, read receipt, and open document's tables in page order. */
function placeSlots(
  root: HTMLElement,
  threadId: string | null,
  answers: readonly BotAnswer[],
  dividerKey: string | null,
  latestReadId: string | null,
  foldOverrides: ReadonlyMap<string, FoldOverride>,
  findQuery: string,
): SlotEntry[] {
  const out: SlotEntry[] = [];
  const push = (kind: SlotKind, el: HTMLElement, answerKey: string | null) => out.push({ id: slotId(el), kind, el, answerKey, table: null });
  stampBotBubbleGroups(root, answers, dividerKey);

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
    let fold = childSlot(body, "fold");
    if (markdown && isLongBotBubble(answer.text)) {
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

    let doc = childSlot(body, "doc");
    if (markdown && documentOutline(answer.text)) {
      doc ??= makeSlot("doc");
      const anchor = fold?.isConnected ? fold : markdown;
      if (anchor.nextElementSibling !== doc) anchor.after(doc);
      push("doc", doc, answer.key);
    } else doc?.remove();

    // v1 puts the meta row under the answer, or in its own assistant-meta row when work rows followed the answer.
    const metaCopy = body.querySelector<HTMLElement>(V1_META_COPY) ?? metaRowCopy(root, answer);
    const standalone = childSlot(body, "actions");
    const meta = metaCopy?.parentElement;
    if (metaCopy && meta) {
      standalone?.remove();
      const slot = childSlot(meta, "meta-actions") ?? makeSlot("meta-actions", "span");
      if (metaCopy.nextElementSibling !== slot) metaCopy.after(slot);
      push("meta-actions", slot, answer.key);
    } else {
      body.querySelector('[data-bot-slot="meta-actions"]')?.remove();
      const slot = standalone ?? makeSlot("actions");
      if (body.lastElementChild !== slot) body.append(slot);
      push("actions", slot, answer.key);
    }
    placeTableSlots(row, answer.key, out);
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
    if (isLatestRead && body) {
      const slot = existing ?? makeSlot("read-receipt");
      if (body.lastElementChild !== slot) body.append(slot);
      push("read-receipt", slot, null);
    } else {
      existing?.remove();
    }
  }

  const documentBody = root.querySelector("[data-bot-document-body]");
  if (documentBody) placeTableSlots(documentBody, null, out);
  return out;
}

function sameSlots(a: readonly SlotEntry[], b: readonly SlotEntry[]): boolean {
  return a.length === b.length && a.every((entry, i) => {
    const other = b[i];
    return other !== undefined && other.el === entry.el && other.kind === entry.kind && other.answerKey === entry.answerKey && other.table === entry.table;
  });
}

function insideSlot(node: Node): boolean {
  const el = node instanceof Element ? node : node.parentElement;
  return el?.closest("[data-bot-slot]") != null;
}

function prefersReducedMotion(): boolean {
  return typeof window !== "undefined" && typeof window.matchMedia === "function" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

function answerRow(root: HTMLElement, answer: BotAnswer): HTMLElement | null {
  for (const id of answer.ids) {
    const row = root.querySelector<HTMLElement>(`[data-timeline-row-kind="message"][data-message-id="${CSS.escape(id)}"]`);
    if (row) return row;
  }
  return null;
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
  useEffect(() => {
    if (!root) return;
    let queued = false;
    let disposed = false;
    let frame = 0;
    const scan = () => {
      queued = false;
      if (disposed) return;
      const next = placeSlots(root, threadId, answers, dividerKey, latestReadUserMessageId, foldOverrides, findQuery);
      setSlots((prev) => (sameSlots(prev, next) ? prev : next));
      setScroller(root.querySelector<HTMLElement>(SCROLLER));
    };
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
    const observer = new MutationObserver((records) => {
      if (queued || records.every((record) => insideSlot(record.target))) return;
      queued = true;
      frame = requestAnimationFrame(scan);
    });
    observer.observe(root, { childList: true, subtree: true });
    return () => {
      disposed = true;
      root.removeEventListener("beforematch", onBeforeMatch, true);
      observer.disconnect();
      cancelAnimationFrame(frame);
    };
  }, [root, threadId, answers, dividerKey, latestReadUserMessageId, foldOverrides, findQuery]);

  // ratchet-allow react-effect-hooks -- removes the slots and attributes this layer added to v1's DOM when the bot chat goes away
  useEffect(() => {
    if (!root) return;
    return () => {
      for (const slot of root.querySelectorAll("[data-bot-slot]")) slot.remove();
      for (const tools of root.querySelectorAll("[data-bot-table-tools]")) tools.removeAttribute("data-bot-table-tools");
      for (const grouped of root.querySelectorAll("[data-bot-group]")) grouped.removeAttribute("data-bot-group");
      for (const meta of root.querySelectorAll("[data-bot-group-meta]")) meta.removeAttribute("data-bot-group-meta");
      for (const folded of root.querySelectorAll("[data-bot-foldable]")) {
        folded.removeAttribute("data-bot-foldable");
        folded.removeAttribute("data-bot-folded");
      }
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
      {count > 0 && !polish.unread.atBottom && !polish.documentAnswer ? (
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
  if (slot.kind === "read-receipt") return <span className="bot-read-receipt">{copy.readReceipt}</span>;
  const answer = polish.answers.find((a) => a.key === slot.answerKey);
  if (!answer) return null;
  if (slot.kind === "fold") {
    const expanded = isExpandedFold(`${polish.threadId ?? ""}:${answer.key}`, answer.text, foldOverrides, findQuery);
    return (
      <BotActionChip
        variant="outline"
        data-bot-fold-toggle=""
        aria-expanded={expanded}
        onClick={() => onToggleFold(answer.key, !expanded)}
      >
        <span>{expanded ? copy.showLess : copy.showMore}</span>
      </BotActionChip>
    );
  }
  if (slot.kind === "doc") {
    const outline = documentOutline(answer.text);
    const words = outline ? documentWordCount(answer.text) : 0;
    return outline ? <DocumentCard outline={outline} words={words} copy={copy} onOpen={(opener) => polish.openDocument(answer, opener)} /> : null;
  }
  return <MessageActions answer={answer} withCopy={slot.kind === "actions"} copy={copy} onReply={() => polish.startReply(answer)} />;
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

function MessageActions({ answer, withCopy, copy, onReply }: {
  readonly answer: BotAnswer;
  readonly withCopy: boolean;
  readonly copy: BotHomeCopy;
  readonly onReply: () => void;
}) {
  const feedback = useCopyFeedback();
  return (
    <>
      {withCopy ? (
        <BotActionChip
          data-bot-copy=""
          aria-label={feedback.state === "idle" ? copy.copyMessageLabel : undefined}
          icon={feedback.state === "copied" ? <CheckGlyph /> : <CopyGlyph />}
          onClick={() => feedback.run(() => writeClipboardText(answer.text))}
        >
          <span aria-live="polite">{copyLabel(copy, feedback.state, copy.copy)}</span>
        </BotActionChip>
      ) : null}
      <BotActionChip data-bot-reply="" aria-label={copy.replyLabel} icon={<ReplyGlyph />} onClick={onReply}>
        <span>{copy.reply}</span>
      </BotActionChip>
    </>
  );
}

function DocumentCard({ outline, words, copy, onOpen }: { readonly outline: DocumentOutline; readonly words: number; readonly copy: BotHomeCopy; readonly onOpen: (opener: HTMLElement) => void }) {
  const sectionsText = fill(outline.sections === 1 ? copy.docSectionsOne : copy.docSectionsMany, { count: outline.sections });
  const tablesText = outline.tables > 0 ? fill(outline.tables === 1 ? copy.docTablesOne : copy.docTablesMany, { count: outline.tables }) : null;
  const wordsText = words > 0 ? fill(words === 1 ? copy.docWordsOne : copy.docWordsMany, { count: words }) : null;
  return (
    <div className="bot-doc-card" data-bot-doc-card="">
      <span className="bot-doc-badge">
        <DocumentGlyph size={16} />
      </span>
      <span className="bot-doc-body">
        <span className="bot-doc-title">{outline.title}</span>
        <span className="bot-doc-meta">
          <BotMetaChip kind="sections" icon={<SectionsGlyph />}>{sectionsText}</BotMetaChip>
          {tablesText ? (
            <>
              <span className="bot-chip-sep" aria-hidden="true"> · </span>
              <BotMetaChip kind="tables" icon={<TableGlyph size={14} />}>{tablesText}</BotMetaChip>
            </>
          ) : null}
          {wordsText ? (
            <>
              <span className="bot-chip-sep" aria-hidden="true"> · </span>
              <BotMetaChip kind="words" icon={<WordsGlyph />}>{wordsText}</BotMetaChip>
            </>
          ) : null}
        </span>
      </span>
      <BotActionChip
        variant="outline"
        data-bot-doc-open=""
        aria-label={fill(copy.docOpenLabel, { title: outline.title })}
        icon={<OpenViewerGlyph />}
        onClick={(e) => onOpen(e.currentTarget)}
      >
        {copy.docOpen}
      </BotActionChip>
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
