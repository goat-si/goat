// B6: Deterministic Page.fileChooserOpened interception for non-input file upload triggers,
// editable target classification, and owner-realm specialized <input> value setting.

export interface FileChooserSession {
  readonly isDestroyed: () => boolean;
  readonly isDevToolsOpened: () => boolean;
  readonly send: (method: string, params?: Record<string, unknown>) => Promise<unknown>;
  /** Always sends to the top-level WebContents CDP target (for Page.setInterceptFileChooserDialog & viewport mouse events). */
  readonly sendMain?: (method: string, params?: Record<string, unknown>) => Promise<unknown>;
  readonly onMessage?: (listener: (event: unknown, method: string, params: unknown, sessionId?: string) => void) => void;
  readonly offMessage?: (listener: (event: unknown, method: string, params: unknown, sessionId?: string) => void) => void;
  readonly runAsAgentInput?: <T>(opts: { readonly kind: "pointer" | "key" }, fn: () => Promise<T>) => Promise<T>;
}

export type EditableInputKind = "specialized" | "rich_editor" | "native_textarea" | "native_input";

const FILE_CHOOSER_TIMEOUT_MS = 3_000;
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

/**
 * Deterministically triggers a non-`<input type="file">` upload control (button, label, dropzone)
 * by arming `Page.setInterceptFileChooserDialog({ enabled: true })` on the top-level target,
 * clicking the trigger's viewport center (wrapped in agent-input suppression), verifying the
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
  },
): Promise<"ok" | "field_mismatch" | "params_not_allowed" | "unavailable" | "unknown_after_effect"> {
  if (!session.onMessage || !session.offMessage) return "field_mismatch";
  const tabKey = options?.tabId ?? "__default__";
  const triggerFrameId = options?.triggerFrameId;
  const deadlineAt = options?.deadlineAt;
  const mainSend = session.sendMain ?? session.send;

  return await withTabChooserLock(tabKey, async () => {
    const remaining = deadlineAt !== undefined ? Math.max(0, deadlineAt - Date.now()) : FILE_CHOOSER_TIMEOUT_MS;
    const waitMs = Math.min(FILE_CHOOSER_TIMEOUT_MS, remaining);
    if (waitMs <= 0) return "unavailable";

    // When targeting the main frame, read its live frameId up front so we reject cross-frame chooser redirection.
    let expectedMainFrameId: string | undefined;
    if (!triggerFrameId) {
      const tree = (await mainSend("Page.getFrameTree", {}).catch(() => null)) as {
        readonly frameTree?: { readonly frame?: { readonly id?: string } };
      } | null;
      const fid = tree?.frameTree?.frame?.id;
      if (typeof fid === "string" && fid.length > 0) expectedMainFrameId = fid;
    }

    await session.send("DOM.scrollIntoViewIfNeeded", { backendNodeId: triggerBackendNodeId }).catch(() => undefined);
    let center: { readonly x: number; readonly y: number } | null = null;
    const quadsRes = (await session.send("DOM.getContentQuads", { backendNodeId: triggerBackendNodeId }).catch(() => null)) as {
      readonly quads?: ReadonlyArray<unknown>;
    } | null;
    if (Array.isArray(quadsRes?.quads) && quadsRes.quads.length > 0) {
      center = quadCenter(quadsRes.quads[0]);
    }
    if (!center) {
      const boxRes = (await session.send("DOM.getBoxModel", { backendNodeId: triggerBackendNodeId }).catch(() => null)) as {
        readonly model?: { readonly content?: unknown };
      } | null;
      center = quadCenter(boxRes?.model?.content);
    }
    if (!center) return "field_mismatch";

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

    const onMessage = (_event: unknown, method: string, params: unknown, msgSessionId?: string): void => {
      if (method !== "Page.fileChooserOpened" || !resolveChooser) return;
      const p = (params ?? {}) as { frameId?: unknown; backendNodeId?: unknown; mode?: unknown };
      const frameId = typeof p.frameId === "string" && p.frameId.length > 0 ? p.frameId : undefined;
      // Enforce same-frame confinement: reject chooser events from another session or frame.
      if (triggerFrameId) {
        if (!frameId || frameId !== triggerFrameId) return;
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
    let armed = false;
    let effectSent = false;
    try {
      await mainSend("Page.setInterceptFileChooserDialog", { enabled: true });
      armed = true;
      const clickCenter = center;
      const doClick = async (): Promise<void> => {
        effectSent = true;
        await mainSend("Input.dispatchMouseEvent", { type: "mouseMoved", x: clickCenter.x, y: clickCenter.y });
        await mainSend("Input.dispatchMouseEvent", {
          type: "mousePressed",
          x: clickCenter.x,
          y: clickCenter.y,
          button: "left",
          clickCount: 1,
        });
        await mainSend("Input.dispatchMouseEvent", {
          type: "mouseReleased",
          x: clickCenter.x,
          y: clickCenter.y,
          button: "left",
          clickCount: 1,
        });
      };
      if (session.runAsAgentInput) {
        await session.runAsAgentInput({ kind: "pointer" }, doClick);
      } else {
        await doClick();
      }

      const opened = await Promise.race([
        chooserPromise,
        new Promise<null>((resolve) => {
          timer = setTimeout(() => resolve(null), waitMs);
        }),
      ]);
      // Any post-click failure must report unknown_after_effect so callers never claim nothingSent: true.
      if (!opened || opened.backendNodeId === undefined) return "unknown_after_effect";
      if (files.length > 1 && opened.mode !== "selectMultiple") return "unknown_after_effect";

      // Deliver on mainSend for main-frame triggers (works before observe()) or frame-bound session.send for OOPIFs.
      const deliver = triggerFrameId ? session.send : mainSend;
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
      if (armed && !session.isDestroyed() && !session.isDevToolsOpened()) {
        await mainSend("Page.setInterceptFileChooserDialog", { enabled: false }).catch(() => undefined);
      }
    }
  });
}

/**
 * Read-only editable target classification (zero mutation, zero ledger reservation).
 * Distinguishes specialized HTML inputs (`date`/`time`/`color`/`range`/etc.), rich editors
 * (`contenteditable`, ProseMirror, Monaco, CodeMirror), native `<textarea>`, and native `<input>`.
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
        if (SPECIALIZED_INPUT_TYPES.has(inputType)) {
          if (getAttr(node.attributes, "disabled") !== null || getAttr(node.attributes, "readonly") !== null) {
            return "field_mismatch";
          }
          return "specialized";
        }
        return "native_input";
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
        .send("Runtime.evaluate", { expression: "document.activeElement", returnByValue: false })
        .catch(() => null)) as { readonly result?: { readonly objectId?: string } } | null;
      objectId = evalRes?.result?.objectId ?? null;
    }
    if (!objectId) return "native_input";
    const fn = `function() {
      const el = this;
      if (!el || el.nodeType !== 1) return "native_input";
      const tag = (el.tagName || "").toUpperCase();
      if (el.isContentEditable) return "rich_editor";
      if (typeof el.closest === "function" && el.closest(".ProseMirror,.monaco-editor,.cm-editor")) return "rich_editor";
      if (tag === "TEXTAREA") return "native_textarea";
      if (tag === "INPUT") {
        const t = (el.type || "text").toLowerCase();
        if (t === "date" || t === "time" || t === "datetime-local" || t === "month" || t === "week" || t === "color" || t === "range") {
          return (el.disabled || el.readOnly) ? "field_mismatch" : "specialized";
        }
      }
      return "native_input";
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
    const fn = `function(nextVal) {
      if (!this || this.tagName !== "INPUT") return "not_specialized";
      if (this.disabled || this.readOnly) return "field_mismatch";
      const win = this.ownerDocument && this.ownerDocument.defaultView;
      const ctor = (win && win.HTMLInputElement) || HTMLInputElement;
      const desc = Object.getOwnPropertyDescriptor(ctor.prototype, "value");
      if (!desc || typeof desc.set !== "function") return "unavailable";
      const prev = this.value;
      desc.set.call(this, nextVal);
      const tracker = this._valueTracker;
      if (tracker && typeof tracker.setValue === "function") tracker.setValue(prev);
      this.dispatchEvent(new Event("input", { bubbles: true, composed: true }));
      this.dispatchEvent(new Event("change", { bubbles: true, composed: true }));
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
