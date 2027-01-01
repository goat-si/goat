import { randomBytes } from "node:crypto";
import { constants as fsConstants, readFileSync } from "node:fs";
import * as fs from "node:fs/promises";
import * as path from "node:path";
import { SENSITIVE_FIELD_PAGE_SOURCE } from "@goat2/secret-redaction";
import {
  deadlineClock,
  relayDeadlinePassed,
  refusal,
  type AgentTabRef,
  type AutomationPort,
  type AutomationRefusal,
} from "./AutomationPort.ts";
import type { ActionContext } from "./AutomationActions.ts";
import type { LiveSession } from "./AutomationDomHelpers.ts";
import type { FieldStep } from "./AutomationPortsContract.ts";
import { isolatedWorld, readFrameTree, resolveInWorld, type FrameTree } from "./AutomationPortShared.ts";
import type { EditableInputKind, FileUploadStatus } from "./FileChooserAndInputs.ts";
import { checkUploadDirectory } from "./UploadDirectoryGuard.ts";

const FIELD_WORLD_NAME = "goat2-field-writes";
// The build puts the text of a page script in place of its read, so each read names its file in full.
const FIELD_TARGET_SOURCE = readFileSync(new URL("../../../../../packages/browser-core/src/page-scripts/parts/field_target.js", import.meta.url), "utf8");
const fieldScript = (source: string) => `function(args, node) {${SENSITIVE_FIELD_PAGE_SOURCE}
  function isSecretField(el) { return goatSensitiveField(el) || goatMaskedByCss(el); }
${FIELD_TARGET_SOURCE}
  return (${source})(args, node);
}`;
const REPLACE_SCRIPT = fieldScript(readFileSync(new URL("../../../../../packages/browser-core/src/page-scripts/replace_field.js", import.meta.url), "utf8"));
const FIELD_SCRIPTS = {
  replace: REPLACE_SCRIPT,
  set: REPLACE_SCRIPT,
  paste: fieldScript(readFileSync(new URL("../../../../../packages/browser-core/src/page-scripts/paste_virtual.js", import.meta.url), "utf8")),
  canvas: fieldScript(readFileSync(new URL("../../../../../packages/browser-core/src/page-scripts/canvas_focus.js", import.meta.url), "utf8")),
};
const SELECT_OPTION_SCRIPT = readFileSync(new URL("../../../../../packages/browser-core/src/page-scripts/select_option_by_id.js", import.meta.url), "utf8");
/** The document a call ran in is gone: the page went elsewhere. */
const DOCUMENT_GONE = /context was destroyed|cannot find context|context with .*id not found|target navigated/i;

export function mapSessionError(session: LiveSession): "devtools_open" | "unavailable" | null {
  if (session.isDestroyed()) return null;
  return session.isDevToolsOpened() ? "devtools_open" : "unavailable";
}

/** The node as an object of an isolated world of its own document: that of the frame, or of any frame the session holds. */
async function resolveInOwnWorld(found: LiveSession, backendNodeId: number, frameId: string | undefined): Promise<{ readonly world: number; readonly objectId: string } | null> {
  const send = (method: string, params: Record<string, unknown>) => found.send(method, params);
  const idsOf = (tree: FrameTree | undefined): ReadonlyArray<string> =>
    tree === undefined ? [] : [...(typeof tree.frame?.id === "string" ? [tree.frame.id] : []), ...(tree.childFrames ?? []).flatMap(idsOf)];
  for (const id of frameId === undefined ? idsOf(await readFrameTree(send)) : [frameId]) {
    const world = await isolatedWorld(send, id, FIELD_WORLD_NAME).catch(() => null);
    // A node of another document cannot be resolved in this world.
    const objectId = world === null ? null : await resolveInWorld(send, backendNodeId, world).catch(() => null);
    if (world !== null && objectId !== null) return { world, objectId };
  }
  return null;
}

export const RELEASE_OBJECT = async (found: LiveSession, objectId: string | null): Promise<void> => {
  if (!objectId) return;
  await found.send("Runtime.releaseObject", { objectId }).catch(() => undefined);
};

/** `admit` says whether the call may still act once the page saw the focus. */
interface OptionChoice { readonly value?: string; readonly label?: string; readonly values?: ReadonlyArray<string>; readonly index?: number; readonly frameId?: string; readonly admit?: () => boolean }
type OptionStatus = "ok" | "field_mismatch" | "ambiguous_option" | "params_not_allowed" | "unknown_after_effect" | "devtools_open" | "unavailable" | null;

/** One step of a script that writes to a field: what it answered, or undefined when it threw. */
async function fieldStep(found: LiveSession, { world, objectId }: { readonly world: number; readonly objectId?: string }, script: string, args: Record<string, unknown>): Promise<unknown> {
  const reply = (await found.send("Runtime.callFunctionOn", {
    executionContextId: world, functionDeclaration: script, arguments: [{ value: args }, ...(objectId === undefined ? [] : [{ objectId }])],
    returnByValue: true, awaitPromise: true, userGesture: true,
  })) as { readonly exceptionDetails?: unknown; readonly result?: { readonly value?: unknown } } | null;
  return reply?.exceptionDetails === undefined ? reply?.result?.value : undefined;
}

/** Focuses the list, chooses, and reads the choice back. */
async function chooseOption(found: LiveSession, backendNodeId: number, opts: OptionChoice): Promise<OptionStatus> {
  const args = { key: randomBytes(8).toString("hex"), value: opts.value ?? null, label: opts.label ?? null, values: opts.values ?? null, index: opts.index ?? null };
  let node: { readonly world: number; readonly objectId: string } | null = null;
  let reached: "nothing" | "focus" | "choice" = "nothing";
  try {
    node = await resolveInOwnWorld(found, backendNodeId, opts.frameId);
    if (node === null) return mapSessionError(found);
    const at = node;
    const step = (phase: "focus" | "choose" | "kept") => fieldStep(found, at, SELECT_OPTION_SCRIPT, { ...args, phase });
    reached = "focus";
    const focused = await step("focus");
    if (focused === "field_mismatch" || focused === "ambiguous_option") return focused;
    if (focused === "not_found" || focused === "not_multiple") return "params_not_allowed";
    // The page has seen the focus: from here on nothing may be reported as not sent.
    if (focused !== "ok" || opts.admit?.() === false || (await step("choose")) !== "ok") return "unknown_after_effect";
    reached = "choice";
    const kept = await step("kept");
    return kept === "ok" || kept === "gone" ? "ok" : "unknown_after_effect";
  } catch (error) {
    if (reached === "nothing") return mapSessionError(found);
    // A menu that navigates takes the list away with the choice.
    const left = reached === "choice" && !found.isDestroyed() && DOCUMENT_GONE.test(error instanceof Error ? error.message : String(error));
    return left ? "ok" : "unknown_after_effect";
  } finally {
    await RELEASE_OBJECT(found, node?.objectId ?? null);
  }
}

/** The world of the page itself, which reaches into its frames of the same site. */
async function pageWorld(found: LiveSession): Promise<{ readonly world: number } | null> {
  const send = (method: string, params: Record<string, unknown>) => found.send(method, params);
  const top = (await readFrameTree(send))?.frame?.id;
  const world = typeof top === "string" ? await isolatedWorld(send, top, FIELD_WORLD_NAME).catch(() => null) : null;
  return world === null ? null : { world };
}

type SessionFor = (tabId: string, frameId?: string) => Promise<LiveSession | "devtools_open" | "unavailable" | null>;

/** The writes that run a shared page script in a world of their own. */
export function createFieldWrites(sessionFor: SessionFor) {
  return {
    async selectOption(tabId: string, backendNodeId: number, opts: OptionChoice): Promise<OptionStatus> {
      const found = await sessionFor(tabId, opts.frameId);
      return found === null || typeof found === "string" ? found : chooseOption(found, backendNodeId, opts);
    },

    async fieldStep(tabId: string, backendNodeId: number | undefined, { op, frameId, ...args }: FieldStep): Promise<string | null> {
      const found = await sessionFor(tabId, frameId);
      if (found === null || typeof found === "string") return found;
      const node: { readonly world: number; readonly objectId?: string } | null = backendNodeId === undefined ? await pageWorld(found) : await resolveInOwnWorld(found, backendNodeId, frameId);
      // The page left with the text, as a one-time code that submits itself does.
      if (node === null) return op === "set" && args.phase === "took" ? "gone" : null;
      try {
        const said = await fieldStep(found, node, FIELD_SCRIPTS[op], { ...args, focused: backendNodeId === undefined, set: op === "set" });
        return typeof said === "string" ? said : null;
      } catch (error) {
        if (args.phase === "took" && !found.isDestroyed() && DOCUMENT_GONE.test(error instanceof Error ? error.message : String(error))) return "gone";
        throw error;
      } finally {
        await RELEASE_OBJECT(found, node.objectId ?? null);
      }
    },
  };
}

const MAX_UPLOAD_FILES = 16;
const MAX_UPLOAD_PATH_CHARS = 4_096;
const MAX_SELECT_VALUES = 64;
const CONTROL_CHAR_PATTERN = /[\x00-\x1f\x7f]/;

export function mapDomActionStatus(
  status: Exclude<FileUploadStatus, "unknown_after_effect"> | "ambiguous_option" | "devtools_open" | null,
  tabId: string,
): AutomationRefusal | null {
  if (status === "ok") return null;
  if (status === "devtools_open") return refusal("devtools_open", "DevTools holds this tab's debugger.");
  if (status === "field_mismatch") return refusal("field_mismatch", "The target element does not match the requested control.");
  if (status === "params_not_allowed") return refusal("params_not_allowed", "The requested target or option was not found.");
  if (status === "ambiguous_option") return refusal("ambiguous_option", "Several options have that label.");
  if (status === "expired") return refusal("expired", "The deadline passed before the browser acted.");
  if (status === "occluded") return refusal("occluded", "Something covers the target, so it was not clicked.");
  if (status === "scrolled_occluded") return refusal("scrolled_occluded", "The target was scrolled into view, where something covers it, so it was not clicked.");
  if (status === "scrolled_not_in_viewport") return refusal("scrolled_not_in_viewport", "The target stays outside the visible area after scrolling, so it was not clicked.");
  if (status === null) return refusal("tab_closed", `Tab ${tabId} has no live page.`);
  return refusal("unavailable", "The page action could not be completed; try again.");
}

/** What takes the value. A number goes in with keys, which would only empty the field of one it cannot read: that is a mismatch. */
async function classifyForValue(tabs: ActionContext["tabs"], tabId: string, backendNodeId: number, value: string, frameId: string | undefined) {
  const kind = (await tabs.classifyEditableInput?.(tabId, backendNodeId, frameId)) ?? null;
  const unreadable = kind === "native_input" && (await tabs.setSpecializedInputValue?.(tabId, backendNodeId, value, frameId)) === "field_mismatch";
  // Setting the value of a canvas stays what it was: the keys of any other element.
  return unreadable ? "field_mismatch" : kind === "canvas" ? "native_input" : kind;
}

const EDITABLE_KINDS: ReadonlySet<unknown> = new Set<EditableInputKind>(["specialized", "rich_editor", "native_textarea", "native_input", "canvas"]);
const isEditableKind = (kind: unknown): kind is EditableInputKind => EDITABLE_KINDS.has(kind);

type ChoiceOptions = Parameters<AutomationPort["selectOption"]>[3];

function isChoice({ value, label, values, index }: ChoiceOptions): boolean {
  const validValues = values === undefined || (Array.isArray(values) && values.length >= 1 && values.length <= MAX_SELECT_VALUES && values.every((item) => typeof item === "string"));
  const named = value !== undefined || label !== undefined || values !== undefined;
  return validValues && (index === undefined ? named : !named && Number.isSafeInteger(index) && index >= 0);
}

/** Chooses until the page opens a dialog. What went out before it may still land once it is answered, but no step follows. */
async function chooseUntilDialog(ctx: ActionContext, requestId: string, ref: AgentTabRef, backendNodeId: number, options: ChoiceOptions) {
  const opening = ctx.tabs.waitForDialogOpen?.(ref.tabId);
  let dialog = false;
  const stopped = opening?.promise.then(() => { dialog = true; return "unknown_after_effect" as const; });
  const admit = () => !dialog && !relayDeadlinePassed(requestId, options.deadlineAt) && !("kind" in ctx.live(ref)) && !ctx.collabGuards?.checkMutationAllowed(ref.tabId);
  try {
    const choosing = ctx.tabs.selectOption?.(ref.tabId, backendNodeId, { ...options, admit }) ?? Promise.resolve("unavailable" as const);
    return await (stopped === undefined ? choosing : Promise.race([choosing, stopped]));
  } finally {
    opening?.cancel();
  }
}

/** Runs one step of a field script until it answers or the page opens a dialog. */
async function stepUntilDialog(ctx: ActionContext, ref: AgentTabRef, backendNodeId: number | undefined, step: FieldStep) {
  const checked = ctx.live(ref);
  const blocked = "kind" in checked ? checked : ctx.collabGuards?.checkMutationAllowed(ref.tabId);
  let said: string | null = null;
  if (!blocked && ctx.tabs.hasOpenDialog?.(ref.tabId) !== true) {
    const opening = ctx.tabs.waitForDialogOpen?.(ref.tabId);
    const running = (ctx.tabs.fieldStep?.(ref.tabId, backendNodeId, step) ?? Promise.resolve(null)).catch(() => null);
    said = await (opening ? Promise.race([running, opening.promise.then(() => null)]) : running);
    opening?.cancel();
  }
  // Reading the focus at a canvas changes nothing. From the click on, a step without a clear answer leaves the field unknown until it is observed again.
  const clear = said !== null && (/^(?:ok|differs|handled|focus_mismatch|insert\n[^]*)$/.test(said) || (step.op === "set" && step.phase === "took" && said === "gone"));
  if (step.phase !== "looks" && step.op !== "canvas" && !clear) {
    ctx.collabGuards?.latchUnknownEffect(ref.tabId, step.key, step.op, ctx.now());
  }
  return blocked ?? { said };
}

export function createDomFormActions(
  ctx: ActionContext,
): Pick<
  AutomationPort,
  "selectOption" | "fieldStep" | "selectText" | "uploadFiles" | "classifyEditableInput" | "setSpecializedInputValue"
> {
  return {
    async selectOption(requestId, ref, backendNodeId, options) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      if (!Number.isSafeInteger(backendNodeId) || backendNodeId <= 0 || !isChoice(options)) {
        return refusal("params_not_allowed", "select requires a valid element and value, label, 1..64 values, or an index alone.");
      }
      if (!ctx.tabs.selectOption) return refusal("unavailable", "select is not wired on this desktop build.");
      const reservation = ctx.ledger().reserve(
        requestId,
        `select|${ref.tabId}|${backendNodeId}|${options.value ?? ""}|${options.label ?? ""}|${options.values ? JSON.stringify(options.values) : ""}|${options.index ?? ""}`,
      );
      if (reservation.kind !== "new") return reservation.receipt;
      if (relayDeadlinePassed(requestId, options.deadlineAt)) {
        return ctx.ledger().settle(requestId, refusal("expired", "The deadline passed before the browser acted."));
      }
      const rechecked = ctx.live(ref);
      if ("kind" in rechecked) return ctx.ledger().settle(requestId, rechecked);
      const blocked = ctx.collabGuards?.checkMutationAllowed(ref.tabId);
      if (blocked) return ctx.ledger().settle(requestId, blocked);
      try {
        const status = await chooseUntilDialog(ctx, requestId, ref, backendNodeId, options);
        if (status === "unknown_after_effect") {
          ctx.collabGuards?.latchUnknownEffect(ref.tabId, requestId, "selectOption", ctx.now());
          return ctx.ledger().settle(requestId, { kind: "unknown", requestId, ref, at: ctx.now(), reason: "lost_channel" });
        }
        const mapped = mapDomActionStatus(status, ref.tabId);
        if (mapped) return ctx.ledger().settle(requestId, mapped);
        return ctx.ledger().settle(requestId, { kind: "dispatched", requestId, ref, at: ctx.now() });
      } catch {
        ctx.collabGuards?.latchUnknownEffect(ref.tabId, requestId, "selectOption", ctx.now());
        return ctx.ledger().settle(requestId, { kind: "unknown", requestId, ref, at: ctx.now(), reason: "lost_channel" });
      }
    },

    fieldStep: (ref, backendNodeId, step) => stepUntilDialog(ctx, ref, backendNodeId, step),

    async selectText(requestId, ref, backendNodeId, options) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      if (!Number.isSafeInteger(backendNodeId) || backendNodeId <= 0 || typeof options.text !== "string" || options.text.length === 0) {
        return refusal("params_not_allowed", "select_text requires a valid element and non-empty text.");
      }
      if (!ctx.tabs.selectTextInNode) return refusal("unavailable", "select_text is not wired on this desktop build.");
      const reservation = ctx.ledger().reserve(
        requestId,
        `select_text|${ref.tabId}|${backendNodeId}|${options.text}|${options.occurrence ?? 0}|${options.prefix ?? ""}|${options.suffix ?? ""}|${options.selection ?? "text"}`,
      );
      if (reservation.kind !== "new") return reservation.receipt;
      if (relayDeadlinePassed(requestId, options.deadlineAt)) {
        return ctx.ledger().settle(requestId, refusal("expired", "The deadline passed before the browser acted."));
      }
      const rechecked = ctx.live(ref);
      if ("kind" in rechecked) return ctx.ledger().settle(requestId, rechecked);
      const blocked = ctx.collabGuards?.checkMutationAllowed(ref.tabId);
      if (blocked) return ctx.ledger().settle(requestId, blocked);
      try {
        const status = await ctx.tabs.selectTextInNode(ref.tabId, backendNodeId, options);
        const mapped = mapDomActionStatus(status, ref.tabId);
        if (mapped) return ctx.ledger().settle(requestId, mapped);
        return ctx.ledger().settle(requestId, { kind: "dispatched", requestId, ref, at: ctx.now() });
      } catch {
        ctx.collabGuards?.latchUnknownEffect(ref.tabId, requestId, "selectText", ctx.now());
        return ctx.ledger().settle(requestId, { kind: "unknown", requestId, ref, at: ctx.now(), reason: "lost_channel" });
      }
    },

    async uploadFiles(requestId, ref, backendNodeId, files, options) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      const invalidFile = (file: unknown) =>
        typeof file !== "string" ||
        file.length === 0 ||
        file.length > MAX_UPLOAD_PATH_CHARS ||
        CONTROL_CHAR_PATTERN.test(file) ||
        !path.isAbsolute(file);
      if (!Number.isSafeInteger(backendNodeId) || backendNodeId <= 0 || !Array.isArray(files) || files.length === 0 || files.length > MAX_UPLOAD_FILES || files.some(invalidFile)) {
        return refusal("params_not_allowed", "upload requires 1..16 valid absolute file paths, or one directory path, on a file input.");
      }
      if (!ctx.tabs.uploadFiles) return refusal("unavailable", "upload is not wired on this desktop build.");
      // One directory goes to a webkitdirectory input, which the DOM action checks for; Chromium enumerates it there.
      let paths: ReadonlyArray<string> = files;
      let directory = false;
      const only = files.length === 1 ? files[0] : undefined;
      if (only !== undefined && (await fs.stat(only).catch(() => null))?.isDirectory() === true) {
        const checkedDirectory = await checkUploadDirectory(only, {
          expired: () => options?.deadlineAt !== undefined && deadlineClock() >= options.deadlineAt,
        });
        if (!checkedDirectory.ok) return refusal("params_not_allowed", checkedDirectory.message);
        paths = [checkedDirectory.directory];
        directory = true;
      }
      for (const file of directory ? [] : files) {
        try {
          const stat = await fs.stat(file);
          if (!stat.isFile()) return refusal("params_not_allowed", "upload path must refer to a regular file.");
          await fs.access(file, fsConstants.R_OK);
        } catch {
          return refusal("params_not_allowed", "upload file does not exist or is not readable.");
        }
      }
      const reservation = ctx.ledger().reserve(requestId, `upload|${ref.tabId}|${options?.frameId ?? ""}|${backendNodeId}|${files.join("\u0000")}`);
      if (reservation.kind !== "new") return reservation.receipt;
      if (relayDeadlinePassed(requestId, options?.deadlineAt)) {
        return ctx.ledger().settle(requestId, refusal("expired", "The deadline passed before the browser acted."));
      }
      const rechecked = ctx.live(ref);
      if ("kind" in rechecked) return ctx.ledger().settle(requestId, rechecked);
      const blocked = ctx.collabGuards?.checkMutationAllowed(ref.tabId);
      if (blocked) return ctx.ledger().settle(requestId, blocked);
      try {
        const status = await ctx.tabs.uploadFiles(ref.tabId, backendNodeId, paths, options?.frameId, options?.deadlineAt, directory);
        if (status === "unknown_after_effect") {
          ctx.collabGuards?.latchUnknownEffect(ref.tabId, requestId, "uploadFiles", ctx.now());
          return ctx.ledger().settle(requestId, { kind: "unknown", requestId, ref, at: ctx.now(), reason: "lost_channel" });
        }
        const mapped = mapDomActionStatus(status, ref.tabId);
        if (mapped) return ctx.ledger().settle(requestId, mapped);
        return ctx.ledger().settle(requestId, { kind: "dispatched", requestId, ref, at: ctx.now() });
      } catch {
        ctx.collabGuards?.latchUnknownEffect(ref.tabId, requestId, "uploadFiles", ctx.now());
        return ctx.ledger().settle(requestId, { kind: "unknown", requestId, ref, at: ctx.now(), reason: "lost_channel" });
      }
    },

    async classifyEditableInput(ref, backendNodeId, options) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      if (!ctx.tabs.classifyEditableInput) return { kind: "native_input" as const };
      try {
        const res = await ctx.tabs.classifyEditableInput(ref.tabId, backendNodeId, options?.frameId);
        if (isEditableKind(res)) {
          return { kind: res };
        }
        return mapDomActionStatus(res, ref.tabId) ?? { kind: "native_input" as const };
      } catch {
        return { kind: "native_input" as const };
      }
    },

    async setSpecializedInputValue(requestId, ref, backendNodeId, value, options) {
      const checked = ctx.live(ref);
      if ("kind" in checked) return checked;
      if (!Number.isSafeInteger(backendNodeId) || backendNodeId <= 0 || typeof value !== "string" || value.length > 65_536) {
        return refusal("params_not_allowed", "setSpecializedInputValue requires a valid backendNodeId and bounded text.");
      }
      if (!ctx.tabs.setSpecializedInputValue) return { status: "not_specialized" as const, inputKind: "native_input" as const };
      if (options?.deadlineAt !== undefined && deadlineClock() >= options.deadlineAt) {
        return refusal("expired", "The deadline passed before the browser acted.");
      }
      // Read-only classification before reserving requestId so non-specialized controls leave requestId free for keyboard fallback.
      if (ctx.tabs.classifyEditableInput) {
        const probe = await classifyForValue(ctx.tabs, ref.tabId, backendNodeId, value, options?.frameId).catch(() => "unavailable" as const);
        if (probe === "rich_editor" || probe === "native_textarea" || probe === "native_input") {
          return { status: "not_specialized" as const, inputKind: probe };
        }
        if (probe !== "specialized") {
          return mapDomActionStatus(probe, ref.tabId) ?? refusal("unavailable", "Unable to inspect target input.");
        }
      }
      const reservation = ctx.ledger().reserve(requestId, `set_specialized|${ref.tabId}|${options?.frameId ?? ""}|${backendNodeId}|${value}`);
      if (reservation.kind !== "new") return reservation.receipt;
      if (relayDeadlinePassed(requestId, options?.deadlineAt)) {
        return ctx.ledger().settle(requestId, refusal("expired", "The deadline passed before the browser acted."));
      }
      const rechecked = ctx.live(ref);
      if ("kind" in rechecked) return ctx.ledger().settle(requestId, rechecked);
      const blocked = ctx.collabGuards?.checkMutationAllowed(ref.tabId);
      if (blocked) return ctx.ledger().settle(requestId, blocked);
      try {
        const status = await ctx.tabs.setSpecializedInputValue(ref.tabId, backendNodeId, value, options?.frameId);
        if (status === "unknown_after_effect") {
          ctx.collabGuards?.latchUnknownEffect(ref.tabId, requestId, "setSpecializedInputValue", ctx.now());
          return ctx.ledger().settle(requestId, { kind: "unknown", requestId, ref, at: ctx.now(), reason: "lost_channel" });
        }
        if (status === "not_specialized") {
          return ctx.ledger().settle(requestId, refusal("field_mismatch", "Target changed before specialized value write."));
        }
        const mapped = mapDomActionStatus(status, ref.tabId);
        if (mapped) return ctx.ledger().settle(requestId, mapped);
        const receipt = ctx.ledger().settle(requestId, { kind: "dispatched", requestId, ref, at: ctx.now() });
        return { status: "ok" as const, receipt };
      } catch {
        ctx.collabGuards?.latchUnknownEffect(ref.tabId, requestId, "setSpecializedInputValue", ctx.now());
        return ctx.ledger().settle(requestId, { kind: "unknown", requestId, ref, at: ctx.now(), reason: "lost_channel" });
      }
    },
  };
}
