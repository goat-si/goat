import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { withClientRuntimeImports } from "./testing/clientRuntimeImports.ts";
import { withEnglishInCode } from "./testing/interfaceWords.ts";

// The row adds screen metadata, thumbnails, and setup refusal recovery. Strip every approved seam and check
// that the remainder is still the v1 lift byte for byte.
const V1 = "369891e01ddff3e839e1a470a68ceb86ebcb527d13780e2cfa21a2a8d964d35a";
const ADAPTATIONS: ReadonlyArray<readonly [string, string]> = [
  // A turn the agent began after background work ended opens with a line that leads back to that work.
  [
    `import { backgroundWakeOf } from "../../timeline/workflowItems.ts";
import { WorkflowWakeDivider } from "../../timeline/workflow/WorkflowWakeDivider.tsx";
`,
    "",
  ],
  ["  const wake = backgroundWakeOf(item);\n  if (wake) return <WorkflowWakeDivider trigger={wake.trigger} />;\n", ""],
  // Audit of the desktop parity work (2026-12-24): the row's ink is not thinned, so it reads above 4.5:1.
  ['? "text-secondary-label"', '? "text-secondary-label/85"'],
  // The thumbnail's corner follows the corner setting.
  ["h-20 max-w-32 rounded-sm object-contain", "h-20 max-w-32 rounded object-contain"],
  // Phase 09 + 10: work-log 14px/1.5px micro-glyphs, 3px mid-dot run dedupe, cd directory suffix, and trailing meta alignment.
  // Consecutive identical unresolved failed tool calls render a subtle ×N count badge beside the label.
  ["  repeatCount?: number | undefined;\n", ""],
  [
    `            {props.repeatCount !== undefined && props.repeatCount > 1 ? (
              <span
                data-work-repeat-count={props.repeatCount}
                className={cn(
                  "ms-1.5 inline-flex shrink-0 items-center rounded-md px-1.5 text-xs font-medium tabular-nums",
                  warning ? "bg-warning/10 text-warning" : "bg-destructive/10 text-destructive",
                )}
              >
                {\`×\${props.repeatCount}\`}
              </span>
            ) : null}
`,
    "",
  ],
  ["  const hasRepeatCount = props.repeatCount !== undefined && props.repeatCount > 1;\n", ""],
  ["commandDirectory || hasRepeatCount || auditLabel", "commandDirectory || auditLabel"],
  [
    `  const accessiblePreview =
    [
      threadLabel?.text ??
        (commandDirectory
          ? \`\${previewText} \${tr("timeline.workCommandDirectory", { directory: commandDirectory })}\`
          : previewText),
      answerPreview,
      toolSummary,
      auditLabel,
      lineCounts ? lineCountsAccessibleText(lineCounts) : null,
    ]
      .filter(Boolean)
      .join(": ") + (hasRepeatCount ? \` ×\${props.repeatCount}\` : "");`,
    `  const accessiblePreview = [
    threadLabel?.text ??
      (commandDirectory
        ? \`\${previewText} \${tr("timeline.workCommandDirectory", { directory: commandDirectory })}\`
        : previewText),
    answerPreview,
    toolSummary,
    auditLabel,
    lineCounts ? lineCountsAccessibleText(lineCounts) : null,
  ]
    .filter(Boolean)
    .join(": ");`,
  ],
  [
    `            {hasRepeatCount ? (
              <span
                data-work-repeat-count={props.repeatCount}
                className={cn(
                  "shrink-0 rounded-md px-1.5 text-xs font-medium tabular-nums",
                  showDestructiveRowStyle
                    ? "bg-destructive/10 text-destructive"
                    : "bg-muted text-secondary-label",
                )}
              >
                {\`×\${props.repeatCount}\`}
              </span>
            ) : null}
`,
    "",
  ],
  ['import "./TimelineWorkLog.css";\n', ""],
  ['import { workEntryCommandDisplayParts } from "../../timeline/messages-timeline/workEntryLabels";\n', ""],
  ["  WORK_LOG_GLYPH_CLASS,\n  WorkLogMidDot,\n", ""],
  ["  formatWorkLogDuration,\n  workEntryDurationMs,\n", ""],
  ["  deduplicatedGlyph?: boolean | undefined;\n", ""],
  [
    `  const commandParts =
    !isReasoning &&
    !questionHeading &&
    !screenPresentation?.title &&
    !computerUse?.summary &&
    displayLabel === undefined &&
    workEntry.projectedItem?.item.type !== "file_change"
      ? workEntryCommandDisplayParts(workEntry, workspaceRoot)
      : null;
  const commandDirectory = commandParts?.directory ?? null;
`,
    "",
  ],
  ["(commandParts?.text ?? workEntryDisplayLabel(workEntry, workspaceRoot))", "workEntryDisplayLabel(workEntry, workspaceRoot)"],
  ["  const rowDuration = screenMeta ? null : formatWorkLogDuration(workEntryDurationMs(workEntry));\n", ""],
  ["commandDirectory || auditLabel", "auditLabel"],
  [
    `
      (commandDirectory
        ? \`\${previewText} \${tr("timeline.workCommandDirectory", { directory: commandDirectory })}\`
        : previewText)`,
    " previewText",
  ],
  [
    `          ) : props.deduplicatedGlyph && !showWarningIndicator && !showDestructiveRowStyle ? (
            <WorkLogMidDot />
          ) : (
            <ToolActivityIconView
              icon={entryToolIcon}
              fallbackName={entryIconName}
              className={WORK_LOG_GLYPH_CLASS}
              muted
            />`,
    `          ) : (
            <ToolActivityIconView
              icon={entryToolIcon}
              fallbackName={entryIconName}
              className="block size-[0.71875rem] shrink-0 stroke-2"
              muted
            />`,
  ],
  [
    `            {commandDirectory ? (
              <span data-work-command-dir className="work-log-dir-suffix min-w-0 shrink truncate">
                {tr("timeline.workCommandDirectory", { directory: commandDirectory })}
              </span>
            ) : null}

`,
    "",
  ],
  [
    `      trailing={
        <span className="work-log-trailing">
          {rowDuration ? (
            <span data-work-duration className="work-log-duration">
              {rowDuration}
            </span>
          ) : null}
          {noticeMessage === null ? (
            <TimelineRowTimestamp
              createdAt={workEntry.createdAt}
              timestampFormat={timestampFormat}
              className="me-0"
            />
          ) : null}`,
    `      trailing={
        <>
          {noticeMessage === null ? (
            <TimelineRowTimestamp
              createdAt={workEntry.createdAt}
              timestampFormat={timestampFormat}
            />
          ) : null}`,
  ],
  [
    `          {canExpandProjectedItem ? (
            <span data-work-chevron className="work-log-chevron" aria-hidden>`,
    `          {canExpandProjectedItem ? (
            <span className="flex size-4 shrink-0 items-center justify-center" aria-hidden>`,
  ],
  [
    `        </span>
      }
    >
      <DisclosureFold`,
    `        </>
      }
    >
      <DisclosureFold`,
  ],
  // #6056 bounds long failure messages while preserving the full text on expansion.
  ['import { CardPreview } from "../../CardPreview.tsx";\n', ""],
  ["<CardPreview text={failureItem.failure.message} />", "{failureItem.failure.message}"],
  ["import { useWebT } from \"../../i18n/index\";\n", ""],
  ["  const decoration = use(ToolRowDecorationsContext).get(workEntry.projectedItem?.item.id ?? \"\");\n  const screenMeta = decoration?.screenRun;\n  const tr = useWebT();\n  const audit = decoration?.autoReview;\n  const auditLabel = audit ? tr(`timeline.autoReview.${audit}`) : null;\n", "  const screenMeta = use(ToolRowDecorationsContext).get(workEntry.projectedItem?.item.id ?? \"\")?.screenRun;\n"],
  ["auditLabel || answerPreview || lineCounts || toolSummary", "answerPreview || lineCounts || toolSummary"],
  ["    auditLabel,\n", ""],
  ["            {auditLabel ? (\n              <span data-auto-review={audit} className=\"shrink-0 rounded-md bg-muted px-1.5 text-xs font-medium text-secondary-label\">\n                {auditLabel}\n              </span>\n            ) : null}\n", ""],
  ['import { ToolRowDecorationsContext } from "../../timeline/toolRowDecorations";\n', ""],
  ['import { screenRunPresentation } from "../../timeline/screenCellRow";\n', ""],
  ['import { ScreenRunInlineSummary, ScreenRunRowIcon } from "./ScreenRunInline";\n', ""],
  ['import { ScreenCellThumbnails } from "./ScreenCellThumbnails";\n', ""],
  ['import { ViewedToolImages } from "./ViewedToolImages";\n', ""],
  ['import { SetupRefusalContext, SetupRefusalPrompt } from "../../worktree/setupRefusalContext";\n', ""],
  ['import { DisclosureFold } from "../../motion/index";\n', ""],
  ['  const resolveExpandedBody = () =>\n    !isReasoning', '  const expandedBody =\n    expanded && !isReasoning'],
  [
    `      <DisclosureFold open={expanded} resetKey={workEntry.id} instant={groupView !== null}>
        {() => {
          const detailBody = resolveExpandedBody();
          return (
            <>
              {computerUse && workEntry.projectedItem ? (
                // The inspector below shows the screenshots at full size with the rest of the output.
                <ComputerUseRunCard
                  run={computerUse}
                  status={computerUseRunStatus(workEntry.toolLifecycleStatus)}
                  projectedItem={workEntry.projectedItem}
                  environmentId={ctx.activeThreadEnvironmentId}
                />
              ) : null}
              {hasHistory && !computerUse && workEntry.projectedItem ? (
                <div className="ms-7 mt-1 mb-1.5">
                  <ComputerUseHistorySection
                    key={\`\${ctx.activeThreadEnvironmentId}:\${workEntry.projectedItem.sourceThreadId}\`}
                    environmentId={ctx.activeThreadEnvironmentId}
                    threadId={workEntry.projectedItem.sourceThreadId}
                  />
                </div>
              ) : null}
              {viewedImage && threadRef ? (
                <WorkLogDetails kind="media">
                  <ChatMarkdownAssetImage
                    environmentId={threadRef.environmentId}
                    resource={viewedImage.resource}
                    alt={viewedImage.alt}
                    srcFragment={viewedImage.srcFragment}
                    workspaceRoot={workspaceRoot}
                    maxHeightRem={16}
                    onImageExpand={expandImage}
                  />
                </WorkLogDetails>
              ) : null}
              {workEntry.questionAnswer ? (
                <QuestionAnswerHistory answer={workEntry.questionAnswer} />
              ) : null}
              {isReasoning ? <ReasoningTraceContent entries={[workEntry]} /> : null}
              {inlineDiffRunId !== null &&
              projectedFileChange !== null &&
              workEntry.projectedItem &&
              threadRef &&
              ctx.onOpenTurnDiff ? (
                <WorkLogDetails kind="panel">
                  <FileChangeInlineDiff
                    threadRef={threadRef}
                    projectedItem={workEntry.projectedItem}
                    runId={inlineDiffRunId}
                    workspaceRoot={workspaceRoot}
                    resolvedTheme={ctx.resolvedTheme}
                    onOpenTurnDiff={ctx.onOpenTurnDiff}
                  />
                </WorkLogDetails>
              ) : null}
              {!isReasoning &&
              !workEntry.questionAnswer &&
              inlineDiffRunId === null &&
              canExpandProjectedItem &&
              (detailBody ||
                plainOutputFetches ||
                (workEntry.projectedItem && plainOutput === undefined)) ? (
                <WorkLogDetails kind="panel">
                  {workEntry.projectedItem && plainOutput === undefined ? (
                    <V2ItemInspector
                      onInitialOutputReady={onInitialOutputReady}
                      projectedItem={workEntry.projectedItem}
                      environmentId={ctx.activeThreadEnvironmentId}
                      cwd={ctx.markdownCwd}
                      workspaceRoot={workspaceRoot}
                      onOpenThread={ctx.onOpenThread}
                      onOpenTurnDiff={ctx.onOpenTurnDiff}
                      onRollbackCheckpoint={ctx.onRollbackCheckpoint}
                      onImageExpand={expandImage}
                      hideFileChangeSummary
                      source={ctx.turnItemSource}
                    />
                  ) : (
                    <>
                      {detailBody ? (
                        <pre className={toolCallExpandedBodyClassName}>{detailBody}</pre>
                      ) : null}
                      {plainOutputFetches && workEntry.projectedItem ? (
                        <FetchedToolOutput
                          onInitialOutputReady={onInitialOutputReady}
                          projectedItem={workEntry.projectedItem}
                          environmentId={ctx.activeThreadEnvironmentId}
                          onImageExpand={expandImage}
                          source={ctx.turnItemSource}
                        />
                      ) : null}
                    </>
                  )}
                </WorkLogDetails>
              ) : null}
            </>
          );
        }}
      </DisclosureFold>`,
    `      {computerUse && workEntry.projectedItem && expanded ? (
        // The inspector below shows the screenshots at full size with the rest of the output.
        <ComputerUseRunCard
          run={computerUse}
          status={computerUseRunStatus(workEntry.toolLifecycleStatus)}
          projectedItem={workEntry.projectedItem}
          environmentId={ctx.activeThreadEnvironmentId}
        />
      ) : null}
      {expanded && hasHistory && !computerUse && workEntry.projectedItem ? (
        <div className="ms-7 mt-1 mb-1.5">
          <ComputerUseHistorySection
            key={\`\${ctx.activeThreadEnvironmentId}:\${workEntry.projectedItem.sourceThreadId}\`}
            environmentId={ctx.activeThreadEnvironmentId}
            threadId={workEntry.projectedItem.sourceThreadId}
          />
        </div>
      ) : null}
      {expanded && viewedImage && threadRef ? (
        <WorkLogDetails kind="media">
          <ChatMarkdownAssetImage
            environmentId={threadRef.environmentId}
            resource={viewedImage.resource}
            alt={viewedImage.alt}
            srcFragment={viewedImage.srcFragment}
            workspaceRoot={workspaceRoot}
            maxHeightRem={16}
            onImageExpand={expandImage}
          />
        </WorkLogDetails>
      ) : null}
      {expanded && workEntry.questionAnswer ? (
        <QuestionAnswerHistory answer={workEntry.questionAnswer} />
      ) : null}
      {expanded && isReasoning ? <ReasoningTraceContent entries={[workEntry]} /> : null}
      {expanded &&
      inlineDiffRunId !== null &&
      projectedFileChange !== null &&
      workEntry.projectedItem &&
      threadRef &&
      ctx.onOpenTurnDiff ? (
        <WorkLogDetails kind="panel">
          <FileChangeInlineDiff
            threadRef={threadRef}
            projectedItem={workEntry.projectedItem}
            runId={inlineDiffRunId}
            workspaceRoot={workspaceRoot}
            resolvedTheme={ctx.resolvedTheme}
            onOpenTurnDiff={ctx.onOpenTurnDiff}
          />
        </WorkLogDetails>
      ) : null}
      {expanded &&
      !isReasoning &&
      !workEntry.questionAnswer &&
      inlineDiffRunId === null &&
      canExpandProjectedItem &&
      (expandedBody ||
        plainOutputFetches ||
        (workEntry.projectedItem && plainOutput === undefined)) ? (
        <WorkLogDetails kind="panel">
          {workEntry.projectedItem && plainOutput === undefined ? (
            <V2ItemInspector
              onInitialOutputReady={onInitialOutputReady}
              projectedItem={workEntry.projectedItem}
              environmentId={ctx.activeThreadEnvironmentId}
              cwd={ctx.markdownCwd}
              workspaceRoot={workspaceRoot}
              onOpenThread={ctx.onOpenThread}
              onOpenTurnDiff={ctx.onOpenTurnDiff}
              onRollbackCheckpoint={ctx.onRollbackCheckpoint}
              onImageExpand={expandImage}
              hideFileChangeSummary
              source={ctx.turnItemSource}
            />
          ) : (
            <>
              {expandedBody ? (
                <pre className={toolCallExpandedBodyClassName}>{expandedBody}</pre>
              ) : null}
              {plainOutputFetches && workEntry.projectedItem ? (
                <FetchedToolOutput
                  onInitialOutputReady={onInitialOutputReady}
                  projectedItem={workEntry.projectedItem}
                  environmentId={ctx.activeThreadEnvironmentId}
                  onImageExpand={expandImage}
                  source={ctx.turnItemSource}
                />
              ) : null}
            </>
          )}
        </WorkLogDetails>
      ) : null}`,
  ],
  ['  const setupRefusal = use(SetupRefusalContext);\n', ""],
  ['    const approval = retryRunId !== null && setupRefusal?.runId === retryRunId ? setupRefusal : null;\n', ""],
  ['        {approval ? <SetupRefusalPrompt key={`${approval.runId}:${approval.refusal.digest}`} actions={approval} /> : null}\n', ""],
  ['retryRunId !== null && !approval && onRetryWorkspacePreparation', 'retryRunId !== null && onRetryWorkspacePreparation'],
  ["  const screenMeta = use(ToolRowDecorationsContext).get(workEntry.projectedItem?.item.id ?? \"\")?.screenRun;\n", ""],
  ["  const screenPresentation = screenMeta ? screenRunPresentation(screenMeta) : undefined;\n", ""],
  ["(screenPresentation?.title ?? computerUse?.summary ??", "(computerUse?.summary ??"],
  ["  const toolSummary = screenPresentation?.summary || workEntryToolSummary(workEntry.structuredPayload) || null;", "  const toolSummary = workEntryToolSummary(workEntry.structuredPayload) ?? null;"],
  ["    Boolean(screenMeta?.calls?.length || screenMeta?.steps?.length || screenMeta?.errorCode) || hasHistory ||", "    hasHistory ||"],
  [
    `          {screenMeta && !showWarningIndicator && !showDestructiveRowStyle ? (
            <ScreenRunRowIcon screenRun={screenMeta} />
          ) : (
            <ToolActivityIconView
              icon={entryToolIcon}
              fallbackName={entryIconName}
              className="block size-[0.71875rem] shrink-0 stroke-2"
              muted
            />
          )}`,
    `          <ToolActivityIconView
            icon={entryToolIcon}
            fallbackName={entryIconName}
            className="block size-[0.71875rem] shrink-0 stroke-2"
            muted
          />`,
  ],
  [
    `            {screenMeta ? (
              <ScreenRunInlineSummary
                screenRun={screenMeta}
                outcome={screenPresentation?.outcome}
                fallbackTitle={previewText}
              />
            ) : (
              <>
`,
    "",
  ],
  [
    `              </>
            )}
`,
    "",
  ],
  ["      <ScreenCellThumbnails itemId={workEntry.projectedItem?.item.id} expanded={expanded} />\n", "      <ScreenCellThumbnails itemId={workEntry.projectedItem?.item.id} />\n"],
  ["      <ScreenCellThumbnails itemId={workEntry.projectedItem?.item.id} />\n", ""],
  ["      <ViewedToolImages toolImages={row.toolImages} />\n", ""],
  ['import { SessionClearedDivider } from "../../timeline/SessionClearedDivider";\n', ""],
  ['  if (workEntry.id.startsWith("session_cleared:")) return <SessionClearedDivider entryId={workEntry.id} />;\n\n', ""],
  // #5525: the row toggle ignores the Enter that confirms an IME composition.
  ['import { isImeComposingEvent } from "~/ui-state/ime";\n', ""],
  ["e.target === e.currentTarget && !isImeComposingEvent(e) && (e.key", "e.target === e.currentTarget && (e.key"],
  // #6153: route Side Chat reasoning file links to the parent thread's mounted right panel.
  ["          panelThreadRef={ctx.panelThreadRef ?? undefined}\n", ""],
];

// Stage 3 PR-4 renamed the lifted packages' specifiers @goat/<pkg> -> @goat2/<pkg> (packages/v1 moved to packages/),
// Stage 3 PR-6 named the web's alias answers by path when it flattened the lift, and Part 13 P13-2 imports the scoped-ref
// helpers from @goat2/client, as P13-M1-A does the tool presentation. The modules the web alone used left
// @goat2/shared (devlog 2026-12-27-web-v1-debt-shared-modules); map them back before
// comparing with the GOAT 1 bytes.
const undoPackageRename = (source: string) =>
  source
    .replaceAll('"@goat2/client/scoped-refs"', '"@goat2/client-runtime/environment"')
    .replaceAll('"@goat2/client/runtime/work-log/toolPresentation"', '"@goat2/client-runtime/work-log/tool-presentation"')
    .replaceAll('"@goat2/client/runtime/shared/toolActivity"', '"@goat2/shared/toolActivity"')
    .replaceAll('"~/npm-shims/tanstack-react-router.tsx"', '"@tanstack/react-router"')
    .replace(/(["'])@goat2\/(contracts|shared|client-runtime|pen-protocol)(?=["'/])/g, "$1@goat/$2");

function assertV1AfterAdaptations(source: string) {
  for (const [adapted, original] of ADAPTATIONS) {
    expect(source.split(adapted).length - 1, JSON.stringify(adapted)).toBe(1);
    source = source.replace(adapted, () => original);
  }
  expect(createHash("sha256").update(undoPackageRename(source)).digest("hex")).toBe(V1);
}

describe("v1 TimelineWorkEntryRow: recorded adaptations", () => {
  const source = withClientRuntimeImports("TimelineWorkEntryRow.tsx", withEnglishInCode("TimelineWorkEntryRow.tsx", readFileSync(fileURLToPath(new URL("../components/chat/TimelineWorkEntryRow.tsx", import.meta.url)), "utf8")));

  it("is v1's byte for byte without the adaptations", () => {
    assertV1AfterAdaptations(source);
  });

  it("rejects unrelated changes and changes to an approved adaptation", () => {
    const unrelated = 'const stopRowToggle = (e: { stopPropagation: () => void }) => e.stopPropagation();';
    expect(source.split(unrelated)).toHaveLength(2);
    expect(() => assertV1AfterAdaptations(source.replace(unrelated, `${unrelated} `))).toThrow();
    const refusal = 'actions={approval}';
    expect(source.split(refusal)).toHaveLength(2);
    expect(() => assertV1AfterAdaptations(source.replace(refusal, 'actions={null}'))).toThrow();
  });
});
