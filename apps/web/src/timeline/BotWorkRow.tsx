// Bot chat: what a worker or a scheduled task reported, one quiet line each (bot-home/botWorkNotices.ts). Results that follow
// each other share one line. The whole report, its links and the way to the work's thread stand behind it.
import { goatBotPreviewText } from "@goat2/client/goat-bot-preview-text";
import type { ThreadId } from "@goat2/contracts";
import { use, useId, useState, type ReactNode } from "react";
import { shouldPreserveAssistantLineBreaks } from "~/lib/markdownPipeline.ts";
import { CheckIcon, ChevronDownIcon, CircleDotIcon, MinusIcon, TriangleAlertIcon } from "~/components/solar";
import { botWorkItems, type BotWorkItem, type BotWorkNotice, type BotWorkState } from "../bot-home/botWorkNotices.ts";
import ChatMarkdown from "../components/ChatMarkdown";
import { MessageCopyButton } from "../components/chat/MessageCopyButton";
import { TimelineRowCtx, type TimelineRow } from "../components/chat/timelineRowContext";
import { MESSAGE_HEADING_LEVEL, MessageAuthorHeading } from "../components/chat/TimelineRowParts";
import { InlineButton } from "../components/ui/button";
import { useWebT } from "../i18n/index.ts";
import { cn } from "../lib/utils";
import { formatDayAwareTimestamp } from "../timestampFormat";
import "../i18n/groups/threadView.ts";

const STATE_LABEL = {
  done: "chat.crossThread.status.done",
  failed: "chat.crossThread.status.failed",
  stopped: "threadView.botWork.stopped",
  ended: "threadView.botWork.ended",
} as const satisfies Record<BotWorkState, string>;

const PREVIEW_CHARS = 160;
const COMMIT = /\b(?=[0-9a-f]*\d)([0-9a-f]{7})[0-9a-f]{5,33}\b/g;

/** The first words of a report for one line: no Markdown, and a commit by its short name. */
export function workSummary(result: BotWorkNotice): string {
  if (result.ask) return goatBotPreviewText(result.ask).slice(0, PREVIEW_CHARS);
  const first = result.report.split("\n").find((line) => goatBotPreviewText(line).trim() !== "") ?? "";
  return goatBotPreviewText(first).replace(COMMIT, "$1").slice(0, PREVIEW_CHARS).trim();
}

type Tone = BotWorkState | "asks";
const toneOf = (result: BotWorkNotice): Tone => (result.ask === null ? result.state : "asks");
const TONE_ICON = { done: CheckIcon, failed: TriangleAlertIcon, stopped: MinusIcon, ended: MinusIcon, asks: CircleDotIcon } as const;
const toneClass = (tone: Tone) => (tone === "failed" ? "text-destructive" : tone === "asks" ? "text-(--signal-needs)" : "text-muted-foreground");

const RESULT_SCOPES = ["bot-work"] as const;
const GROUP_SCOPES = ["bot-work-group", "bot-work"] as const;

/** Open while any of its results is, so a new result or an older page never closes what the person reads. */
function useDisclosure(rowId: string, scopes: readonly [string, ...string[]], results: readonly BotWorkNotice[]) {
  const { workGroupViewState: { expandedEntries }, onToggleWorkEntry } = use(TimelineRowCtx);
  const keysOf = (scope: string) => results.map((result) => `${scope}:${result.messageId}`);
  const keys = scopes.flatMap(keysOf);
  const [chosen, setChosen] = useState<boolean | null>(null);
  const open = chosen ?? keys.some((key) => expandedEntries.has(key));
  const toggle = () => {
    onToggleWorkEntry(rowId, open);
    if (open) for (const key of keys) expandedEntries.delete(key);
    else for (const key of keysOf(scopes[0])) expandedEntries.add(key);
    setChosen(!open);
  };
  return { open, toggle };
}

function WorkLine(props: {
  readonly tone: Tone;
  readonly title: string;
  readonly status: string;
  readonly summary: string;
  readonly at: string;
  readonly open: boolean;
  readonly onToggle: () => void;
  readonly children: ReactNode;
}) {
  const { timestampFormat } = use(TimelineRowCtx);
  const bodyId = useId();
  const Icon = TONE_ICON[props.tone];
  const tone = toneClass(props.tone);
  return (
    <div className="min-w-0" data-bot-work-tone={props.tone}>
      <button
        type="button"
        aria-expanded={props.open}
        aria-controls={bodyId}
        data-scroll-anchor-ignore
        onClick={props.onToggle}
        className="flex min-h-8 w-full min-w-0 cursor-pointer items-center gap-2 px-1 rounded-(--chrome-radius-btn) text-left text-sm hover:bg-muted/45 focus-visible:outline-2 focus-visible:outline-ring pointer-coarse:min-h-11"
      >
        <Icon aria-hidden className={cn("size-4 shrink-0", tone)} />
        <span className="max-w-[55%] shrink-0 truncate font-medium text-foreground" data-bot-work-title="">{props.title}</span>
        <span className={cn("shrink-0 text-xs", tone)} data-bot-work-status="">{props.status}</span>
        <span className="min-w-0 flex-1 truncate text-muted-foreground" data-bot-work-summary="">{props.summary}</span>
        <span className="shrink-0 text-xs text-muted-foreground tabular-nums @max-[28rem]:hidden">
          {formatDayAwareTimestamp(props.at, timestampFormat)}
        </span>
        <ChevronDownIcon aria-hidden className={cn("size-3.5 shrink-0 text-muted-foreground", props.open && "rotate-180")} />
      </button>
      <div id={bodyId} hidden={!props.open}>{props.open ? props.children : null}</div>
    </div>
  );
}

function Report({ result }: { readonly result: BotWorkNotice }) {
  const t = useWebT();
  const ctx = use(TimelineRowCtx);
  if (result.report === "") return <p className="text-muted-foreground">{t("threadView.botWork.noReport")}</p>;
  return (
    <ChatMarkdown
      text={result.report}
      cwd={ctx.markdownCwd}
      threadRef={ctx.threadRef ?? undefined}
      panelThreadRef={ctx.panelThreadRef ?? undefined}
      lineBreaks={shouldPreserveAssistantLineBreaks(result.report)}
      skills={ctx.skills}
      headingLevelOffset={MESSAGE_HEADING_LEVEL}
      onUseArtifactTemplate={ctx.onUseArtifactTemplate}
      onRunShellCommand={ctx.onRunShellCommand}
      onImageExpand={ctx.onImageExpand}
    />
  );
}

function WorkResult({ rowId, item }: { readonly rowId: string; readonly item: BotWorkItem }) {
  const t = useWebT();
  const { onOpenThread, timestampFormat } = use(TimelineRowCtx);
  const { latest, earlier } = item;
  const { open, toggle } = useDisclosure(rowId, RESULT_SCOPES, [latest, ...earlier]);
  const status = (result: BotWorkNotice) => t(result.ask === null ? STATE_LABEL[result.state] : "chat.crossThread.status.needsYou");
  const { threadId } = latest;
  return (
    <WorkLine tone={toneOf(latest)} title={latest.title} status={status(latest)} summary={workSummary(latest)} at={latest.at} open={open} onToggle={toggle}>
      <div className="mt-1 mb-2 rounded-(--well-radius) bg-muted/45 text-sm" data-bot-work-report="">
        <div className="max-h-96 overflow-auto px-3 py-2.5 [overflow-wrap:anywhere]" tabIndex={0} role="group" aria-label={latest.title}>
          {/* The line above cuts a long title. */}
          <p className="mb-1.5 font-medium">{latest.title}</p>
          <Report result={latest} />
          {earlier.toReversed().map((result) => (
            <section key={result.messageId} className="mt-3 border-t border-border/60 pt-2.5" data-bot-work-earlier="">
              <p className="mb-1 text-xs text-muted-foreground">
                {t("threadView.botWork.earlier")} · {status(result)} · {formatDayAwareTimestamp(result.at, timestampFormat)}
              </p>
              <Report result={result} />
            </section>
          ))}
        </div>
        <div className="flex items-center gap-2 px-3 pb-2 text-xs">
          {threadId !== null ? (
            <InlineButton onClick={() => onOpenThread(threadId as ThreadId)} data-bot-work-open="">{t("threadView.botWork.open")}</InlineButton>
          ) : null}
          <span className="flex-1" />
          {latest.report !== "" ? <MessageCopyButton text={latest.report} label={t("threadView.botWork.copy")} variant="ghost" /> : null}
        </div>
      </div>
    </WorkLine>
  );
}

function WorkGroup({ rowId, items, results }: { readonly rowId: string; readonly items: readonly BotWorkItem[]; readonly results: readonly BotWorkNotice[] }) {
  const t = useWebT();
  // A row of one result has no group line: a second result keeps an open report open.
  const { open, toggle } = useDisclosure(rowId, GROUP_SCOPES, results);
  const failed = items.filter((item) => item.latest.state === "failed");
  const done = items.every((item) => item.latest.state === "done");
  // A failure is what the closed line has to say.
  const told = (failed.length > 0 ? failed : items).map((item) => item.latest.title).toReversed().join(", ");
  return (
    <WorkLine
      tone={failed.length > 0 ? "failed" : done ? "done" : "ended"}
      title={t("threadView.botWork.results", { count: items.length })}
      status={failed.length > 0 ? t(failed.length === 1 ? "chat.callsFailedOne" : "chat.callsFailedOther", { count: failed.length }) : t(done ? STATE_LABEL.done : STATE_LABEL.ended)}
      summary={told}
      at={results.at(-1)?.at ?? ""}
      open={open}
      onToggle={toggle}
    >
      <ul className="ps-6">
        {items.map((item) => <li key={item.latest.workKey}><WorkResult rowId={rowId} item={item} /></li>)}
      </ul>
    </WorkLine>
  );
}

export function BotWorkRow({ row }: { readonly row: Extract<TimelineRow, { kind: "bot-work" }> }) {
  const t = useWebT();
  const items = botWorkItems(row.results);
  const [only] = items;
  return (
    <div className="@container w-full min-w-0">
      <MessageAuthorHeading>{t("threadView.botWork.heading")}</MessageAuthorHeading>
      {items.length === 1 && only ? <WorkResult rowId={row.id} item={only} /> : <WorkGroup rowId={row.id} items={items} results={row.results} />}
    </div>
  );
}
