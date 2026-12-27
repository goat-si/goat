// B6: Deterministic Page.fileChooserOpened interception for non-input file upload triggers,
// editable target classification, and owner-realm specialized <input> value setting.
import { deadlineClock } from "./AutomationPort.ts";
import { probeClickTargetAcrossFrames, readTopFrameId, scrollClearOfStickyInIsolatedWorld, type FrameSendLookup } from "./ClickTargetProbe.ts";
import { OWNER_REALM_VALUE_SOURCE } from "./OwnerRealmValue.ts";

export interface FileChooserSession {
  readonly isDestroyed: () => boolean;
  readonly isDevToolsOpened: () => boolean;
  readonly send: (method: string, params?: Record<string, unknown>) => Promise<unknown>;
  /** Live flattened session of the trigger, undefined for the main target. */
  readonly chooserSessionId?: () => string | undefined;
  /** Always sends to the top-level WebContents CDP target (for Page.setInterceptFileChooserDialog & viewport mouse events). */
  readonly sendMain?: (method: string, params?: Record<string, unknown>) => Promise<unknown>;
  /** Never refused, also when the agent just lost the tab: undoes what the helper itself pressed or switched on, nothing else. */
  readonly letGo?: { readonly send: (method: string, params?: Record<string, unknown>) => Promise<unknown>; readonly sendMain: (method: string, params?: Record<string, unknown>) => Promise<unknown> };
  readonly onMessage?: (listener: (event: unknown, method: string, params: unknown, sessionId?: string) => void) => void;
  readonly offMessage?: (listener: (event: unknown, method: string, params: unknown, sessionId?: string) => void) => void;
  readonly runAsAgentInput?: <T>(opts: { readonly kind: "pointer" | "key"; readonly presses?: boolean }, fn: () => Promise<T>) => Promise<T>;
}

export type EditableInputKind = "specialized" | "rich_editor" | "native_textarea" | "native_input";

/** occluded: nothing was sent. scrolled_*: the trigger was scrolled into view and could not be clicked there. */
export type FileUploadStatus =
  | "ok"
  | "field_mismatch"
  | "params_not_allowed"
  | "unavailable"
  | "unknown_after_effect"
  | "occluded"
  | "scrolled_occluded"
  | "scrolled_not_in_viewport"
  | "expired";

const FILE_CHOOSER_TIMEOUT_MS = 3_000;
const TRIGGER_PROBE_TIMEOUT_MS = 1_000;
const chooserLockByTab = new Map<string, Promise<void>>();

const SPECIALIZED_INPUT_TYPES: ReadonlySet<string> = new Set([
  "date",
  "time",
  "datetime-local",
  "month",
  "week",
  "color",
  "range",
]);

/** <input> types no text can be typed into. */
const TEXTLESS_INPUT_TYPES: ReadonlySet<string> = new Set(["button", "submit", "reset", "checkbox", "radio", "file", "image", "hidden"]);

function quadCenter(raw: unknown): { readonly x: number; readonly y: number } | null {
  if (!Array.isArray(raw) || raw.length < 8) return null;
  const nums = raw.slice(0, 8);
  if (!nums.every((n): n is number => typeof n === "number" && Number.isFinite(n))) return null;
  const x = ((nums[0] as number) + (nums[2] as number) + (nums[4] as number) + (nums[6] as number)) / 4;
  const y = ((nums[1] as number) + (nums[3] as number) + (nums[5] as number) + (nums[7] as number)) / 4;
  return { x: Math.round(x), y: Math.round(y) };
}

function getAttr(attributes: ReadonlyArray<string> | undefined, name: string): string | null {
  if (!attributes) return null;
  const target = name.toLowerCase();
  for (let i = 0; i + 1 < attributes.length; i += 2) {
    if (attributes[i]?.toLowerCase() === target) return attributes[i + 1] ?? "";
  }
  return null;
}

async function withTabChooserLock<T>(tabKey: string, run: () => Promise<T>): Promise<T> {
  const prev = chooserLockByTab.get(tabKey) ?? Promise.resolve();
  let release!: () => void;
  const next = new Promise<void>((resolve) => {
    release = resolve;
  });
  const tail = prev.then(() => next);
  chooserLockByTab.set(tabKey, tail);
  await prev;
  try {
    return await run();
  } finally {
    release();
    if (chooserLockByTab.get(tabKey) === tail) {
      chooserLockByTab.delete(tabKey);
    }
  }
}

const COVERING_INPUT_WORLD_NAME = "goat2-covering-file-input";

/**
 * The enabled <input type="file"> drawn over the center of the trigger as part of the same control, or null: both sit in
 * one small wrapper that holds no other file input, with no dialog between them. Any other file input covers the trigger.
 */
async function coveringFileInput(send: FileChooserSession["send"], frameId: string | undefined, triggerNodeId: number): Promise<number | null> {
  const ownFrameId = frameId ?? (await readTopFrameId((method, params) => send(method, params)));
  if (ownFrameId === null) return null;
  const world = (await send("Page.createIsolatedWorld", { frameId: ownFrameId, worldName: COVERING_INPUT_WORLD_NAME })) as { readonly executionContextId?: unknown } | null;
  if (typeof world?.executionContextId !== "number") return null;
  const resolved = (await send("DOM.resolveNode", { backendNodeId: triggerNodeId, executionContextId: world.executionContextId })) as { readonly object?: { readonly objectId?: string } } | null;
  const objectId = resolved?.object?.objectId;
  if (!objectId) return null;
  const found = (await send("Runtime.callFunctionOn", {
    objectId,
    functionDeclaration: `function() {
      const box = this.getBoundingClientRect();
      const x = box.left + box.width / 2, y = box.top + box.height / 2;
      let hit = document.elementFromPoint(x, y);
      for (let depth = 0; hit && hit.shadowRoot && depth < 32; depth += 1) {
        const inner = hit.shadowRoot.elementFromPoint(x, y);
        if (!inner || inner === hit) break;
        hit = inner;
      }
      if (!hit || hit.tagName !== "INPUT" || hit.type !== "file" || hit.matches(":disabled")) return null;
      const isDialog = (el) => el.matches('dialog,[role="dialog"],[role="alertdialog"],[aria-modal="true"],[popover]');
      let wrapper = this;
      for (let hops = 0; !wrapper.contains(hit); hops += 1) {
        if (isDialog(wrapper) || hops >= 3) return null;
        wrapper = wrapper.parentElement;
        if (!wrapper || wrapper.matches("body,html")) return null;
      }
      for (let el = hit, hops = 0; el !== wrapper; el = el.parentElement, hops += 1) if (isDialog(el) || hops >= 3) return null;
      return wrapper.querySelectorAll('input[type="file"]').length === 1 ? hit : null;
    }`,
    returnByValue: false,
  }).finally(() => send("Runtime.releaseObject", { objectId }).catch(() => undefined))) as { readonly exceptionDetails?: unknown; readonly result?: { readonly objectId?: string } } | null;
  // A page can break the check (a form field named "contains"): then nothing stands in for the trigger.
  const inputId = found?.exceptionDetails === undefined ? found?.result?.objectId : undefined;
  if (!inputId) return null;
  const described = (await send("DOM.describeNode", { objectId: inputId }).finally(() => send("Runtime.releaseObject", { objectId: inputId }).catch(() => undefined))) as {
    readonly node?: { readonly backendNodeId?: unknown };
  } | null;
  const nodeId = described?.node?.backendNodeId;
  return typeof nodeId === "number" ? nodeId : null;
}

/**
 * Deterministically triggers a non-`<input type="file">` upload control (button, label, dropzone)
 * by arming `Page.setInterceptFileChooserDialog({ enabled: true })` on the top-level target and, for a
 * trigger in a child frame, on that frame's target too, clicking the trigger's viewport center
 * (wrapped in agent-input suppression) once a hit test shows nothing covers it, verifying the
 * `Page.fileChooserOpened` event belongs to the trigger's frame, validating `mode`, and delivering
 * `files` via `DOM.setFileInputFiles`. Always disarms interception in `finally` and serializes
 * concurrent calls per tab.
 *
 * Effect accounting: any failure AFTER the mouse click begins returns `"unknown_after_effect"` so
 * the caller latches `unknownEffect` and never claims `nothingSent: true`.
 */
export async function uploadViaFileChooserIntercept(
  session: FileChooserSession,
  triggerBackendNodeId: number,
  files: ReadonlyArray<string>,
  options?: {
    readonly tabId?: string;
    readonly triggerFrameId?: string;
    readonly deadlineAt?: number;
    /** files is one directory: the opened input must be a webkitdirectory one, and only then. */
    readonly directory?: boolean;
    /** Reaches the frames between the top document and the trigger for the hit test. */
    readonly sendForFrame?: FrameSendLookup;
  },
): Promise<FileUploadStatus> {
  if (!session.onMessage || !session.offMessage) return "field_mismatch";
  const tabKey = options?.tabId ?? "__default__";
  const triggerFrameId = options?.triggerFrameId;
  const deadlineAt = options?.deadlineAt;
  const mainSend = session.sendMain ?? session.send;

  return await withTabChooserLock(tabKey, async () => {
    /** Time left for one step: the caller's deadline is on the monotonic deadlineClock. */
    const timeLeft = (limit: number): number => (deadlineAt === undefined ? limit : Math.max(0, Math.min(limit, deadlineAt - deadlineClock())));
    if (timeLeft(FILE_CHOOSER_TIMEOUT_MS) <= 0) return "expired";

    // When targeting the main frame, read its live frameId up front so we reject cross-frame chooser redirection.
    let expectedMainFrameId: string | undefined;
    if (!triggerFrameId) {
      const tree = (await mainSend("Page.getFrameTree", {}).catch(() => null)) as {
        readonly frameTree?: { readonly frame?: { readonly id?: string } };
      } | null;
      const fid = tree?.frameTree?.frame?.id;
      if (typeof fid === "string" && fid.length > 0) expectedMainFrameId = fid;
    }

    const sendFor: FrameSendLookup =
      options?.sendForFrame ?? (async (frameId) => (frameId !== undefined && frameId === triggerFrameId ? session.send : mainSend));
    const inFrame = triggerFrameId !== undefined ? { frameId: triggerFrameId } : {};
    const probe = async (point: { readonly x: number; readonly y: number }): Promise<string> => {
      const state = await probeClickTargetAcrossFrames(sendFor, { backendNodeId: triggerBackendNodeId, ...inFrame }, point);
      // A label opens no chooser for a checkbox, so it counts as covering here.
      if (state === "via_label") return "occluded";
      if (state !== "occluded") return state;
      // Styled upload buttons often sit under a transparent file input. A click there opens the same chooser, so the
      // input is tested in the button's place: a dialog over both still counts as covering.
      const input = await coveringFileInput(session.send, triggerFrameId, triggerBackendNodeId);
      return input === null ? state : probeClickTargetAcrossFrames(sendFor, { backendNodeId: input, ...inFrame }, point);
    };
    /** Where a click at the point would land; "unknown" when the page does not answer in time. */
    const hitTest = async (point: { readonly x: number; readonly y: number }): Promise<string> => {
      let probeTimer: ReturnType<typeof setTimeout> | undefined;
      return Promise.race([
        probe(point).catch(() => "unknown"),
        new Promise<string>((resolve) => {
          probeTimer = setTimeout(() => resolve("unknown"), timeLeft(TRIGGER_PROBE_TIMEOUT_MS));
        }),
      ]).finally(() => clearTimeout(probeTimer));
    };
    const readCenter = async (): Promise<{ readonly x: number; readonly y: number } | null> => {
      const quadsRes = (await session.send("DOM.getContentQuads", { backendNodeId: triggerBackendNodeId }).catch(() => null)) as {
        readonly quads?: ReadonlyArray<unknown>;
      } | null;
      const fromQuads = Array.isArray(quadsRes?.quads) && quadsRes.quads.length > 0 ? quadCenter(quadsRes.quads[0]) : null;
      if (fromQuads) return fromQuads;
      const boxRes = (await session.send("DOM.getBoxModel", { backendNodeId: triggerBackendNodeId }).catch(() => null)) as {
        readonly model?: { readonly content?: unknown };
      } | null;
      return quadCenter(boxRes?.model?.content);
    };
    // Covered where it is now: refused before anything reaches the page, not even the scroll.
    const initial = await readCenter();
    if (initial && (await hitTest(initial)) === "occluded") return "occluded";
    await session.send("DOM.scrollIntoViewIfNeeded", { backendNodeId: triggerBackendNodeId }).catch(() => undefined);
    let center = await readCenter();
    if (!center) return "field_mismatch";
    let landing = await hitTest(center);
    if (landing === "occluded_by_sticky" && timeLeft(TRIGGER_PROBE_TIMEOUT_MS) > 0) {
      await scrollClearOfStickyInIsolatedWorld(session.send, { backendNodeId: triggerBackendNodeId, ...inFrame }).catch(() => undefined);
      center = (await readCenter()) ?? center;
      landing = await hitTest(center);
    }
    if (landing === "occluded" || landing === "occluded_by_sticky") return "scrolled_occluded";
    if (landing === "not_in_viewport") return "scrolled_not_in_viewport";

    interface ChooserEvent {
      readonly frameId?: string;
      readonly sessionId?: string;
      readonly backendNodeId?: number;
      readonly mode?: string;
    }

    let resolveChooser: ((ev: ChooserEvent | null) => void) | null = null;
    const chooserPromise = new Promise<ChooserEvent | null>((resolve) => {
      resolveChooser = resolve;
    });

    let accepting = false;
    let armedSession: string | undefined;
    const onMessage = (_event: unknown, method: string, params: unknown, msgSessionId?: string): void => {
      if (!accepting || method !== "Page.fileChooserOpened" || !resolveChooser) return;
      const p = (params ?? {}) as { frameId?: unknown; backendNodeId?: unknown; mode?: unknown };
      const frameId = typeof p.frameId === "string" && p.frameId.length > 0 ? p.frameId : undefined;
      // Enforce same-frame confinement: reject chooser events from another session or frame.
      if (triggerFrameId) {
        if (!frameId || frameId !== triggerFrameId) return;
        if (session.chooserSessionId && (msgSessionId || undefined) !== armedSession) return;
      } else {
        if (typeof msgSessionId === "string" && msgSessionId.length > 0) return;
        if (expectedMainFrameId && frameId && frameId !== expectedMainFrameId) return;
      }
      const ev: ChooserEvent = {
        ...(frameId !== undefined ? { frameId } : {}),
        ...(typeof msgSessionId === "string" && msgSessionId.length > 0 ? { sessionId: msgSessionId } : {}),
        ...(typeof p.backendNodeId === "number" && Number.isInteger(p.backendNodeId) && p.backendNodeId > 0
          ? { backendNodeId: p.backendNodeId }
          : {}),
        ...(typeof p.mode === "string" ? { mode: p.mode } : {}),
      };
      const done = resolveChooser;
      resolveChooser = null;
      done(ev);
    };

    session.onMessage?.(onMessage);
    let timer: ReturnType<typeof setTimeout> | undefined;
    // A failed or timed-out arm may still have taken effect, so every target is noted before it is armed.
    const armed: Array<FileChooserSession["send"]> = [];
    let effectSent = false;
    let expired = false;
    try {
      // A frame's own target reports Page.fileChooserOpened only once its Page domain is on.
      if (triggerFrameId !== undefined) await session.send("Page.enable", {});
      const releaseMain = session.letGo?.sendMain ?? mainSend;
      const releaseFrame = session.letGo?.send ?? session.send;
      for (const [send, release] of triggerFrameId !== undefined ? [[mainSend, releaseMain], [session.send, releaseFrame]] as const : [[mainSend, releaseMain]] as const) {
        armed.push(release);
        await send("Page.setInterceptFileChooserDialog", { enabled: true });
      }
      armedSession = session.chooserSessionId?.();
      const clickCenter = center;
      const doClick = async (): Promise<void> => {
        // The hit tests, the arming and the input wake all take time: checked right before the click.
        expired = timeLeft(FILE_CHOOSER_TIMEOUT_MS) <= 0;
        if (expired) return;
        effectSent = true;
        await mainSend("Input.dispatchMouseEvent", { type: "mouseMoved", x: clickCenter.x, y: clickCenter.y });
        accepting = true;
        await mainSend("Input.dispatchMouseEvent", {
          type: "mousePressed",
          x: clickCenter.x,
          y: clickCenter.y,
          button: "left",
          clickCount: 1,
        });
        await releaseMain("Input.dispatchMouseEvent", {
          type: "mouseReleased",
          x: clickCenter.x,
          y: clickCenter.y,
          button: "left",
          clickCount: 1,
        });
      };
      if (session.runAsAgentInput) {
        await session.runAsAgentInput({ kind: "pointer", presses: true }, doClick);
      } else {
        await doClick();
      }

      if (expired) return "expired";
      const opened = await Promise.race([
        chooserPromise,
        new Promise<null>((resolve) => {
          timer = setTimeout(() => resolve(null), timeLeft(FILE_CHOOSER_TIMEOUT_MS));
        }),
      ]);
      // Any post-click failure must report unknown_after_effect so callers never claim nothingSent: true.
      if (!opened || opened.backendNodeId === undefined) return "unknown_after_effect";
      if (files.length > 1 && opened.mode !== "selectMultiple") return "unknown_after_effect";

      // Deliver on mainSend for main-frame triggers (works before observe()) or frame-bound session.send for OOPIFs.
      if (armedSession !== session.chooserSessionId?.()) return "unknown_after_effect";
      const deliver = triggerFrameId ? session.send : mainSend;
      const input = (await deliver("DOM.describeNode", { backendNodeId: opened.backendNodeId })) as {
        readonly node?: { readonly attributes?: ReadonlyArray<string> };
      } | null;
      if ((getAttr(input?.node?.attributes, "webkitdirectory") !== null) !== (options?.directory === true)) return "unknown_after_effect";
      if (armedSession !== session.chooserSessionId?.()) return "unknown_after_effect";
      await deliver("DOM.setFileInputFiles", {
        backendNodeId: opened.backendNodeId,
        files: [...files],
      });
      return "ok";
    } catch {
      return effectSent ? "unknown_after_effect" : "unavailable";
    } finally {
      if (timer !== undefined) clearTimeout(timer);
      resolveChooser = null;
      session.offMessage?.(onMessage);
      for (const send of armed) {
        if (session.isDestroyed() || session.isDevToolsOpened()) break;
        await send("Page.setInterceptFileChooserDialog", { enabled: false }).catch(() => undefined);
      }
    }
  });
}

/** Editors that take real Enter and Tab keys. Some keep a hidden <textarea> or draw their own text surface. */
const RICH_EDITOR_SELECTOR =
  ".ProseMirror,.monaco-editor,.cm-editor,.ace_editor,[data-lexical-editor],[data-slate-editor],.DraftEditor-root,.ql-editor";

/**
 * Read-only editable target classification (zero mutation, zero ledger reservation).
 * "field_mismatch" for a control that takes no text: a button or checkbox, a disabled or read-only field, plain content.
 * Distinguishes specialized HTML inputs (`date`/`time`/`color`/`range`/etc.), rich editors
 * (`contenteditable` and the editors in RICH_EDITOR_SELECTOR), native `<textarea>`, and native `<input>`.
 */
export async function classifyEditableInputViaCdp(
  session: FileChooserSession,
  backendNodeId?: number,
): Promise<EditableInputKind | "field_mismatch" | "unavailable"> {
  if (backendNodeId !== undefined) {
    const described = (await session.send("DOM.describeNode", { backendNodeId }).catch(() => null)) as {
      readonly node?: { readonly nodeName?: string; readonly attributes?: ReadonlyArray<string> };
    } | null;
    const node = described?.node;
    if (node) {
      const tag = (node.nodeName ?? "").toUpperCase();
      if (tag === "INPUT") {
        const inputType = (getAttr(node.attributes, "type") ?? "text").toLowerCase();
        if (TEXTLESS_INPUT_TYPES.has(inputType) || getAttr(node.attributes, "disabled") !== null || getAttr(node.attributes, "readonly") !== null) {
          return "field_mismatch";
        }
        if (SPECIALIZED_INPUT_TYPES.has(inputType)) return "specialized";
        // Falls through: only the page knows a type or state set by script, and a disabled <fieldset> around the field.
      }
      const ce = getAttr(node.attributes, "contenteditable");
      if (ce !== null && ce.toLowerCase() !== "false") return "rich_editor";
      // Note: fall through for TEXTAREA so Monaco's hidden <textarea> inside .monaco-editor is detected as rich_editor.
    }
  }

  let objectId: string | null = null;
  try {
    if (backendNodeId !== undefined) {
      const resolved = (await session.send("DOM.resolveNode", { backendNodeId }).catch(() => null)) as {
        readonly object?: { readonly objectId?: string };
      } | null;
      objectId = resolved?.object?.objectId ?? null;
    } else {
      const evalRes = (await session
        .send("Runtime.evaluate", {
          expression: "(() => { let el = document.activeElement; while (el && el.shadowRoot && el.shadowRoot.activeElement) el = el.shadowRoot.activeElement; return el; })()",
          returnByValue: false,
        })
        .catch(() => null)) as { readonly result?: { readonly objectId?: string } } | null;
      objectId = evalRes?.result?.objectId ?? null;
    }
    if (!objectId) return "native_input";
    const fn = `function() {
      const el = this;
      if (!el || el.nodeType !== 1) return "native_input";
      const tag = (el.tagName || "").toUpperCase();
      const locked = (field) => Boolean(field.disabled || field.readOnly || (typeof field.matches === "function" && field.matches(":disabled")));
      const textless = ${JSON.stringify([...TEXTLESS_INPUT_TYPES])};
      // An <input> inside an editor is one of its own controls (a search box), never the text surface.
      if (tag === "INPUT") {
        const t = (el.type || "text").toLowerCase();
        if (locked(el) || textless.includes(t)) return "field_mismatch";
        return ${JSON.stringify([...SPECIALIZED_INPUT_TYPES])}.includes(t) ? "specialized" : "native_input";
      }
      if (el.isContentEditable) return "rich_editor";
      if (typeof el.closest === "function" && el.closest(${JSON.stringify(RICH_EDITOR_SELECTOR)})) return "rich_editor";
      if (tag === "TEXTAREA") return locked(el) ? "field_mismatch" : "native_textarea";
      // What draws its own text surface, or puts the caret into the one field it holds, takes the text after a click.
      if (tag === "CANVAS" || tag === "IFRAME" || tag.includes("-") || el.ownerDocument?.designMode === "on") return "native_input";
      if (typeof el.matches === "function" && el.matches('[role="textbox"],[role="searchbox"],[role="combobox"],[role="spinbutton"]')) return "native_input";
      const fields = tag === "LABEL" ? [el.control] : typeof el.querySelectorAll === "function" ? [...el.querySelectorAll('input:not([type="hidden"]),textarea,[contenteditable]')] : [];
      const field = fields.length === 1 ? fields[0] : null;
      if (!field || locked(field)) return "field_mismatch";
      return field.isContentEditable || field.tagName === "TEXTAREA" || (field.tagName === "INPUT" && !textless.includes(field.type)) ? "native_input" : "field_mismatch";
    }`;
    const res = (await session.send("Runtime.callFunctionOn", {
      objectId,
      functionDeclaration: fn,
      arguments: [],
      returnByValue: true,
    })) as { readonly result?: { readonly value?: unknown } };
    const val = res.result?.value;
    if (
      val === "specialized" ||
      val === "rich_editor" ||
      val === "native_textarea" ||
      val === "native_input" ||
      val === "field_mismatch"
    ) {
      return val;
    }
    return "native_input";
  } catch {
    return "unavailable";
  } finally {
    if (objectId) {
      await session.send("Runtime.releaseObject", { objectId }).catch(() => undefined);
    }
  }
}

/**
 * Sets specialized non-text HTML `<input>` values (`date`, `time`, `datetime-local`, `month`, `week`,
 * `color`, `range`) via the element's owner-realm `HTMLInputElement.prototype` value setter, resetting
 * React's `_valueTracker` and dispatching composed `input`/`change` events.
 * Returns `"not_specialized"` for ordinary text inputs, `<textarea>`, and `contenteditable` editors,
 * and `"unknown_after_effect"` if the channel fails during the mutation call.
 */
export async function setSpecializedInputViaCdp(
  session: FileChooserSession,
  backendNodeId: number,
  rawValue: string,
): Promise<"ok" | "not_specialized" | "field_mismatch" | "unavailable" | "unknown_after_effect"> {
  const described = (await session.send("DOM.describeNode", { backendNodeId })) as {
    readonly node?: { readonly nodeName?: string; readonly attributes?: ReadonlyArray<string> };
  };
  const node = described.node;
  if (node?.nodeName?.toUpperCase() !== "INPUT") return "not_specialized";
  const inputType = (getAttr(node.attributes, "type") ?? "text").toLowerCase();
  if (!SPECIALIZED_INPUT_TYPES.has(inputType)) return "not_specialized";
  if (getAttr(node.attributes, "disabled") !== null || getAttr(node.attributes, "readonly") !== null) {
    return "field_mismatch";
  }

  let objectId: string | null = null;
  let effectSent = false;
  try {
    const resolved = (await session.send("DOM.resolveNode", { backendNodeId })) as {
      readonly object?: { readonly objectId?: string };
    };
    objectId = resolved.object?.objectId ?? null;
    if (!objectId) return "unavailable";
    const fn = `function(nextVal) {${OWNER_REALM_VALUE_SOURCE}
      if (!this || this.tagName !== "INPUT") return "not_specialized";
      if (this.disabled || this.readOnly) return "field_mismatch";
      goatCommitValue(this, nextVal);
      return "ok";
    }`;
    effectSent = true;
    const res = (await session.send("Runtime.callFunctionOn", {
      objectId,
      functionDeclaration: fn,
      arguments: [{ value: rawValue.normalize("NFC") }],
      returnByValue: true,
    })) as { readonly result?: { readonly value?: unknown } };
    const status = res.result?.value;
    if (status === "ok" || status === "not_specialized" || status === "field_mismatch") return status;
    return "unknown_after_effect";
  } catch {
    return effectSent ? "unknown_after_effect" : "unavailable";
  } finally {
    if (objectId) {
      await session.send("Runtime.releaseObject", { objectId }).catch(() => undefined);
    }
  }
}
