import { deadlineClock } from "./AutomationPort.ts";
import { isolatedWorld, readTopFrameId, resolveInWorld, type Send } from "./AutomationPortShared.ts";
import { probeClickTargetAcrossFrames, scrollClearOfStickyInIsolatedWorld, type FrameSendLookup } from "./ClickTargetProbe.ts";
import { OWNER_REALM_VALUE_SOURCE } from "./OwnerRealmValue.ts";

export interface FileChooserSession {
  readonly isDestroyed: () => boolean;
  readonly isDevToolsOpened: () => boolean;
  readonly send: (method: string, params?: Record<string, unknown>) => Promise<unknown>;
  readonly chooserSessionId?: () => string | undefined;
  readonly sendMain?: (method: string, params?: Record<string, unknown>) => Promise<unknown>;
  /** Unconditional cleanup sender (even after losing tab control) to release mouse buttons and disarm chooser interception. */
  readonly letGo?: { readonly send: (method: string, params?: Record<string, unknown>) => Promise<unknown>; readonly sendMain: (method: string, params?: Record<string, unknown>) => Promise<unknown> };
  readonly onMessage?: (listener: (event: unknown, method: string, params: unknown, sessionId?: string) => void) => void;
  readonly offMessage?: (listener: (event: unknown, method: string, params: unknown, sessionId?: string) => void) => void;
  readonly runAsAgentInput?: <T>(opts: { readonly kind: "pointer" | "key"; readonly presses?: boolean }, fn: () => Promise<T>) => Promise<T>;
}

export type EditableInputKind = "specialized" | "rich_editor" | "native_textarea" | "native_input" | "canvas";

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
const DROP_TIMEOUT_MS = 3_000;
const DROP_WORLD_NAME = "goat2-file-drop";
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

interface ChooserEvent {
  readonly backendNodeId?: number;
  readonly mode?: string;
}

function readChooserEvent({ backendNodeId, mode }: { readonly backendNodeId?: unknown; readonly mode?: unknown }): ChooserEvent {
  return {
    ...(typeof backendNodeId === "number" && Number.isInteger(backendNodeId) && backendNodeId > 0 ? { backendNodeId } : {}),
    ...(typeof mode === "string" ? { mode } : {}),
  };
}

const FILE_HOLDER_SOURCE = `function() {
  const holder = this.ownerDocument.createElement("input");
  holder.type = "file";
  holder.multiple = true;
  return holder;
}`;

// Answers whether the element, or one around it below the body, took the files. Many pages cancel every drop on the body,
// the document or the window only to keep the browser from opening the file.
const DROP_SOURCE = `function(holder, end) {
  const body = this.ownerDocument.body;
  // A page that stood still may run this long after it was sent.
  const canTake = () => this.isConnected && this.ownerDocument.defaultView && Date.now() < end;
  if (!canTake()) return false;
  let outer = null;
  let up = this;
  for (; up && up !== body; up = up.parentElement ?? up.getRootNode().host) outer = up;
  if (!up || !outer) return false;
  const box = this.getBoundingClientRect();
  const at = { clientX: box.x + box.width / 2, clientY: box.y + box.height / 2 };
  const send = (type, files) => {
    const dataTransfer = new DataTransfer();
    for (const file of files) dataTransfer.items.add(file);
    const event = new DragEvent(type, { bubbles: true, cancelable: true, composed: true, dataTransfer, ...at });
    let before = null;
    let after = null;
    const enter = () => { before = event.defaultPrevented; };
    const leave = () => { after = event.defaultPrevented; };
    outer.addEventListener(type, enter, true);
    outer.addEventListener(type, leave);
    this.dispatchEvent(event);
    outer.removeEventListener(type, enter, true);
    outer.removeEventListener(type, leave);
    return before === false && (after ?? event.defaultPrevented);
  };
  const files = [...holder.files];
  // Before the drop the page gets empty files that carry only the types.
  const types = files.map((file) => new File([], "", { type: file.type }));
  send("dragenter", types);
  if (send("dragover", types) && canTake()) return send("drop", files);
  send("dragleave", types);
  return false;
}`;

/**
 * Drops the files on an element the page made a drop zone, and answers whether it took them in time. The events come
 * from a script: a real file drop that nothing takes would open the file in the tab.
 */
async function dropOnZone(send: Send, zone: string, files: ReadonlyArray<string>, msLeft: () => number): Promise<boolean> {
  const made = (await send("Runtime.callFunctionOn", { objectId: zone, functionDeclaration: FILE_HOLDER_SOURCE })) as {
    readonly result?: { readonly objectId?: string };
  } | null;
  const objectId = made?.result?.objectId;
  if (!objectId) return false;
  try {
    await send("DOM.setFileInputFiles", { objectId, files: [...files] });
    if (msLeft() <= 0) return false;
    const reply = (await send("Runtime.callFunctionOn", {
      objectId: zone,
      functionDeclaration: DROP_SOURCE,
      arguments: [{ objectId }, { value: Date.now() + msLeft() }],
      returnByValue: true,
    })) as { readonly result?: { readonly value?: unknown } } | null;
    return reply?.result?.value === true;
  } finally {
    await send("Runtime.releaseObject", { objectId }).catch(() => undefined);
  }
}

async function dropWithin(send: Send, zone: string, files: ReadonlyArray<string>, timeoutMs: number): Promise<boolean> {
  if (timeoutMs <= 0) return false;
  const end = deadlineClock() + timeoutMs;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const late = new Promise<false>((resolve) => {
    timer = setTimeout(() => resolve(false), timeoutMs);
  });
  return Promise.race([dropOnZone(send, zone, files, () => end - deadlineClock()), late]).finally(() => clearTimeout(timer));
}

async function resolveDropZone(send: Send, backendNodeId: number, triggerFrameId: string | undefined): Promise<string | null> {
  const frameId = triggerFrameId ?? (await readTopFrameId(send));
  const world = frameId === null ? null : await isolatedWorld(send, frameId, DROP_WORLD_NAME);
  return world === null ? null : await resolveInWorld(send, backendNodeId, world);
}

/** Any failure after the trigger click starts returns `"unknown_after_effect"` so callers never claim `nothingSent: true`. */
export async function uploadViaFileChooserIntercept(
  session: FileChooserSession,
  triggerBackendNodeId: number,
  files: ReadonlyArray<string>,
  options?: {
    readonly tabId?: string;
    readonly triggerFrameId?: string;
    readonly deadlineAt?: number;
    readonly directory?: boolean;
    readonly sendForFrame?: FrameSendLookup;
  },
): Promise<FileUploadStatus> {
  if (!session.onMessage || !session.offMessage) return "field_mismatch";
  const tabKey = options?.tabId ?? "__default__";
  const triggerFrameId = options?.triggerFrameId;
  const deadlineAt = options?.deadlineAt;
  const mainSend = session.sendMain ?? session.send;

  return await withTabChooserLock(tabKey, async () => {
    const timeLeft = (limit: number): number => (deadlineAt === undefined ? limit : Math.max(0, Math.min(limit, deadlineAt - deadlineClock())));
    if (timeLeft(FILE_CHOOSER_TIMEOUT_MS) <= 0) return "expired";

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
      // Styled upload buttons often sit under a transparent <input type="file"> inside the same control.
      const state = await probeClickTargetAcrossFrames(sendFor, { backendNodeId: triggerBackendNodeId, ...inFrame }, point, { fileInput: true });
      return state === "via_label" ? "occluded" : state;
    };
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
      const done = resolveChooser;
      resolveChooser = null;
      done(readChooserEvent(p));
    };

    session.onMessage?.(onMessage);
    let timer: ReturnType<typeof setTimeout> | undefined;
    // A failed or timed-out arm may still have taken effect, so every target is noted before it is armed.
    const armed: Array<FileChooserSession["send"]> = [];
    let effectSent = false;
    let expired = false;
    // Files go to a main-frame trigger on mainSend, which works before observe(), and to a frame on its own session.
    const deliver = triggerFrameId ? session.send : mainSend;
    let zone: string | null = null;
    try {
      // Named before the click, so a document the click brings in never gets the files. A folder cannot be dropped by script.
      if (options?.directory !== true) zone = await resolveDropZone(deliver, triggerBackendNodeId, triggerFrameId).catch(() => null);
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
      if (!opened) {
        if (zone === null || armedSession !== session.chooserSessionId?.()) return "unknown_after_effect";
        return (await dropWithin(deliver, zone, files, timeLeft(DROP_TIMEOUT_MS))) ? "ok" : "unknown_after_effect";
      }
      if (opened.backendNodeId === undefined) return "unknown_after_effect";
      if (files.length > 1 && opened.mode !== "selectMultiple") return "unknown_after_effect";

      if (armedSession !== session.chooserSessionId?.()) return "unknown_after_effect";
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
      if (zone !== null) void deliver("Runtime.releaseObject", { objectId: zone }).catch(() => undefined);
      for (const send of armed) {
        if (session.isDestroyed() || session.isDevToolsOpened()) break;
        await send("Page.setInterceptFileChooserDialog", { enabled: false }).catch(() => undefined);
      }
    }
  });
}

const RICH_EDITOR_SELECTOR =
  ".ProseMirror,.monaco-editor,.cm-editor,.ace_editor,[data-lexical-editor],[data-slate-editor],.DraftEditor-root,.ql-editor";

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
      if (tag === "CANVAS") return "canvas"; if (tag === "IFRAME" || tag.includes("-") || el.ownerDocument?.designMode === "on") return "native_input";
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
      val === "native_input" || val === "canvas" ||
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
  // A number is typed with keys, but one its field cannot read would only empty the field.
  const typed = inputType === "number";
  if (!typed && !SPECIALIZED_INPUT_TYPES.has(inputType)) return "not_specialized";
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
    const fn = `function(nextVal, typed) {${OWNER_REALM_VALUE_SOURCE}
      if (!this || this.tagName !== "INPUT") return "not_specialized";
      if (this.disabled || this.readOnly) return "field_mismatch";
      // The field empties itself on a value it cannot read. A detached field of its type tells first (set_value_by_id.js).
      if (nextVal.trim() !== "") {
        const trial = this.ownerDocument.createElement("input");
        trial.type = this.type;
        trial.value = nextVal;
        if (trial.value === "") return "field_mismatch";
      }
      if (typed) return "not_specialized";
      goatCommitValue(this, nextVal);
      return "ok";
    }`;
    effectSent = !typed;
    const res = (await session.send("Runtime.callFunctionOn", {
      objectId,
      functionDeclaration: fn,
      arguments: [{ value: rawValue.normalize("NFC") }, { value: typed }],
      returnByValue: true,
    })) as { readonly result?: { readonly value?: unknown } };
    const status = res.result?.value;
    if (status === "ok" || status === "not_specialized" || status === "field_mismatch") return status;
    return effectSent ? "unknown_after_effect" : "unavailable";
  } catch {
    return effectSent ? "unknown_after_effect" : "unavailable";
  } finally {
    if (objectId) {
      await session.send("Runtime.releaseObject", { objectId }).catch(() => undefined);
    }
  }
}
