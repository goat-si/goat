import type {
  EnvironmentId,
  OrchestrationV2ProjectedTurnItem,
  OrchestrationV2TurnItem,
  ScopedThreadRef,
  ThreadId,
} from "@goat2/contracts";
import {
  toolCallLines,
  turnItemDetailRevision,
  turnItemNeedsDetailFetch,
  turnItemOutputImages,
  turnItemOutputLinks,
  turnItemOutputText,
} from "@goat2/client/runtime/work-log/itemDetail";
import { commandDisplayText } from "@goat2/client/work-log";
import { computerUseDisplayInput } from "@goat2/client/runtime/work-log/computerUse";
import { formatDiffCount } from "@goat2/client/diff-count";
import { dynamicToolTitle } from "@goat2/client/runtime/shared/toolActivity";
import { isJavaScriptReplTool } from "@goat2/client/runtime/shared/toolSurface";
import { ExternalLinkIcon, GitBranchIcon, RotateCcwIcon } from "~/components/solar";
import { memo, type ReactNode, Suspense, use } from "react";

import { useWebLocale, useWebT } from "../../i18n/index";
import { localizeWorkLabel } from "../../i18n/workLabels.ts";
import { capToolOutput } from "./toolOutputDisplayCap";
import { canOpenLinksInApp, resolveLinkTarget } from "../../browser/browserLinkTarget";
import { useOpenLink } from "../../browser/useOpenLink";
import { useClientSettings } from "../../hooks/useSettings";
import { useRenderedAppearance } from "../../hooks/useTheme";
import type { OpenTurnDiff } from "../../diffPanelStore";
import { cn } from "../../lib/utils";
import { resolveDiffThemeName } from "../../lib/diffRendering";
import { getSyntaxHighlighterPromise, useSyntaxHighlighterLease } from "../../lib/syntaxHighlighting";
import { useTurnItemDetail } from "../../state/queries";
import { useV2ItemSupport } from "../../state/v2ItemSupport";
import { formatWorkspaceRelativePath } from "../../filePathDisplay";
import { Button } from "../ui/button";
import ChatMarkdown from "../ChatMarkdown";
import { ChatMarkdownAssetImage } from "./ChatMarkdownMedia";
import { RenderErrorBoundary } from "../RenderErrorBoundary";
import { CommandOutputPanel, useCommandOutputStreaming } from "./CommandOutputPanel";
import { formatFileChangeLine } from "./V2ItemInspector.logic";
import { fileChangeDiffTarget } from "../../timeline/fileChangeDiffTarget";
import { resolveExternalWebLinkHref } from "./externalLinkContextMenu";
import type { ExpandedImagePreview } from "./ExpandedImagePreview";
import { CopyRegion, ShellCommandLine, ToolCallCard } from "./ToolCallCard";
import { useInitialOutputReady, type TurnItemSource } from "./timelineRowContext";
import { OutputLoadError } from "./OutputLoadError";
import { CheckpointRollbackButton } from "./CheckpointRollbackButton";
import "../../i18n/groups/threadView.ts";

interface V2ItemInspectorProps {
  readonly onInitialOutputReady?: (() => void) | undefined;
  readonly projectedItem: OrchestrationV2ProjectedTurnItem;
  readonly environmentId: EnvironmentId;
  readonly cwd?: string | undefined;
  readonly workspaceRoot?: string | undefined;
  readonly onOpenThread: (threadId: ThreadId) => void;
  readonly onOpenTurnDiff?: OpenTurnDiff | undefined;
  readonly onRollbackCheckpoint?: (input: {
    readonly checkpointId: string;
    readonly scopeId: string;
  }) => void;
  readonly onImageExpand?: ((preview: ExpandedImagePreview) => void) | undefined;
  /** Set where the surrounding row already shows the file label, counts and Open diff. */
  readonly hideFileChangeSummary?: boolean;
  readonly source?: TurnItemSource | undefined;
}

function SyntaxTokens({
  text,
  language,
}: {
  readonly text: string;
  readonly language: "json" | "typescript";
}) {
  const resolvedTheme = useRenderedAppearance();
  useSyntaxHighlighterLease();
  const highlighter = use(getSyntaxHighlighterPromise(language));
  const { tokens } = highlighter.codeToTokens(text, {
    lang: language,
    theme: resolveDiffThemeName(resolvedTheme),
  });
  return tokens.flatMap((line, lineIndex) => [
    lineIndex > 0 ? "\n" : "",
    ...line.map((token) => (
      <span key={token.offset} style={{ color: token.color }}>
        {token.content}
      </span>
    )),
  ]);
}

const monoClassName =
  "font-mono text-(length:--font-size-code,var(--text-2xs)) leading-relaxed whitespace-pre-wrap break-words select-text";

function isJsonText(text: string): boolean {
  if (!text) return false;
  try {
    JSON.parse(text);
    return true;
  } catch {
    return false;
  }
}

function StructuredValue({
  value,
  highlightJson = false,
  language,
  copyable = true,
}: {
  readonly value: unknown;
  readonly highlightJson?: boolean;
  readonly language?: "typescript";
  /** False inside a CopyRegion, which already copies the whole value. */
  readonly copyable?: boolean;
}) {
  const t = useWebT();
  const whole = typeof value === "string" ? value : JSON.stringify(value, null, 2);
  if (!whole) return null;
  const { text, totalBytes, truncated } = capToolOutput(whole);
  const isJson = highlightJson && !truncated && isJsonText(text);
  const shown = (
    <pre className={cn("max-h-80 overflow-auto text-muted-foreground", monoClassName)}>
      {language || isJson ? (
        <RenderErrorBoundary fallback={text}>
          <Suspense fallback={text}>
            <SyntaxTokens text={text} language={language ?? "json"} />
          </Suspense>
        </RenderErrorBoundary>
      ) : (
        text
      )}
    </pre>
  );
  if (!truncated) return shown;
  const capped = <><TruncatedNotice size={totalBytes} />{shown}</>;
  return copyable ? <CopyRegion text={whole} label={t("threadView.copyOutput")}>{capped}</CopyRegion> : capped;
}

function TruncatedNotice({ size }: { readonly size: number }) {
  const t = useWebT();
  return <div className="pe-7 text-muted-foreground italic">{t("chat.valueDisplayTruncated", { size })}</div>;
}

/** One named input of a tool call, drawn inline until it is too long to draw whole. */
function InputValue({ value }: { readonly value: string }) {
  const { text, totalBytes, truncated } = capToolOutput(value);
  return truncated ? <><TruncatedNotice size={totalBytes} />{text}</> : value;
}

function useFetchedTurnItem(
  projectedItem: OrchestrationV2ProjectedTurnItem,
  environmentId: EnvironmentId,
  source: TurnItemSource | undefined,
  skip = false,
) {
  const t = useWebT();
  const wireItem = projectedItem.item;
  const fetches = !skip && turnItemNeedsDetailFetch(wireItem);
  const detail = useTurnItemDetail(
    fetches
      ? {
          environmentId,
          threadId: projectedItem.sourceThreadId,
          itemId: projectedItem.sourceItemId,
          revision: turnItemDetailRevision(wireItem),
        }
      : null,
    source?.detail,
  );
  const fetchedItem = detail.data?.item;
  const item = fetchedItem?.type === wireItem.type ? fetchedItem : wireItem;
  return {
    item,
    output: {
      output: turnItemOutputText(item, { omitLinks: true }),
      images: turnItemOutputImages(item),
      links: turnItemOutputLinks(item),
      environmentId,
      pending: item === wireItem && detail.isPending,
      error:
        item !== wireItem
          ? null
          : detail.data?.item === null
            ? t("threadView.outputGone")
            : detail.error,
      empty: fetches && item !== wireItem,
    },
  };
}

interface ToolOutputState {
  readonly output: string | null;
  readonly images: ReturnType<typeof turnItemOutputImages>;
  readonly links: ReturnType<typeof turnItemOutputLinks>;
  readonly environmentId: EnvironmentId;
  readonly pending: boolean;
  readonly error: string | null;
  readonly empty: boolean;
  /** Inside a tool call card, where output gets a shorter, edge-faded scroller. */
  readonly compact?: boolean;
  readonly onImageExpand?: ((preview: ExpandedImagePreview) => void) | undefined;
}

function ToolOutputImages(props: ToolOutputState) {
  const t = useWebT();
  return props.images.map((resource) => (
    <ChatMarkdownAssetImage
      key={resource.index}
      environmentId={props.environmentId}
      resource={resource}
      alt={t("threadView.toolImage")}
      maxHeightRem={16}
      onImageExpand={props.onImageExpand}
    />
  ));
}

function ToolOutput(props: ToolOutputState & { readonly hideImages?: boolean }) {
  const t = useWebT();
  const display = props.output ? capToolOutput(props.output) : null;
  const notice = display?.truncated ? <div className="pe-7 text-muted-foreground italic">{t("chat.outputDisplayTruncated", { size: display.totalBytes })}</div> : null;
  const links =
    props.links.length > 0 ? (
      <ul className="space-y-0.5">
        {props.links.map((link) => {
          const href = resolveExternalWebLinkHref(link.uri);
          return (
            <li key={link.uri} className="truncate">
              {href ? (
                <a
                  href={href}
                  target="_blank"
                  rel="noreferrer"
                  className="inline-flex items-center gap-1 text-foreground/85 hover:underline"
                >
                  {link.name}
                  <ExternalLinkIcon className="size-3 shrink-0" />
                </a>
              ) : (
                <span className="text-foreground/85">{link.name}</span>
              )}
            </li>
          );
        })}
      </ul>
    ) : null;
  const text = props.output ? (
    props.compact ? (
      <CopyRegion text={props.output} label={t("threadView.copyOutput")}>
        {notice}
        <div className="scroll-edge-fade max-h-48 overflow-auto pe-7 text-foreground/80">
          {display?.text}
        </div>
      </CopyRegion>
    ) : display?.truncated ? (
      // Only the tail renders, so the whole output stays reachable through Copy.
      <CopyRegion text={props.output} label={t("threadView.copyOutput")}>
        {notice}
        <div className="max-h-80 overflow-auto pe-7 text-muted-foreground">{display.text}</div>
      </CopyRegion>
    ) : (
      <div className="max-h-80 overflow-auto text-muted-foreground">{props.output}</div>
    )
  ) : props.pending ? (
    <div className="text-muted-foreground italic">{t("threadView.loadingOutput")}</div>
  ) : props.error ? (
    <OutputLoadError error={props.error} />
  ) : props.empty && props.images.length === 0 && links === null ? (
    <div className="text-muted-foreground italic">{t("chat.noOutput")}</div>
  ) : null;
  return (
    <>
      {props.hideImages ? null : <ToolOutputImages {...props} />}
      {links}
      {text}
    </>
  );
}

export function FetchedToolOutput(props: {
  readonly onInitialOutputReady?: (() => void) | undefined;
  readonly projectedItem: OrchestrationV2ProjectedTurnItem;
  readonly environmentId: EnvironmentId;
  readonly onImageExpand?: ((preview: ExpandedImagePreview) => void) | undefined;
  readonly source?: TurnItemSource | undefined;
}) {
  const { output } = useFetchedTurnItem(props.projectedItem, props.environmentId, props.source);
  useInitialOutputReady(output.pending, props.onInitialOutputReady);
  return (
    <div className={cn("mt-1.5 space-y-1.5", monoClassName)}>
      <ToolOutput {...output} onImageExpand={props.onImageExpand} />
    </div>
  );
}

function ToolCallBody(
  props: ToolOutputState & {
    readonly command?: string;
    readonly args?: unknown;
    readonly toolName?: string | null;
    readonly title?: string;
    readonly exitCode?: number | undefined;
    /** Replaces fetched output. */
    readonly outputSlot?: ReactNode;
  },
) {
  const t = useWebT();
  const call = toolCallLines({ command: props.command, args: props.args });
  const command = call.command;
  const shownCommand = command === null ? null : capToolOutput(command);
  // Copy what the card shows: the same key/value lines or the same formatted text.
  const inputText =
    call.argsText ?? call.args?.map(([key, value]) => `${key} ${value}`).join("\n") ?? "";
  const failedExit = props.exitCode !== undefined && props.exitCode !== 0;
  return (
    <ToolCallCard
      title={command !== null ? t("threadView.shell") : (props.title ?? t("threadView.tool"))}
      footer={failedExit ? t("threadView.exitCode", { code: props.exitCode }) : null}
    >
      <div className={cn("space-y-1.5", monoClassName)}>
        <ToolOutputImages {...props} />
        {command !== null ? (
          <CopyRegion text={commandDisplayText(command)} label={t("threadView.copyCommand")}>
            {shownCommand?.truncated ? <TruncatedNotice size={shownCommand.totalBytes} /> : null}
            <ShellCommandLine command={shownCommand?.truncated ? shownCommand.text : command} />
          </CopyRegion>
        ) : null}
        {inputText ? (
          <CopyRegion text={inputText} label={t("threadView.copyInput")}>
            <div className="pe-7">
              {call.args ? (
                <div className="text-foreground/85">
                  {call.args.map(([key, value]) => (
                    <div key={key}>
                      <span className="text-muted-foreground">{key} </span>
                      {key === "code" && isJavaScriptReplTool(props.toolName) ? (
                        <StructuredValue value={value} language="typescript" copyable={false} />
                      ) : (
                        <InputValue value={value} />
                      )}
                    </div>
                  ))}
                </div>
              ) : null}
              {call.argsText ? <StructuredValue value={call.argsText} highlightJson copyable={false} /> : null}
            </div>
          </CopyRegion>
        ) : null}
        {props.outputSlot ?? <ToolOutput {...props} compact hideImages />}
      </div>
    </ToolCallCard>
  );
}

function FileChangeDetail({
  projectedItem,
  item,
  workspaceRoot,
  hideSummary,
  onOpenTurnDiff,
}: {
  readonly projectedItem: OrchestrationV2ProjectedTurnItem;
  readonly item: Extract<OrchestrationV2TurnItem, { type: "file_change" }>;
  readonly workspaceRoot: string | undefined;
  readonly hideSummary: boolean;
  readonly onOpenTurnDiff: V2ItemInspectorProps["onOpenTurnDiff"];
}) {
  const t = useWebT();
  const diffTarget = fileChangeDiffTarget(projectedItem);
  const failedDiff = item.status === "failed" && item.diffStr?.trim() ? item.diffStr : null;
  const changes = item.changes ?? [];
  const path = formatWorkspaceRelativePath(item.fileName, workspaceRoot);
  return (
    <div className="space-y-2">
      {hideSummary ? (
        // Nothing else to show: name the full path instead of an empty panel.
        failedDiff === null && changes.length === 0 ? (
          <div className="break-all font-mono text-muted-foreground">{path}</div>
        ) : null
      ) : (
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-muted-foreground">
            {changes.length > 1 ? t("threadView.filesTotal", { count: changes.length }) : path}
          </span>
          {item.additions !== undefined || item.deletions !== undefined ? (
            <span>
              <span className="text-diff-addition">+{formatDiffCount(item.additions ?? 0)}</span>{" "}
              <span className="text-diff-deletion">-{formatDiffCount(item.deletions ?? 0)}</span>
            </span>
          ) : null}
          {diffTarget !== null && onOpenTurnDiff ? (
            <Button
              size="xs"
              variant="outline"
              onClick={() =>
                onOpenTurnDiff?.(diffTarget.runId, diffTarget.filePath, diffTarget.sourceItem)
              }
            >
              {t("changedFiles.openDiff")}
            </Button>
          ) : null}
        </div>
      )}
      {failedDiff !== null ? <StructuredValue value={failedDiff} /> : null}
      {changes.length > 0 ? (
        <ul className="space-y-1 font-mono text-muted-foreground">
          {changes.map((change, index) => (
            <li key={JSON.stringify([index, change.operation, change.oldPath, change.path])}>
              {formatFileChangeLine(change, workspaceRoot)}
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  );
}

function WebSearchResultLink(props: {
  readonly href: string;
  readonly threadRef: ScopedThreadRef;
  readonly children: ReactNode;
}) {
  const openLink = useOpenLink(props.threadRef);
  // Subscribe so the synchronous _blank decision sees hydrated settings, as ChatMarkdown does.
  const linkTargetPreference = useClientSettings((settings) => settings.browserLinkTarget);
  return (
    <a
      href={props.href}
      target="_blank"
      rel="noreferrer"
      className="inline-flex items-center gap-1 font-medium text-foreground hover:underline"
      onClick={(event) => {
        if (
          resolveLinkTarget({
            url: props.href,
            event,
            preference: linkTargetPreference,
            canOpenInApp: canOpenLinksInApp(props.threadRef),
          }) !== "app"
        ) {
          return;
        }
        event.preventDefault();
        void openLink(props.href, { event }).catch(console.error);
      }}
    >
      {props.children}
      <ExternalLinkIcon className="size-3" />
    </a>
  );
}

export const V2ItemInspector = memo(function V2ItemInspector(props: V2ItemInspectorProps) {
  const t = useWebT();
  const locale = useWebLocale();
  // Command rows stream their output, including the final output, from the server.
  const environmentStreamsOutput = useCommandOutputStreaming(props.environmentId);
  const streamsOutput =
    (props.source !== undefined || environmentStreamsOutput) &&
    props.projectedItem.item.type === "command_execution";
  const fetched = useFetchedTurnItem(
    props.projectedItem,
    props.environmentId,
    props.source,
    streamsOutput,
  );
  const item = fetched.item;
  const outputState = fetched.output;
  const support = useV2ItemSupport({
    environmentId: props.environmentId,
    sourceThreadId: props.projectedItem.sourceThreadId,
    sourceItemId: props.projectedItem.sourceItemId,
  });
  useInitialOutputReady(streamsOutput || outputState.pending, props.onInitialOutputReady);
  return (
    <div className="space-y-2 text-xs" data-v2-item-inspector={item.type}>
      {item.type === "reasoning" && item.text ? (
        <div className="rounded-md border border-border/45 bg-muted/15 p-2 italic text-muted-foreground">
          <ChatMarkdown
            text={item.text}
            cwd={props.cwd}
            threadRef={{
              environmentId: props.environmentId,
              threadId: props.projectedItem.sourceThreadId,
            }}
            lineBreaks
          />
        </div>
      ) : null}

      {item.type === "command_execution" ? (
        <ToolCallBody
          command={item.input}
          exitCode={item.exitCode}
          {...outputState}
          onImageExpand={props.onImageExpand}
          outputSlot={
            streamsOutput ? (
              <CommandOutputPanel
                onInitialOutputReady={props.onInitialOutputReady}
                environmentId={props.environmentId}
                threadId={props.projectedItem.sourceThreadId}
                itemId={props.projectedItem.sourceItemId}
                source={props.source?.commandOutput}
              />
            ) : undefined
          }
        />
      ) : null}

      {item.type === "file_change" ? (
        <FileChangeDetail
          projectedItem={props.projectedItem}
          item={item}
          workspaceRoot={props.workspaceRoot}
          hideSummary={props.hideFileChangeSummary === true}
          onOpenTurnDiff={props.onOpenTurnDiff}
        />
      ) : null}

      {item.type === "file_search" && item.pattern?.trim() ? (
        <div className={cn("text-foreground/85", monoClassName)}>{item.pattern}</div>
      ) : null}

      {item.type === "web_search" && item.patterns?.length ? (
        <div className={cn("text-foreground/85", monoClassName)}>{item.patterns.join("\n")}</div>
      ) : null}

      {item.type === "file_search" && item.results?.length ? (
        <ul className="space-y-1">
          {item.results.map((result) => (
            <li key={JSON.stringify(result)}>
              <span className="font-mono text-foreground/80">
                {formatWorkspaceRelativePath(result.fileName, props.workspaceRoot)}
                {result.line === undefined ? "" : `:${result.line}`}
                {result.column === undefined ? "" : `:${result.column}`}
              </span>
              {result.preview ? (
                <p className="mt-0.5 whitespace-pre-wrap text-muted-foreground">{result.preview}</p>
              ) : null}
            </li>
          ))}
        </ul>
      ) : null}

      {item.type === "web_search" && item.results?.length ? (
        <ul className="space-y-1.5">
          {item.results.map((result) => {
            const safeHref = resolveExternalWebLinkHref(result.url);
            return (
              <li key={JSON.stringify(result)}>
                {safeHref ? (
                  <WebSearchResultLink
                    href={safeHref}
                    threadRef={{
                      environmentId: props.environmentId,
                      threadId: props.projectedItem.sourceThreadId,
                    }}
                  >
                    {result.title ?? result.url}
                  </WebSearchResultLink>
                ) : (
                  <p className="font-medium text-foreground">
                    {result.title ?? result.url ?? t("threadView.searchResult")}
                  </p>
                )}
                {result.snippet ? <p className="text-muted-foreground">{result.snippet}</p> : null}
              </li>
            );
          })}
        </ul>
      ) : null}

      {item.type === "dynamic_tool" ? (
        <ToolCallBody
          toolName={item.toolName}
          title={localizeWorkLabel(
            dynamicToolTitle(item.toolName, item.input, item.title) ??
              (item.title?.trim() || item.toolName || t("threadView.tool")),
            locale,
          )}
          args={computerUseDisplayInput(item.toolName, item.input)}
          {...outputState}
          onImageExpand={props.onImageExpand}
        />
      ) : null}

      {item.type === "approval_request" ? <StructuredValue value={item.prompt} /> : null}
      {item.type === "user_input_request" ? (
        <StructuredValue
          value={item.questions
            .map((question) =>
              [question.question, ...question.options.map((option) => `• ${option.label}`)].join(
                "\n",
              ),
            )
            .join("\n\n")}
        />
      ) : null}
      {item.type === "notification" ? <StructuredValue value={item.detail} /> : null}
      {item.type === "system_notice" ? <StructuredValue value={item.message} /> : null}
      {item.type === "error" ? <StructuredValue value={localizeWorkLabel(item.failure.message, locale)} /> : null}
      {item.type === "proposed_plan" ? <StructuredValue value={item.markdown} /> : null}
      {item.type === "todo_list" ? (
        <StructuredValue
          value={item.steps
            .map((step) => `${step.status === "completed" ? "✓" : "○"} ${step.text}`)
            .join("\n")}
        />
      ) : null}

      {item.type === "checkpoint" ? (
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-muted-foreground">
            {t("threadView.checkpointFiles", {
              status: support.checkpoint?.status ?? item.status,
              count: (item.filesTotal?.count ?? item.files.length).toLocaleString(locale),
            })}
          </span>
          {props.onRollbackCheckpoint ? <CheckpointRollbackButton ready={support.checkpoint?.status === "ready"} sourceThreadId={props.projectedItem.sourceThreadId} onRollback={() => props.onRollbackCheckpoint?.({ checkpointId: item.checkpointId, scopeId: item.scopeId })} /> : null}
        </div>
      ) : null}

      {item.type === "fork" ? (
        <Button size="xs" variant="outline" onClick={() => props.onOpenThread(item.targetThreadId)}>
          <GitBranchIcon className="size-3" />
          {t("fork.open")}
        </Button>
      ) : null}

      {item.type === "subagent" && item.childThreadId !== null ? (
        <Button size="xs" variant="outline" onClick={() => props.onOpenThread(item.childThreadId!)}>
          {t("threadView.openSubagentThread")}
        </Button>
      ) : null}

      {item.type === "handoff" ? (
        <div className="space-y-1 text-muted-foreground">
          <p>
            {item.fromProviderInstanceIds.join(", ")} → {item.toProviderInstanceId}
          </p>
          <p>
            {item.strategy.replaceAll("_", " ")} · {support.contextHandoff?.status ?? item.status}
          </p>
          {support.contextTransfer ? (
            <p>
              {t("threadView.transfer", {
                type: support.contextTransfer.type.replaceAll("_", " "),
                status: support.contextTransfer.status,
              })}
            </p>
          ) : null}
        </div>
      ) : null}
    </div>
  );
});
