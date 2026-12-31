import { constants as fsConstants } from "node:fs";
import * as fs from "node:fs/promises";
import * as path from "node:path";
import {
  deadlineClock,
  relayDeadlinePassed,
  refusal,
  type AgentTabRef,
  type AutomationPort,
  type AutomationRefusal,
} from "./AutomationPort.ts";
import type { ActionContext } from "./AutomationActions.ts";
import type { FileUploadStatus } from "./FileChooserAndInputs.ts";
import { checkUploadDirectory } from "./UploadDirectoryGuard.ts";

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
  return unreadable ? "field_mismatch" : kind;
}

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

export function createDomFormActions(
  ctx: ActionContext,
): Pick<
  AutomationPort,
  "selectOption" | "selectText" | "uploadFiles" | "classifyEditableInput" | "setSpecializedInputValue"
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
        if (res === "specialized" || res === "rich_editor" || res === "native_textarea" || res === "native_input") {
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
