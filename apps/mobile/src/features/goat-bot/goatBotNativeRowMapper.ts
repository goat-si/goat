import {
  goatBotEventSubjectSpan,
  goatBotStampParts,
  type GoatBotRow,
  type GoatBotTaskCard,
} from "@goat2/client-runtime/goatBot";
import type { BotProposalCard, EnvironmentId, GoatBotEventSubject, ScopedThreadRef, ThreadId } from "@goat2/contracts";
import { mediaMimeTypeFromExtension } from "@goat2/client/media-preview";

import {
  TEXT_LANES_BY_KIND,
  type ApprovalDecision,
  type FeedEvents,
  type FeedRow,
  type RowBatch,
  type RowOp,
  type TextLaneName,
  type WorkStatus,
} from "../../../modules/goat-thread-feed/src/contract.ts";
import { validateRow } from "../../../modules/goat-thread-feed/src/validate.ts";
import {
  feedTypographyFromMarkdownSizes,
  threadFeedThemeFromVariables,
  type FeedThemeResult,
} from "../../../modules/goat-thread-feed/src/theme.ts";
import { resolveMarkdownFontSizes } from "../../lib/appearancePreferences";
import { themeColorToNativeColor, themeColorWithAlpha } from "../../lib/mobileTheme";
import { goatBotRenderKey } from "./goatBotChatRows";
import { hasGoatBotInlineMedia, hasGoatBotLiveVisual } from "./goatBotLiveVisuals";
import { goatBotMarkdownLinkTarget, type GoatBotMarkdownLinkTarget } from "./goatBotMarkdownLinks";
import { GOAT_THREAD_FEED_VIEW, goatBotNativeFeedViewAvailable } from "./goatBotNativeFeedView";
import { splitGoatBotReply } from "./goatBotReplyParts";
import type { GoatBotChatItem } from "./GoatBotUnreadMarker";

/**
 * GOAT Bot's chat on the native thread feed. Pure: GoatBotNativeFeed gives it
 * the chat's rows and live reply text, sends the batches it makes and routes the feed's taps through its action
 * table. Rows the native cells cannot draw keep the chat on the RN feed (goatBotNativeFeedFallback); an open question
 * (its answer buttons) and a failed send (Retry / Discard) are drawn by their RN rows in a strip under the native list
 * (goatBotNativeDocked).
 */

export { GOAT_THREAD_FEED_VIEW, goatBotNativeFeedViewAvailable };

/**
 * Rows whose controls only their RN row has, drawn in the strip under the native list instead of in it: a question
 * still offering answers (offered only until the person sends something, so usually among the newest rows; the strip
 * shows them below anything the bot posted after) and a send that failed, with its Retry / Discard.
 */
export function goatBotNativeDocked(item: GoatBotChatItem): boolean {
  return (item.kind === "bot" && item.options.length > 0) || (item.kind === "user" && item.delivery.state === "failed");
}

/** Why a chat keeps (or goes back to) the React Native feed. */
export type GoatBotNativeFallback =
  | "task"
  | "html-render"
  | "live-visual"
  | "table"
  | "media-attachment"
  | "markdown-media"
  | "invalid-row"
  | "refused";

function hasMediaAttachment(row: Extract<GoatBotRow, { kind: "user" }>): boolean {
  return (row.attachments ?? []).some((file) => {
    if (file.type === "image") return true;
    const dot = file.name.lastIndexOf(".");
    if (dot < 0) return false;
    const mime = mediaMimeTypeFromExtension(file.name.slice(dot));
    return mime !== null && (mime.startsWith("image/") || mime.startsWith("video/"));
  });
}

/** Text the RN reply draws with a viewer the native cells lack: a live visual, table card or inline media. */
function replyFallback(text: string, streaming = false): GoatBotNativeFallback | null {
  if (hasGoatBotLiveVisual(text)) return "live-visual";
  if (splitGoatBotReply(text, { streaming }).some((part) => part.kind === "table")) return "table";
  if (hasGoatBotInlineMedia(text)) return "markdown-media";
  return null;
}

/**
 * Null when the native feed can draw every row of this chat; otherwise the first reason it cannot. Work cards (kept
 * in the chat only by servers without task threads) carry links, disclosures and reachability the native card lacks;
 * html renders keep their bridge-secret WebView; live visuals, tables and a person's photos keep their RN viewers.
 * Live text counts too, so a visual still arriving is caught before its row is committed.
 */
export function goatBotNativeFeedFallback(
  items: ReadonlyArray<GoatBotChatItem>,
  liveText: ReadonlyMap<string, string> = new Map(),
  checkReply = replyFallback,
): GoatBotNativeFallback | null {
  for (const item of items) {
    if (item.kind === "task") return "task";
    if (item.kind === "html-render") return "html-render";
    if (item.kind === "user" && hasMediaAttachment(item)) return "media-attachment";
    if (item.kind === "bot") {
      const reason = checkReply(liveText.get(item.id) ?? item.text);
      if (reason !== null) return reason;
    }
  }
  return null;
}

// Timeline projection can replace even unchanged row objects. Retain only
// the current window of exact reply strings, including the live override.
function createBotEligibilityCheck() {
  let previous = new Map<string, GoatBotNativeFallback | null>();
  return (items: ReadonlyArray<GoatBotChatItem>, liveText: ReadonlyMap<string, string>) => {
    const next = new Map<string, GoatBotNativeFallback | null>();
    const result = goatBotNativeFeedFallback(items, liveText, (text) => {
      const cached = previous.get(text);
      const reason = cached === undefined ? replyFallback(text) : cached;
      next.set(text, reason);
      return reason;
    });
    previous = next;
    return result;
  };
}

/** Where a tap on a native row goes, kept by row id so the feed's event payloads never pick the target. */
export type GoatBotNativeAction =
  | { readonly kind: "artifact"; readonly artifactId: string; readonly version: number | null }
  | {
      readonly kind: "proposal";
      readonly proposalId: BotProposalCard["proposalId"];
      /** Still waiting for a decision when the row was drawn; expiresAt is checked again on the tap. */
      readonly open: boolean;
      readonly expiresAt: string;
    }
  | { readonly kind: "event"; readonly subject: GoatBotEventSubject }
  | { readonly kind: "thread"; readonly environmentId: EnvironmentId; readonly threadId: ThreadId };

/** Words the native side draws (it has no strings of its own), as the RN rows spell them. */
export interface GoatBotNativeLabels {
  readonly newMessages: string;
  readonly contextCleared: string;
  readonly botSessionReset: string;
  readonly accept: string;
  readonly dismiss: string;
  /** An artifact chip without a title. */
  readonly artifact: string;
  readonly formatTime: (iso: string) => string;
}

export interface GoatBotNativeMapInput {
  readonly items: ReadonlyArray<GoatBotChatItem>;
  /** Live text of replies still arriving, by row id (useGoatBotReplyText). */
  readonly liveText: ReadonlyMap<string, string>;
  readonly streaming: ReadonlySet<string>;
  /** What each reply ran on (useGoatBotScreenModelPolicy captions), by row id. */
  readonly captions: ReadonlyMap<string, string>;
  /** Proposals resolved, or being resolved, on this screen. */
  readonly settledProposals: ReadonlySet<string>;
  /** Whether an event line's routine or task opens from this screen (GoatBotScreen onOpenEvent). */
  readonly opensEvent: (subject: GoatBotEventSubject) => boolean;
  /**
   * The clock, read when an item is first mapped (and again when its inputs change), as each RN row reads the time
   * it mounts at: day stamps and a proposal's expiry.
   */
  readonly now: () => number;
  readonly labels: GoatBotNativeLabels;
}

export interface GoatBotNativeMapped {
  readonly rows: ReadonlyArray<FeedRow>;
  readonly actions: ReadonlyMap<string, GoatBotNativeAction>;
  /**
   * Rows whose words are the bot's, the only ones whose links open. A person's own words are drawn through the
   * native Markdown too, but a link they typed or pasted opens nothing, as their RN pill has no links.
   */
  readonly linkRows: ReadonlySet<string>;
  /**
   * Every row passes the native schema (checked once per mapped item, so a token re-checks one row) and no two rows
   * share an id.
   */
  readonly valid: boolean;
}

/** Ids of rows the mapper adds beside a chat row; "/" appears in no render key prefix. */
export const goatBotNativeAnswerId = (key: string) => "goat-bot-native/answer/" + key;
export const goatBotNativeFilesId = (key: string) => "goat-bot-native/files/" + key;

const lane = (value: string) => ({ base: 0, value });

/** The ids SessionClearedDividerRow draws (spelled here so this file needs no React Native). */
const SESSION_CLEARED = "session_cleared:";
const BOT_SESSION_RESET = "session_cleared:bot_session_reset:";

/**
 * A quoted reply reads as a Markdown quote above the reply, where GoatBotReplyQuote draws it. The quote is the
 * person's words, drawn as plain text there, so its links keep only their labels: inside the bot's row they would open.
 */
function quoted(quote: string): string {
  return (
    quote
      .replace(/\[([^\]]*)\]\([^)]*\)/g, "$1")
      .split("\n")
      .map((line) => "> " + line)
      .join("\n") + "\n\n"
  );
}

export function goatBotTaskStatus(card: Pick<GoatBotTaskCard, "tone">): WorkStatus {
  switch (card.tone) {
    case "active":
      return "running";
    case "attention":
      return "waiting";
    case "danger":
      return "failed";
    default:
      return "done";
  }
}

interface MappedItem {
  readonly rows: ReadonlyArray<FeedRow>;
  readonly actions: ReadonlyArray<readonly [string, GoatBotNativeAction]>;
}

interface CheckedItem extends MappedItem {
  readonly valid: boolean;
}

/** What an item's rows depend on beyond the item itself; equal inputs give the same row objects. */
interface ItemInputs {
  readonly live: string | undefined;
  readonly streaming: boolean;
  readonly caption: string | undefined;
  readonly settled: boolean;
  readonly opens: boolean;
}

/**
 * Mapped rows by source item, so a token re-maps only the streaming reply and the batcher skips every other row by
 * identity. One cache per feed and set of labels (createNativeChatMapper starts a new one when the words or the time
 * format change); the clock is read when an item is first mapped.
 */
export type GoatBotNativeRowCache = WeakMap<object, { readonly inputs: ItemInputs; readonly mapped: CheckedItem }>;

function itemInputs(item: GoatBotChatItem, input: GoatBotNativeMapInput): ItemInputs {
  return {
    live: input.liveText.get(item.id),
    streaming: input.streaming.has(item.id),
    caption: input.captions.get(item.id),
    settled: item.kind === "event" && item.botProposal !== undefined && input.settledProposals.has(item.botProposal.proposalId),
    opens: item.kind === "event" && item.subject !== undefined && input.opensEvent(item.subject),
  };
}

const sameInputs = (a: ItemInputs, b: ItemInputs) =>
  a.live === b.live && a.streaming === b.streaming && a.caption === b.caption && a.settled === b.settled && a.opens === b.opens;

function mapItem(item: GoatBotChatItem, inputs: ItemInputs, input: GoatBotNativeMapInput): MappedItem {
  const { labels } = input;
  if (item.kind === "unread") return { rows: [{ kind: "separator", id: item.id, label: labels.newMessages }], actions: [] };
  if (goatBotNativeDocked(item)) return { rows: [], actions: [] };
  const id = goatBotRenderKey(item);
  switch (item.kind) {
    case "day": {
      const { lead, time } = goatBotStampParts(item.at, input.now(), labels.formatTime);
      return { rows: [{ kind: "separator", id, label: lead && time ? lead + " " + time : lead + time }], actions: [] };
    }
    case "user": {
      const pending = item.delivery.state === "queued" || item.delivery.state === "sending";
      const time = labels.formatTime(item.createdAt);
      const rows: FeedRow[] = [
        { kind: "user", id, text: lane(item.text), ...(pending ? { pending: true } : {}), ...(time ? { timestamp: time } : {}) },
      ];
      if (item.attachments !== undefined && item.attachments.length > 0) {
        rows.push({
          kind: "media",
          id: goatBotNativeFilesId(id),
          items: item.attachments.map((file) => ({ id: file.id, kind: "file" as const, label: file.name })),
        });
      }
      return { rows, actions: [] };
    }
    case "bot": {
      const text = inputs.live ?? item.text;
      if (item.tone === "failure") return { rows: [{ kind: "status", id, tone: "danger", text: lane(text) }], actions: [] };
      const rows: FeedRow[] = [
        {
          kind: "assistant",
          id,
          text: lane((item.replyTo ? quoted(item.replyTo) : "") + text),
          ...(inputs.streaming ? { streaming: true } : {}),
          ...(inputs.caption ? { model: inputs.caption } : {}),
        },
      ];
      if (item.answer !== undefined) {
        const time = item.answeredAt === undefined ? "" : labels.formatTime(item.answeredAt);
        rows.push({
          kind: "user",
          id: goatBotNativeAnswerId(id),
          text: lane(item.answer),
          ...(item.answerSending ? { pending: true } : {}),
          ...(time ? { timestamp: time } : {}),
        });
      }
      return { rows, actions: [] };
    }
    case "artifact": {
      const { artifact } = item;
      return {
        rows: [{ kind: "artifact", id, artifactId: artifact.artifactId, title: artifact.title ?? labels.artifact }],
        actions: [[id, { kind: "artifact", artifactId: artifact.artifactId, version: artifact.version }]],
      };
    }
    case "event": {
      if (item.id.startsWith(SESSION_CLEARED)) {
        const label = item.id.startsWith(BOT_SESSION_RESET) ? labels.botSessionReset : labels.contextCleared;
        return { rows: [{ kind: "separator", id, label }], actions: [] };
      }
      const proposal = item.botProposal;
      if (proposal !== undefined) {
        const { fields } = proposal;
        const open = proposal.status === "pending" && Date.parse(proposal.expiresAt) > input.now() && !inputs.settled;
        return {
          rows: [
            {
              kind: "approval",
              id,
              requestId: proposal.proposalId,
              title: (fields.avatar ? fields.avatar + " " : "") + fields.name,
              detail: [fields.purpose, fields.why, fields.instructions].filter(Boolean).join("\n\n"),
              decisions: ["accept", "decline"],
              labels: [labels.accept, labels.dismiss],
              ...(open ? {} : { resolved: true }),
            },
          ],
          actions: [[id, { kind: "proposal", proposalId: proposal.proposalId, open, expiresAt: proposal.expiresAt }]],
        };
      }
      const subject = item.subject;
      if (subject !== undefined && inputs.opens && goatBotEventSubjectSpan(item) !== undefined) {
        return {
          rows: [{ kind: "botActivity", id, threadId: subject.id, title: item.text, status: "done" }],
          actions: [[id, { kind: "event", subject }]],
        };
      }
      return { rows: [{ kind: "status", id, tone: "info", text: lane(item.text) }], actions: [] };
    }
    case "task": {
      // goatBotNativeFeedFallback keeps chats with work cards on the RN feed; the card is mapped for completeness.
      const { card } = item;
      const target = card.target;
      return {
        rows: [
          {
            kind: "botActivity",
            id,
            threadId: target.kind === "thread" ? target.threadId : "",
            title: card.title,
            status: goatBotTaskStatus(card),
            ...(target.kind === "thread" && target.host ? { machine: target.host } : {}),
            detail: [card.statusLabel, card.attemptLabel, card.attentionLabel].filter(Boolean).join(" · "),
          },
        ],
        actions:
          target.kind === "thread"
            ? [[id, { kind: "thread", environmentId: target.environmentId, threadId: target.threadId }]]
            : [],
      };
    }
    case "html-render":
      // goatBotNativeFeedFallback keeps these chats on the RN feed.
      return { rows: [], actions: [] };
  }
}

export function mapGoatBotNativeRows(input: GoatBotNativeMapInput, cache?: GoatBotNativeRowCache): GoatBotNativeMapped {
  const rows: FeedRow[] = [];
  const actions = new Map<string, GoatBotNativeAction>();
  const linkRows = new Set<string>();
  const seen = new Set<string>();
  let valid = true;
  for (const item of input.items) {
    const inputs = itemInputs(item, input);
    const cached = cache?.get(item);
    const mapped = cached !== undefined && sameInputs(cached.inputs, inputs) ? cached.mapped : checked(mapItem(item, inputs, input));
    if (cache !== undefined && mapped !== cached?.mapped) cache.set(item, { inputs, mapped });
    valid &&= mapped.valid;
    for (const row of mapped.rows) {
      // The feed refuses a batch with a repeated id: such a chat is not drawn natively.
      if (seen.has(row.id)) {
        valid = false;
        continue;
      }
      seen.add(row.id);
      rows.push(row);
      if (row.kind === "assistant" || (row.kind === "status" && row.tone === "danger")) linkRows.add(row.id);
    }
    for (const [id, action] of mapped.actions) if (!actions.has(id)) actions.set(id, action);
  }
  return { rows, actions, linkRows, valid };
}

const checked = (mapped: MappedItem): CheckedItem => ({ ...mapped, valid: goatBotNativeRowsValid(mapped.rows) });

const sameLabels = (a: GoatBotNativeLabels, b: GoatBotNativeLabels) =>
  a === b ||
  (a.newMessages === b.newMessages && a.contextCleared === b.contextCleared && a.botSessionReset === b.botSessionReset &&
    a.accept === b.accept && a.dismiss === b.dismiss && a.artifact === b.artifact && a.formatTime === b.formatTime);

function sameLiveText(a: ReadonlyMap<string, string>, b: ReadonlyMap<string, string>): boolean {
  if (a === b) return true;
  if (a.size !== b.size) return false;
  for (const [id, text] of b) if (a.get(id) !== text) return false;
  return true;
}

/**
 * Whether a render brings nothing the rows depend on. The feed renders again for its own state and for props the
 * rows never read (history paging, the docked strip's renderer), and its live text map and labels are rebuilt each
 * time with the same contents; those renders keep the previous window and its row objects.
 */
const sameMapInput = (a: GoatBotNativeMapInput, b: GoatBotNativeMapInput) =>
  a.items === b.items && a.streaming === b.streaming && a.captions === b.captions &&
  a.settledProposals === b.settledProposals && a.opensEvent === b.opensEvent && a.now === b.now &&
  sameLiveText(a.liveText, b.liveText) && sameLabels(a.labels, b.labels);

/** Keep one verified, immutable chat window while its last reply streams.
 * Event actions, multiple sources and structural changes use the full mapper. Unchanged inputs return the
 * previous result itself, so the feed's send effect does not run and no row is mapped or compared again. */
export function createNativeChatMapper() {
  let cache: GoatBotNativeRowCache = new WeakMap();
  let cachedLabels: GoatBotNativeLabels | undefined;
  const check = createBotEligibilityCheck();
  let held: (Pick<GoatBotNativeMapInput, "items" | "streaming" | "captions"> & {
    readonly mapped: GoatBotNativeMapped;
  }) | undefined;
  let previous: { readonly input: GoatBotNativeMapInput; readonly result: NativeChatMapped } | undefined;

  const map = (input: GoatBotNativeMapInput): NativeChatMapped => {
    const { items, streaming, captions, liveText } = input;
    // Every row was drawn with the old words or time format: map the window again, then stream on from it.
    if (cachedLabels !== undefined && !sameLabels(cachedLabels, input.labels)) {
      cache = new WeakMap();
      held = undefined;
    }
    cachedLabels = input.labels;
    const last = items.at(-1);
    const single = last?.kind === "bot" && last.answer === undefined && last.options.length === 0 &&
      streaming.size === 1 && streaming.has(last.id) && liveText.size === 1 && liveText.has(last.id);
    if (single && held && held.items === items && held.streaming === streaming && held.captions === captions) {
      const mapped = held.mapped;
      const tail = mapItem(last, itemInputs(last, input), input).rows[0];
      if (tail && tail.id === mapped.rows.at(-1)?.id && validateRow(tail) !== null) {
        const rows = mapped.rows.slice();
        rows[rows.length - 1] = tail;
        return { ...mapped, rows, fallback: replyFallback(liveText.get(last.id)!, true) };
      }
    }

    const mapped = mapGoatBotNativeRows(input, cache);
    const fallback = check(items, liveText);
    // The live map uses source ids. Distinct native keys can share a source,
    // in which case the same token must update more than one row.
    const reusable = single && mapped.valid && fallback === null && items.every((item, i) => {
      if (i !== items.length - 1 && item.id === last.id) return false;
      if (item.kind === "day") return true;
      if (item.kind === "user") return !item.attachments?.length && !goatBotNativeDocked(item);
      return item.kind === "bot" && !goatBotNativeDocked(item);
    });
    held = reusable ? { items, streaming, captions, mapped } : undefined;
    return { ...mapped, fallback };
  };

  return (input: GoatBotNativeMapInput): NativeChatMapped => {
    if (previous !== undefined && sameMapInput(previous.input, input)) return previous.result;
    const result = map(input);
    previous = { input, result };
    return result;
  };
}

type NativeChatMapped = GoatBotNativeMapped & { readonly fallback: GoatBotNativeFallback | null };

/** True when every row passes the native schema (the reference reducer's validateRow, which Swift and Kotlin share). */
export function goatBotNativeRowsValid(rows: ReadonlyArray<FeedRow>): boolean {
  return rows.every((row) => validateRow(row) !== null);
}

/** An approval decision a proposal takes: accept or dismiss, nothing else the feed might send. */
export function goatBotProposalAccept(decision: ApprovalDecision): boolean | null {
  if (decision === "accept") return true;
  if (decision === "decline") return false;
  return null;
}

// ---------------------------------------------------------------------------------------------------------------
// Theme

/** Theme variables are `--color-*` names (generated-uniwind-themes.css) to CSS colors. */
export type GoatBotThemeVariables = Readonly<Record<string, string | undefined>>;

/**
 * The native feed's theme from the active palette, with the bot chat's own surfaces: the canvas is the screen
 * (`bg-screen`) and the person's messages use the GOAT Bot person bubble, as GoatBotPersonPill draws them. The status
 * dots follow GoatBotTaskRow's STATUS_DOT (running = foreground, done = muted, failed = danger; waiting is the feed's
 * warning). Type sizes follow the person's base font size.
 */
export function goatBotNativeFeedTheme(variables: GoatBotThemeVariables, baseFontSize: number): FeedThemeResult {
  const native: Record<string, string | undefined> = {};
  for (const [name, value] of Object.entries(variables)) native[name] = value === undefined ? undefined : themeColorToNativeColor(value);
  const personForeground = native["--color-goat-person-message-foreground"];
  const surfaces = {
    ...native,
    "--color-thread-canvas": native["--color-screen"],
    "--color-user-bubble": native["--color-goat-person-message"],
    "--color-user-bubble-foreground": personForeground,
    "--color-user-bubble-foreground-muted": personForeground === undefined ? undefined : themeColorWithAlpha(personForeground, 0.78),
  };
  const status = {
    running: native["--color-foreground"] ?? "",
    done: native["--color-foreground-muted"] ?? "",
    failed: native["--color-danger-foreground"] ?? "",
  };
  return threadFeedThemeFromVariables(surfaces, status, feedTypographyFromMarkdownSizes(resolveMarkdownFontSizes(baseFontSize)));
}

// ---------------------------------------------------------------------------------------------------------------
// Incremental batches

const lanesOf = (row: FeedRow): ReadonlyArray<TextLaneName> => TEXT_LANES_BY_KIND[row.kind];

function withoutLanes(row: FeedRow): FeedRow {
  const { text: _text, output: _output, ...fields } = row;
  return fields as FeedRow;
}

const fieldsKey = (row: FeedRow) => JSON.stringify(withoutLanes(row));

function pushRowChanges(ops: RowOp[], previous: FeedRow, next: FeedRow): void {
  if (fieldsKey(previous) !== fieldsKey(next)) ops.push({ op: "updateItem", row: withoutLanes(next) });
  for (const name of lanesOf(next)) {
    const held = previous[name]?.value ?? "";
    const value = next[name]?.value ?? "";
    if (held === value) continue;
    // Every lane the mapper makes starts at stream offset 0 and is never trimmed, so the held end is its length.
    if (value.startsWith(held)) {
      ops.push({ op: "appendText", id: next.id, lane: name, offset: held.length, text: value.slice(held.length), base: 0 });
    } else {
      ops.push({ op: "replaceText", id: next.id, lane: name, base: 0, text: value });
    }
  }
}

/**
 * The ops that turn `previous` into `next`, or null when only a whole new window can: rows kept by both must keep
 * their order. Removals come first, then field and lane changes of kept rows, then inserts anchored on the row before
 * them in `next` (kept, or inserted earlier in the same batch). Rows that are the same object are skipped unread.
 */
export function goatBotFeedOps(previous: ReadonlyArray<FeedRow>, next: ReadonlyArray<FeedRow>): RowOp[] | null {
  // The sender checks again after each acknowledgement, even if no new window arrived.
  if (previous === next) return [];
  // The mapper supplies immutable rows with unique ids. A streaming reply usually
  // changes just one row, so avoid rebuilding indexes for the entire chat.
  if (previous.length === next.length) {
    const changes: RowOp[] = [];
    for (let i = 0; i < next.length; i += 1) {
      const old = previous[i]!;
      const row = next[i]!;
      if (old === row) continue;
      if (old.id !== row.id || old.kind !== row.kind) return structuralFeedOps(previous, next);
      pushRowChanges(changes, old, row);
    }
    return changes;
  }
  return structuralFeedOps(previous, next);
}

function structuralFeedOps(previous: ReadonlyArray<FeedRow>, next: ReadonlyArray<FeedRow>): RowOp[] | null {
  const before = new Map(previous.map((row) => [row.id, row]));
  const kept = new Set<string>();
  for (const row of next) {
    const old = before.get(row.id);
    if (old !== undefined && old.kind === row.kind) kept.add(row.id);
  }
  const keptBefore = previous.filter((row) => kept.has(row.id)).map((row) => row.id);
  const keptAfter = next.filter((row) => kept.has(row.id)).map((row) => row.id);
  if (keptBefore.some((id, index) => keptAfter[index] !== id)) return null;
  const ops: RowOp[] = [];
  const removed = previous.filter((row) => !kept.has(row.id)).map((row) => row.id);
  if (removed.length > 0) ops.push({ op: "remove", ids: removed });
  for (const row of next) {
    const old = before.get(row.id);
    if (!kept.has(row.id) || old === row || old === undefined) continue;
    pushRowChanges(ops, old, row);
  }
  let run: FeedRow[] = [];
  let anchor: string | null = null;
  const flush = () => {
    if (run.length > 0) ops.push({ op: "insert", afterId: anchor, rows: run });
    run = [];
  };
  next.forEach((row, index) => {
    if (kept.has(row.id)) {
      flush();
      return;
    }
    if (run.length === 0) anchor = index === 0 ? null : next[index - 1]!.id;
    run.push(row);
  });
  flush();
  return ops;
}

/** Whole windows refused in a row after which the chat goes back to the RN feed for good. */
export const GOAT_BOT_NATIVE_REFUSAL_LIMIT = 2;

/**
 * The rows the native feed holds and its revision, as far as this side knows. `next` assumes each batch it returns
 * is applied; after a refusal (or a send that never reached the view) the following batch is a whole window on top
 * of the revision the feed kept. `gaveUp` turns true once GOAT_BOT_NATIVE_REFUSAL_LIMIT whole windows in a row were
 * refused, so a row the native side will not take cannot loop.
 */
export class GoatBotFeedBatcher {
  #rows: ReadonlyArray<FeedRow> = [];
  #revision = 0;
  #needsWindow = true;
  #lastWasWindow = false;
  #windowRefusals = 0;

  get revision(): number {
    return this.#revision;
  }

  get gaveUp(): boolean {
    return this.#windowRefusals >= GOAT_BOT_NATIVE_REFUSAL_LIMIT;
  }

  next(rows: ReadonlyArray<FeedRow>): RowBatch | null {
    if (this.gaveUp) return null;
    const ops = this.#needsWindow ? null : goatBotFeedOps(this.#rows, rows);
    if (ops !== null && ops.length === 0) return null;
    const batch: RowBatch = {
      fromRevision: this.#revision,
      revision: this.#revision + 1,
      ops: ops ?? [{ op: "resetWindow", rows }],
      hasMore: false,
    };
    this.#rows = rows;
    this.#revision = batch.revision;
    this.#needsWindow = false;
    this.#lastWasWindow = ops === null;
    return batch;
  }

  /** The feed took the last batch. */
  accepted(): void {
    if (this.#lastWasWindow) this.#windowRefusals = 0;
  }

  /** The feed refused the last batch and still holds `revision` (0 for a view that never took one). */
  refused(revision: number): void {
    if (this.#lastWasWindow) this.#windowRefusals += 1;
    this.#revision = revision;
    this.#needsWindow = true;
  }

  /**
   * The last batch never reached the view (not mounted yet, or the call threw). It still holds what it held before,
   * as far as this side knows; the next batch is a whole window on top of that, and nothing counts as refused.
   */
  notDelivered(fromRevision: number): void {
    this.#revision = fromRevision;
    this.#needsWindow = true;
  }

  /** The view is gone (the chat emptied); a new one starts at revision 0 and gets a whole window. */
  viewGone(): void {
    this.#rows = [];
    this.#revision = 0;
    this.#needsWindow = true;
    this.#lastWasWindow = false;
    this.#windowRefusals = 0;
  }
}

// ---------------------------------------------------------------------------------------------------------------
// Events

export interface GoatBotNativeEventContext {
  readonly environmentId: EnvironmentId | null;
  /** The shown conversation, whose workspace a file link's path belongs to. */
  readonly threadId: string | null;
  readonly threadRefs: () => ReadonlyArray<ScopedThreadRef>;
  readonly actions: ReadonlyMap<string, GoatBotNativeAction>;
  readonly linkRows: ReadonlySet<string>;
}

/** What the RN chat does for each target: the same handlers its rows call. */
export interface GoatBotNativeHandlers {
  readonly openThread: (thread: { readonly environmentId: EnvironmentId; readonly id: ThreadId }) => void;
  readonly openExternal: (href: string) => void;
  readonly openFile: (target: Extract<GoatBotMarkdownLinkTarget, { readonly kind: "file" }>) => void;
  readonly openArtifact: (artifact: { readonly artifactId: string; readonly version: number | null }) => void;
  readonly openEvent: (subject: GoatBotEventSubject) => void;
  readonly resolveProposal: (proposal: Extract<GoatBotNativeAction, { readonly kind: "proposal" }>, accept: boolean) => void;
  readonly copyCode: (code: string) => void;
}

export type GoatBotNativeEvent = {
  readonly [Name in keyof FeedEvents]: { readonly name: Name; readonly payload: FeedEvents[Name] };
}[keyof FeedEvents];

/** A link in bot text, opened as GoatBotMarkdown.openLink opens it; anything else opens nothing. */
function openLink(href: string, context: GoatBotNativeEventContext, handlers: GoatBotNativeHandlers): void {
  const target = goatBotMarkdownLinkTarget(href, context.environmentId, context.threadRefs(), context.threadId);
  if (target?.kind === "thread") handlers.openThread({ environmentId: target.thread.environmentId, id: target.thread.threadId });
  else if (target?.kind === "external") handlers.openExternal(target.href);
  else if (target?.kind === "file") handlers.openFile(target);
}

/**
 * Routes one native feed event. Row targets come from the action table by row id, and each kind of tap answers only
 * its own kind of action; the ids a payload carries (thread, artifact, request) never pick where a tap goes.
 */
export function dispatchGoatBotNativeEvent(
  event: GoatBotNativeEvent,
  context: GoatBotNativeEventContext,
  handlers: GoatBotNativeHandlers,
): void {
  switch (event.name) {
    case "onOpenFileLink":
      if (context.linkRows.has(event.payload.rowId)) openLink(event.payload.path, context, handlers);
      return;
    case "onOpenLink":
      if (context.linkRows.has(event.payload.rowId)) openLink(event.payload.url, context, handlers);
      return;
    case "onCopyCode":
      return handlers.copyCode(event.payload.code);
    case "onOpenThread": {
      const action = context.actions.get(event.payload.rowId);
      if (action?.kind === "thread") handlers.openThread({ environmentId: action.environmentId, id: action.threadId });
      else if (action?.kind === "event") handlers.openEvent(action.subject);
      return;
    }
    case "onOpenArtifact": {
      const action = context.actions.get(event.payload.rowId);
      if (action?.kind === "artifact") handlers.openArtifact({ artifactId: action.artifactId, version: action.version });
      return;
    }
    case "onApprovalDecision": {
      const action = context.actions.get(event.payload.rowId);
      const accept = goatBotProposalAccept(event.payload.decision);
      if (action?.kind === "proposal" && action.open && accept !== null) handlers.resolveProposal(action, accept);
      return;
    }
    default:
      // GOAT Bot rows have no Steer, media, turn diffs, templates, toggles or WebViews; scroll is the screen's.
      return;
  }
}
