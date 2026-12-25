// The import lines wave B changed in the four chat files that tests pin to GOAT 1's bytes (devlog
// 2026-12-23-client-runtime-wave-b-delete): each line as it is now, and as it was while the web read the lifted client
// runtime package. The pin tests map them back before comparing hashes.
const CHANGED_IMPORTS: Readonly<Record<string, ReadonlyArray<readonly [now: string, before: string]>>> = {
  "CommandOutputPanel.tsx": [
    ["import type { CommandOutputView } from \"../../timeline/commandOutput\";\n", "import type { CommandOutputView } from \"@goat2/client-runtime/state/command-output\";\n"],
  ],
  "V2ItemInspector.tsx": [
    // #7115: the diff target moved to fileChangeDiffTarget.ts, so a collapsed row does not load the inspector.
    ["import { fileChangeDiffTarget } from \"../../timeline/fileChangeDiffTarget\";\n", ""],
    ["import type { OpenTurnDiff } from \"../../diffPanelStore\";", "import type { DiffPanelSourceItem, OpenTurnDiff } from \"../../diffPanelStore\";"],
    ["  OrchestrationV2TurnItem,\n", "  OrchestrationV2TurnItem,\n  RunId,\n"],
    ["function SyntaxTokens(", "/**\n * The diff a file-change summary opens: the whole run for multi-file edits, else that file. An\n * edit whose patch the server holds names itself too, so the panel shows that edit's own patch.\n */\nexport function fileChangeDiffTarget(projectedItem: OrchestrationV2ProjectedTurnItem): {\n  readonly runId: RunId;\n  readonly filePath: string | undefined;\n  readonly sourceItem: DiffPanelSourceItem | undefined;\n} | null {\n  const item = projectedItem.item;\n  if (item.type !== \"file_change\" || item.runId === null) return null;\n  return {\n    runId: item.runId,\n    filePath: item.changes !== undefined && item.changes.length > 1 ? undefined : item.fileName,\n    sourceItem:\n      item.patchOmitted === true\n        ? {\n            threadId: projectedItem.sourceThreadId,\n            itemId: projectedItem.sourceItemId,\n            revision: turnItemDetailRevision(item),\n          }\n        : undefined,\n  };\n}\n\nfunction SyntaxTokens("],
    ["} from \"@goat2/client/runtime/work-log/itemDetail\";\nimport { commandDisplayText } from \"@goat2/client/work-log\";\nimport { computerUseDisplayInput } from \"@goat2/client/runtime/work-log/computerUse\";\nimport { formatDiffCount } from \"@goat2/client/diff-count\";\n", "} from \"@goat2/client-runtime/work-log/item-detail\";\nimport { commandDisplayText } from \"@goat2/client-runtime/work-log/command-label\";\nimport { computerUseDisplayInput } from \"@goat2/client-runtime/work-log/computer-use\";\nimport { formatDiffCount } from \"@goat2/client-runtime/diff-count\";\n"],
  ],
  "MessagesTimeline.tsx": [
    ["import { parseScopedThreadKey } from \"@goat2/client/runtime/environment/scoped\";\nimport { resolveWorkGroupScrollAnchor } from \"@goat2/client/work-log\";\n", "import { parseScopedThreadKey } from \"@goat2/client-runtime/environment/scoped\";\nimport { resolveWorkGroupScrollAnchor } from \"@goat2/client-runtime/work-log/scroll-anchor\";\n"],
    ["import type { CloudRunCard as CloudRunCardModel } from \"@goat2/client/runtime/state/cloudTask\";\n", "import type { CloudRunCard as CloudRunCardModel } from \"@goat2/client-runtime/state/cloud-task\";\n"],
  ],
  "TimelineWorkEntryRow.tsx": [
    // #7115: an expanded row's body is a deferred chunk (deferredTimelineParts.tsx).
    ["import { FetchedToolOutput, FileChangeInlineDiff, V2ItemInspector, fileChangeDiffTarget } from \"../../timeline/deferredTimelineParts\";", "import { FetchedToolOutput, V2ItemInspector, fileChangeDiffTarget } from \"./V2ItemInspector\";\nimport { FileChangeInlineDiff } from \"./FileChangeInlineDiff\";"],
    ["} from \"~/timeline/workLogUserInput.ts\";\n", "} from \"@goat2/client-runtime/work-log/user-input\";\n"],
    ["import { notificationChildThreadId } from \"@goat2/client/runtime/state/threadExecution\";\n", "import { notificationChildThreadId } from \"@goat2/client-runtime/state/thread-execution\";\n"],
    ["} from \"@goat2/client/runtime/work-log/presentation\";\n", "} from \"@goat2/client-runtime/work-log/presentation\";\n"],
    ["} from \"@goat2/client/runtime/work-log/itemDetail\";\n", "} from \"@goat2/client-runtime/work-log/item-detail\";\n"],
    ["  computerUseObservedApp,\n", "  computerUseObservedApp,\n  computerUseRun,\n"],
    ["} from \"@goat2/client/work-log\";\nimport { computerUseRun, hasComputerUseHistory } from \"@goat2/client/runtime/work-log/computerUse\";\n", "  hasComputerUseHistory,\n} from \"@goat2/client-runtime/work-log/computer-use\";\n"],
    ["import { fileChangeTargetPaths } from \"@goat2/client/work-log\";\n", "import { fileChangeTargetPaths } from \"@goat2/client-runtime/work-log/file-change-diff\";\n"],
    ["import { fileChangeLineCounts } from \"@goat2/client/line-counts\";\n", "import { fileChangeLineCounts } from \"@goat2/client-runtime/work-log/line-counts\";\n"],
    ["import type { WorkLogLineCounts } from \"@goat2/client/line-counts\";\n", "import type { WorkLogLineCounts } from \"@goat2/client-runtime/work-log/line-counts\";\n"],
  ],
};

/** The source of components/chat/<file> with the import lines it had before; throws when one of them changed again. */
export function withClientRuntimeImports(file: string, source: string): string {
  for (const [now, before] of CHANGED_IMPORTS[file] ?? []) {
    if (source.split(now).length !== 2) throw new Error(file + ": expected this import once: " + now.trim());
    source = source.replace(now, () => before);
  }
  return source;
}
