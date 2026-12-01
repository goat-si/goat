// GOAT 2 seam (P3-S thumbnails, web half): a finished screen cell's thumbnails on its goat_screen_run tool row, as
// v1 showed a cell's images on that call's row (apps/server/src/cua/ComputerUseCallApps.ts present() + screenRow,
// which tie the row to its cell @916b5ccc1b2). The host keeps up to 4 engine-redacted screenshots per completed cell
// as thread attachments and lists them on the cell's screen_cell item (decision 2026-11-30); this matches each such
// item to the screen-run call that contains it in time, within the same run, and loads the images with
// create_asset_url by attachmentId, as user-message attachments load. Failed, stopped and timed-out cells carry none.
import { createContext, use } from "react";
import { isKnownTurnItem, type ScreenCellImageRef } from "@goat2/contracts-rs";
import type { LogLine } from "../../../../host/wire.ts";
import type { AssetResource } from "@goat/contracts";
import { useAssetUrls } from "../../assets/assetUrls.ts";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { sanitizeMediaUrl } from "./assetUrl.ts";

/** Most thumbnails one row shows (goat2-contracts SCREEN_CELL_MAX_IMAGES). */
export const SCREEN_CELL_MAX_IMAGES = 4;

// The GOAT MCP prefixes v1 accepts for the screen-run tool (ComputerUseCallApps.ts SCREEN_RUN_TOOL).
const SCREEN_RUN_TOOL = /^(?:(?:mcp[-_]{1,2})?goat(?:__|[-_.:/ ]|\s*·\s*)|goat-\S+_)?goat_screen_run$/iu;

const time = (at: string | null | undefined, fallback: number) => {
  const parsed = at == null ? Number.NaN : Date.parse(at);
  return Number.isNaN(parsed) ? fallback : parsed;
};

/** Tool row id -> the thumbnails of the completed cell it ran, from the thread's log lines. */
export function screenCellImagesByToolItem(lines: ReadonlyArray<LogLine>): ReadonlyMap<string, ReadonlyArray<ScreenCellImageRef>> {
  const calls: { id: string; runId: string | null; start: number; end: number }[] = [];
  const cells: { runId: string | null; start: number; end: number; images: ReadonlyArray<ScreenCellImageRef> }[] = [];
  for (const line of lines) {
    if (line.type !== "item.completed" || !isKnownTurnItem(line.item)) continue;
    const item = line.item;
    const runId = item.runId ?? line.runId ?? null;
    if (item.type === "dynamic_tool" && item.toolName != null && SCREEN_RUN_TOOL.test(item.toolName)) {
      calls.push({ id: item.id, runId, start: time(item.startedAt, -Infinity), end: time(item.completedAt ?? item.updatedAt, Infinity) });
    } else if (item.type === "screen_cell" && item.cellStatus === "completed" && item.images.length > 0) {
      const end = time(item.completedAt ?? item.updatedAt, Number.NaN);
      if (Number.isNaN(end)) continue;
      cells.push({ runId, start: time(item.startedAt, end), end, images: item.images.slice(0, SCREEN_CELL_MAX_IMAGES) });
    }
  }
  const out = new Map<string, ReadonlyArray<ScreenCellImageRef>>();
  for (const cell of cells) {
    let best: (typeof calls)[number] | undefined;
    for (const call of calls) {
      // One goat_screen_run call runs exactly one cell (v1 too), so a call that already has its cell is skipped.
      if (call.runId !== cell.runId || out.has(call.id) || call.start > cell.start || call.end < cell.end) continue;
      if (best === undefined || call.start > best.start) best = call;
    }
    if (best !== undefined) out.set(best.id, cell.images);
  }
  return out;
}

const NONE: ReadonlyMap<string, ReadonlyArray<ScreenCellImageRef>> = new Map();
export const ScreenCellImagesContext = createContext<ReadonlyMap<string, ReadonlyArray<ScreenCellImageRef>>>(NONE);

/** The thumbnails under a goat_screen_run row; nothing for any other row. */
export function ScreenCellThumbnails({ itemId }: { itemId: string | undefined }) {
  const images = use(ScreenCellImagesContext).get(itemId ?? "") ?? [];
  const resources: AssetResource[] = images.map((image, index) => ({
    _tag: "attachment",
    attachmentId: image.attachmentId,
    fileName: `screen-${index + 1}.${image.mimeType === "image/png" ? "png" : "jpg"}`,
    mimeType: image.mimeType,
  }) as AssetResource);
  const urls = useAssetUrls(GOAT2_ENVIRONMENT_ID, resources);
  if (images.length === 0) return null;
  return (
    <div className="flex flex-wrap items-start gap-2 px-0.5 pt-1" data-screen-cell-thumbnails>
      {images.map((image, index) => {
        const src = sanitizeMediaUrl(urls[index] ?? null);
        return src ? (
          <img
            key={image.attachmentId}
            src={src}
            alt={`Screen ${index + 1}`}
            width={image.width}
            height={image.height}
            loading="lazy"
            className="h-auto max-h-40 w-auto max-w-[16rem] rounded-md border border-border object-contain"
          />
        ) : null;
      })}
    </div>
  );
}
