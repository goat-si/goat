import { extractMediaGenCardData, isMediaGenToolName } from "@goat2/client";
import { turnItemOutputImages } from "@goat2/client/runtime/work-log/itemDetail";
import { workEntriesViewedImagePaths } from "@goat2/client/runtime/work-log/presentation";
import type { WorkLogEntry } from "../../session-logic";
import type { InlineToolOutputImageRef, MessagesTimelineRow } from "./types";
import { webT } from "../../i18n/index.ts";

export function workGroupId(timelineEntryId: string): string {
  return `work-group:${timelineEntryId}`;
}

export function expandedWorkGroupRow(
  groupId: string,
  createdAt: string,
  groupedEntries: WorkLogEntry[],
): Extract<MessagesTimelineRow, { kind: "work" }> {
  return {
    kind: "work",
    id: `${groupId}:details`,
    createdAt,
    groupedEntries,
    isExpandedToolGroup: true,
  };
}

function isGeneratedImageTool(toolName: string): boolean {
  const normalized = toolName.trim().toLowerCase();
  return (
    isMediaGenToolName(normalized) ||
    normalized === "image_gen.imagegen" ||
    normalized === "imagegen" ||
    normalized === "generate_image" ||
    normalized === "generateimage" ||
    normalized === "image_generator" ||
    normalized === "image-generator"
  );
}

function isInlinePromotedImageTool(toolName: string): boolean {
  const normalized = toolName.trim().toLowerCase();
  return (
    isGeneratedImageTool(normalized) ||
    normalized === "view_image" ||
    normalized === "tools.view_image"
  );
}

export function workEntriesInlineToolImages(
  groupedEntries: ReadonlyArray<WorkLogEntry>,
  viewedPaths: ReadonlySet<string>,
  options: { readonly generatedOnly?: boolean } = {},
): ReadonlyArray<InlineToolOutputImageRef> {
  const refs: InlineToolOutputImageRef[] = [];
  for (const entry of groupedEntries) {
    const projected = entry.projectedItem;
    const item = projected?.item;
    if (!projected || !item || item.type !== "dynamic_tool") {
      continue;
    }
    const toolName = item.toolName;
    if (!toolName) continue;
    const mediaGen = extractMediaGenCardData({
      toolName,
      status: item.status,
      toolSummary: item.title,
      input: item.input,
      output: item.output,
      outputMeta: "outputMeta" in item ? item.outputMeta : undefined,
    });
    const isMediaGen = mediaGen !== null;
    if (!isMediaGen && item.status !== "completed") {
      continue;
    }
    const matches = options.generatedOnly
      ? isMediaGen || isGeneratedImageTool(toolName)
      : isMediaGen || isInlinePromotedImageTool(toolName);
    if (!matches) continue;
    // Avoid duplicating a plain viewed image already promoted via viewedImagePath.
    if (!isMediaGen && entry.viewedImagePath && viewedPaths.has(entry.viewedImagePath)) continue;
    const label =
      item.title?.trim() ||
      (mediaGen?.kind === "video"
        ? webT("chat.generatedVideo")
        : toolName.includes("view")
          ? webT("chat.viewedImage")
          : webT("chat.generatedImage"));
    const inlineImages = item.status === "completed" ? turnItemOutputImages(item) : [];
    if (inlineImages.length > 0) {
      for (const img of inlineImages) {
        refs.push({
          threadId: projected.sourceThreadId,
          itemId: projected.sourceItemId,
          index: img.index,
          label,
          ...(mediaGen ? { mediaGen } : {}),
        });
      }
    } else if (isMediaGen || item.outputOmitted === true) {
      refs.push({
        threadId: projected.sourceThreadId,
        itemId: projected.sourceItemId,
        index: 0,
        label,
        ...(mediaGen ? { mediaGen } : {}),
      });
    }
  }
  return refs;
}

export function viewedImagesRows(
  groupId: string,
  createdAt: string,
  groupedEntries: ReadonlyArray<WorkLogEntry>,
): Array<Extract<MessagesTimelineRow, { kind: "viewed-images" }>> {
  const paths = workEntriesViewedImagePaths(groupedEntries);
  const toolImages = workEntriesInlineToolImages(groupedEntries, new Set(paths));
  return paths.length === 0 && toolImages.length === 0
    ? []
    : [
        {
          kind: "viewed-images",
          id: `${groupId}:viewed-images`,
          createdAt,
          paths,
          ...(toolImages.length > 0 ? { toolImages } : {}),
        },
      ];
}
