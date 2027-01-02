// The page scripts Desktop shares with the direct browser engine (packages/browser-core/src/page-scripts), and how they run.
import { readFileSync } from "node:fs";
import type { PageWaitArgs, PageWitnessArgs } from "@goat2/secret-redaction";

// scripts/bundle-main.ts puts the text of the script in place of each read, so the app ships no separate files.
export const CENTER_SCRIPT = readFileSync(new URL("../../../../../packages/browser-core/src/page-scripts/center_by_id.js", import.meta.url), "utf8");
export const QUERY_SELECTOR_SCRIPT = readFileSync(new URL("../../../../../packages/browser-core/src/page-scripts/query_selector.js", import.meta.url), "utf8");
export const FILL_FIELDS_SCRIPT = readFileSync(new URL("../../../../../packages/browser-core/src/page-scripts/fill_fields.js", import.meta.url), "utf8");
export const FILLED_INPUT_WATCHER_SCRIPT = readFileSync(new URL("../../../../../packages/browser-core/src/page-scripts/filled_input_watcher.js", import.meta.url), "utf8");
const CHALLENGE_SCRIPT = readFileSync(new URL("../../../../../packages/browser-core/src/page-scripts/challenge_probe.js", import.meta.url), "utf8");
const PAGE_WAIT_SCRIPT = readFileSync(new URL("../../../../../packages/browser-core/src/page-scripts/page_wait.js", import.meta.url), "utf8");
const PAGE_WITNESS_SCRIPT = readFileSync(new URL("../../../../../packages/browser-core/src/page-scripts/page_witness.js", import.meta.url), "utf8");

const scriptCall = (script: string, ...args: ReadonlyArray<unknown>): string => `${script.trim()}(${args.map((arg) => JSON.stringify(arg)).join(", ")})`;

/** Runs the in-page wait; awaitPromise + returnByValue. */
export const pageWaitExpression = (args: PageWaitArgs): string => scriptCall(PAGE_WAIT_SCRIPT, args);
/** Reads (and on first use installs) the action witness; awaitPromise + returnByValue. */
export const pageWitnessExpression = (args: PageWitnessArgs): string => scriptCall(PAGE_WITNESS_SCRIPT, args);
/** The CAPTCHA or bot challenge a person sees on the page, or null. It only looks. */
export const challengeExpression = (): string => scriptCall(CHALLENGE_SCRIPT);
/** Finds the element itself, not a walker id. */
export const querySelectorExpression = (selector: string): string => scriptCall(QUERY_SELECTOR_SCRIPT, selector, true);

export type Send = (method: string, params: Record<string, unknown>) => Promise<unknown>;

export interface FrameTree {
  readonly frame?: { readonly id?: unknown; readonly parentId?: unknown };
  readonly childFrames?: ReadonlyArray<FrameTree>;
}

export const readFrameTree = async (send: Send): Promise<FrameTree | undefined> =>
  ((await send("Page.getFrameTree", {})) as { readonly frameTree?: FrameTree } | null)?.frameTree;

export async function readTopFrameId(send: Send): Promise<string | null> {
  const id = (await readFrameTree(send))?.frame?.id;
  return typeof id === "string" && id.length > 0 ? id : null;
}

/** A world of its own in the frame, where the page's scripts change nothing. */
export async function isolatedWorld(send: Send, frameId: string, worldName: string): Promise<number | null> {
  const world = (await send("Page.createIsolatedWorld", { frameId, worldName })) as { readonly executionContextId?: unknown } | null;
  return typeof world?.executionContextId === "number" ? world.executionContextId : null;
}

/** The node as an object of that world. */
export async function resolveInWorld(send: Send, backendNodeId: number, executionContextId: number): Promise<string | null> {
  const resolved = (await send("DOM.resolveNode", { backendNodeId, executionContextId })) as { readonly object?: { readonly objectId?: unknown } } | null;
  return typeof resolved?.object?.objectId === "string" ? resolved.object.objectId : null;
}
