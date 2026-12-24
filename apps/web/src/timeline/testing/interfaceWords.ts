// The interface words lane W moved to the catalogs in five chat files that tests pin to GOAT 1's bytes (devlog
// 2026-12-24-interface-words): each place as it is now, and as it was with the English text in the code. The pin tests map
// them back before their own adaptations, so any other change to these files still fails them.
const INTERFACE_WORDS: Readonly<Record<string, ReadonlyArray<readonly [now: string, before: string]>>> = {
  "TimelineMinimap.tsx": [
    ["import \"../../i18n/groups/threadView.ts\";\nimport { useWebT } from \"../../i18n/index.ts\";\n", ""],
    ["}) {\n  const t = useWebT();\n  const [activeIndex, setActiveIndex] = useState<number | null>(null);\n", "}) {\n  const [activeIndex, setActiveIndex] = useState<number | null>(null);\n"],
    ["            aria-label={t(\"threadView.jumpTo\", { text: activeItem?.userText ?? t(\"threadView.userMessage\") })}\n", "            aria-label={`Jump to message: ${activeItem?.userText ?? \"User message\"}`}\n"],
    ["                    {activeItem.userText ?? t(\"threadView.userMessage\")}\n", "                    {activeItem.userText ?? \"User message\"}\n"],
    ["}) {\n  const t = useWebT();\n  const previous = direction === \"previous\";\n  const label = previous ? t(\"threadView.previousTurn\") : t(\"threadView.nextTurn\");\n", "}) {\n  const previous = direction === \"previous\";\n  const label = previous ? \"Previous turn\" : \"Next turn\";\n"],
  ],
  "MessagesTimeline.tsx": [
    ["import { useWebLocale, useWebT } from \"~/timeline/webI18n\";\n", "import { useWebLocale } from \"~/timeline/webI18n\";\n"],
    ["import \"../../i18n/groups/threadView.ts\";\n", ""],
    ["}: MessagesTimelineProps) {\n  const t = useWebT();\n", "}: MessagesTimelineProps) {\n"],
    ["            label={t(\"threadView.subagentOf\")}\n", "            label=\"Subagent of\"\n"],
    ["            actionLabel={t(\"timeline.openParentThread\")}\n", "            actionLabel=\"Open parent thread\"\n"],
    ["          <p className=\"text-sm text-muted-foreground\">{t(\"threadView.emptyThread\")}</p>\n", "          <p className=\"text-sm text-muted-foreground\">Send a message to start the conversation.</p>\n"],
    ["function AttemptFoldTimelineRow({ row }: { row: Extract<TimelineRow, { kind: \"attempt-fold\" }> }) {\n  const t = useWebT();\n", "function AttemptFoldTimelineRow({ row }: { row: Extract<TimelineRow, { kind: \"attempt-fold\" }> }) {\n"],
    ["          {t(\"threadView.supersededAttempt\")}\n", "          {row.label}\n"],
    ["        <span className=\"text-2xs text-muted-foreground\">{t(\"threadView.cutOffBySteer\")}</span>\n", "        <span className=\"text-2xs text-muted-foreground\">Cut off by a steer</span>\n"],
  ],
  "TimelineWorkEntryRow.tsx": [
    ["formatWorkLogDuration(workEntryDurationMs(workEntry), locale);\n", "formatWorkLogDuration(workEntryDurationMs(workEntry));\n"],
    ["import { useWebLocale, useWebT, type WebLocale } from \"../../i18n/index\";\nimport { localizeWorkLabel } from \"../../i18n/workLabels.ts\";\nimport { computerUseSummaryLabel } from \"../../timeline/computerUseText.ts\";\n", "import { useWebT } from \"../../i18n/index\";\n"],
    ["  thoughtPreviewPluginsFor,\n", "  THINKING_PREVIEW_PLUGINS,\n  THOUGHT_PREVIEW_PLUGINS,\n"],
    ["import \"../../i18n/groups/threadView.ts\";\n", ""],
    ["/** label is the shared English label: threadReadLabelPrefix reads it before it is translated. */\nexport function threadReadLabel(\n  label: string,\n  target: ReturnType<typeof useThreadReadTarget>,\n  locale: WebLocale,\n) {\n  const english = target && threadReadLabelPrefix(label);\n  if (!english) return null;\n  const prefix = localizeWorkLabel(english, locale);\n  return { ...target, prefix, text: `${prefix} “${target.title}”` };\n", "export function threadReadLabel(label: string, target: ReturnType<typeof useThreadReadTarget>) {\n  const prefix = target && threadReadLabelPrefix(label);\n  return prefix ? { ...target, prefix, text: `${prefix} “${target.title}”` } : null;\n"],
    ["  const locale = useWebLocale();\n", ""],
    ["  const screenPresentation = screenMeta ? screenRunPresentation(screenMeta, locale) : undefined;\n", "  const screenPresentation = screenMeta ? screenRunPresentation(screenMeta) : undefined;\n"],
    ["      ? resetTime\n        ? tr(\"threadView.usageLimitRetry\", { time: resetTime })\n        : tr(\"threadView.usageLimit\")\n      : localizeWorkLabel(workEntry.label, locale);\n", "      ? `Usage limit reached.${resetTime ? ` Retry after ${resetTime}.` : \"\"}`\n      : workEntry.label;\n"],
    ["            <CardPreview text={localizeWorkLabel(failureItem.failure.message, locale)} />\n", "            <CardPreview text={failureItem.failure.message} />\n"],
    ["              {tr(\"threadPr.showLog\")}\n", "              Show log\n"],
    ["              {tr(\"status.action.retry\")}\n", "              Retry\n"],
    ["  const sharedLabel =\n    displayLabel ??\n    // Like Codex: verb and file name; the tooltip keeps every full path.\n    (workEntry.projectedItem?.item.type === \"file_change\"\n      ? fileChangeRowLabel(workEntry.projectedItem.item)\n      : workEntryDisplayLabel(workEntry, workspaceRoot));\n", ""],
    ["        ? tr(\"botHome.liveThinking\")\n        : tr(\"ux.runtime.summary.thought.one\")\n", "        ? \"Thinking\"\n        : \"Thought\"\n"],
    ["        (screenPresentation?.title ??\n          (computerUse?.summary ? computerUseSummaryLabel(computerUse, locale) : null) ??\n          commandParts?.text ??\n          localizeWorkLabel(sharedLabel, locale));\n", "        (screenPresentation?.title ?? computerUse?.summary ??\n          displayLabel ??\n          // Like Codex: verb and file name; the tooltip keeps every full path.\n          (workEntry.projectedItem?.item.type === \"file_change\"\n            ? fileChangeRowLabel(workEntry.projectedItem.item)\n            : (commandParts?.text ?? workEntryDisplayLabel(workEntry, workspaceRoot))));\n"],
    ["  const threadLabel = isReasoning ? null : threadReadLabel(sharedLabel, threadTarget, locale);\n", "  const threadLabel = isReasoning ? null : threadReadLabel(previewText, threadTarget);\n"],
    ["    ? tr(\"threadView.toolCallFailedAfter\", { label: accessiblePreview })\n", "    ? `${accessiblePreview}, tool call failed`\n"],
    ["                ? tr(\"threadView.toolCallFailed\")\n                : tr(\"threadView.toolCallFailedIn\", { app: computerUseApp })\n", "                ? \"Tool call failed\"\n                : `${computerUseApp}: tool call failed`\n"],
    ["                        ? thoughtPreviewPluginsFor(tr(\"botHome.liveThinking\"))\n                        : thoughtPreviewPluginsFor(tr(\"ux.runtime.summary.thought.one\"))\n", "                        ? THINKING_PREVIEW_PLUGINS\n                        : THOUGHT_PREVIEW_PLUGINS\n"],
    ["              aria-label={tr(\"chat.openNamed\", { title: createdThread.title ?? tr(\"threadView.createdThread\") })}\n", "              aria-label={`Open ${createdThread.title ?? \"created thread\"}`}\n"],
    ["              {tr(\"chat.openChat\")}\n", "              Open chat\n"],
    ["              aria-label={tr(\"threadView.openSubagentThread\")}\n", "              aria-label=\"Open subagent thread\"\n"],
    ["              {tr(\"threadView.openSubagent\")}\n", "              Open subagent\n"],
    ["              {tr(\"changedFiles.openDiff\")}\n", "              Open diff\n"],
  ],
  "CommandOutputPanel.tsx": [
    ["import \"../../i18n/groups/threadView.ts\";\n", ""],
    ["    if (data === null) return <div className=\"text-muted-foreground italic\">{t(\"threadView.loadingOutput\")}</div>;\n    return data.running ? null : <div className=\"text-muted-foreground italic\">{t(\"chat.noOutput\")}</div>;\n", "    if (data === null) return <div className=\"text-muted-foreground italic\">Loading output…</div>;\n    return data.running ? null : <div className=\"text-muted-foreground italic\">No output.</div>;\n"],
    ["    <CopyRegion text={text} label={t(\"threadView.copyOutput\")}>\n", "    <CopyRegion text={text} label=\"Copy output\">\n"],
    ["          <div className=\"text-muted-foreground italic\">{t(\"threadView.earlierOutput\")}</div>\n", "          <div className=\"text-muted-foreground italic\">Earlier output not shown</div>\n"],
  ],
  "V2ItemInspector.tsx": [
    ["import { useWebLocale, useWebT } from \"../../i18n/index\";\nimport { localizeWorkLabel } from \"../../i18n/workLabels.ts\";\n", "import { useWebT } from \"../../i18n/index\";\n"],
    ["import \"../../i18n/groups/threadView.ts\";\n", ""],
    [") {\n  const t = useWebT();\n  const wireItem = projectedItem.item;\n", ") {\n  const wireItem = projectedItem.item;\n"],
    ["            ? t(\"threadView.outputGone\")\n", "            ? \"Output is no longer available.\"\n"],
    ["function ToolOutputImages(props: ToolOutputState) {\n  const t = useWebT();\n", "function ToolOutputImages(props: ToolOutputState) {\n"],
    ["      alt={t(\"threadView.toolImage\")}\n", "      alt=\"Tool output image\"\n"],
    ["    props.compact ? (\n      <CopyRegion text={props.output} label={t(\"threadView.copyOutput\")}>\n", "    props.compact ? (\n      <CopyRegion text={props.output} label=\"Copy output\">\n"],
    ["      // Only the tail renders, so the whole output stays reachable through Copy.\n      <CopyRegion text={props.output} label={t(\"threadView.copyOutput\")}>\n", "      // Only the tail renders, so the whole output stays reachable through Copy.\n      <CopyRegion text={props.output} label=\"Copy output\">\n"],
    ["    <div className=\"text-muted-foreground italic\">{t(\"threadView.loadingOutput\")}</div>\n", "    <div className=\"text-muted-foreground italic\">Loading output…</div>\n"],
    ["    <div className=\"text-muted-foreground italic\">{t(\"chat.noOutput\")}</div>\n", "    <div className=\"text-muted-foreground italic\">No output.</div>\n"],
    [") {\n  const t = useWebT();\n  const call = toolCallLines({ command: props.command, args: props.args });\n", ") {\n  const call = toolCallLines({ command: props.command, args: props.args });\n"],
    ["      title={command !== null ? t(\"threadView.shell\") : (props.title ?? t(\"threadView.tool\"))}\n      footer={failedExit ? t(\"threadView.exitCode\", { code: props.exitCode }) : null}\n", "      title={command !== null ? \"Shell\" : (props.title ?? \"Tool\")}\n      footer={failedExit ? `Exit code ${props.exitCode}` : null}\n"],
    ["          <CopyRegion text={commandDisplayText(command)} label={t(\"threadView.copyCommand\")}>\n", "          <CopyRegion text={commandDisplayText(command)} label=\"Copy command\">\n"],
    ["          <CopyRegion text={inputText} label={t(\"threadView.copyInput\")}>\n", "          <CopyRegion text={inputText} label=\"Copy input\">\n"],
    ["}) {\n  const t = useWebT();\n  const diffTarget = fileChangeDiffTarget(projectedItem);\n", "}) {\n  const diffTarget = fileChangeDiffTarget(projectedItem);\n"],
    ["            {changes.length > 1 ? t(\"threadView.filesTotal\", { count: changes.length }) : path}\n", "            {changes.length > 1 ? `${changes.length} files total` : path}\n"],
    ["              {t(\"changedFiles.openDiff\")}\n", "              Open diff\n"],
    ["  const t = useWebT();\n  const locale = useWebLocale();\n", ""],
    ["                    {result.title ?? result.url ?? t(\"threadView.searchResult\")}\n", "                    {result.title ?? result.url ?? \"Search result\"}\n"],
    ["          title={localizeWorkLabel(\n", "          title={\n"],
    ["              (item.title?.trim() || item.toolName || t(\"threadView.tool\")),\n            locale,\n          )}\n", "            (item.title?.trim() || item.toolName || \"Tool\")\n          }\n"],
    ["      {item.type === \"error\" ? <StructuredValue value={localizeWorkLabel(item.failure.message, locale)} /> : null}\n", "      {item.type === \"error\" ? <StructuredValue value={item.failure.message} /> : null}\n"],
    ["            {t(\"threadView.checkpointFiles\", {\n              status: support.checkpoint?.status ?? item.status,\n              count: (item.filesTotal?.count ?? item.files.length).toLocaleString(locale),\n            })}\n", "            {support.checkpoint?.status ?? item.status} ·{\" \"}\n            {(item.filesTotal?.count ?? item.files.length).toLocaleString()} files\n"],
    ["          {t(\"fork.open\")}\n", "          Open fork\n"],
    ["          {t(\"threadView.openSubagentThread\")}\n", "          Open subagent thread\n"],
    ["              {t(\"threadView.transfer\", {\n                type: support.contextTransfer.type.replaceAll(\"_\", \" \"),\n                status: support.contextTransfer.status,\n              })}\n", "              Transfer {support.contextTransfer.type.replaceAll(\"_\", \" \")} ·{\" \"}\n              {support.contextTransfer.status}\n"],
  ],
};

/** The source of components/chat/<file> with its English texts back in the code; throws when one of these places changed again. */
export function withEnglishInCode(file: string, source: string): string {
  for (const [now, before] of INTERFACE_WORDS[file] ?? []) {
    if (source.split(now).length !== 2) throw new Error(file + ": expected this text once: " + now.trim());
    source = source.replace(now, () => before);
  }
  return source;
}
