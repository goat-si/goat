// B6: Deterministic Page.fileChooserOpened interception for non-input file upload triggers
// and owner-realm specialized <input> value setting (date/time/datetime-local/month/week/color/range).

export interface FileChooserSession {
  readonly isDestroyed: () => boolean;
  readonly isDevToolsOpened: () => boolean;
  readonly send: (method: string, params?: Record<string, unknown>) => Promise<unknown>;
  readonly onMessage?: (listener: (event: unknown, method: string, params: unknown, sessionId?: string) => void) => void;
  readonly offMessage?: (listener: (event: unknown, method: string, params: unknown, sessionId?: string) => void) => void;
  readonly sendForFrame?: (method: string, params?: Record<string, unknown>, targetFrameId?: string) => Promise<unknown>;
}

const FILE_CHOOSER_TIMEOUT_MS = 3_000;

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

/**
 * Deterministically triggers a non-`<input type="file">` upload control (button, label, dropzone)
 * by arming `Page.setInterceptFileChooserDialog({ enabled: true })`, clicking the trigger's viewport
 * center, capturing `Page.fileChooserOpened`, validating `mode`, and delivering `files` via
 * `DOM.setFileInputFiles`. Always disarms interception in `finally`.
 */
export async function uploadViaFileChooserIntercept(
  session: FileChooserSession,
  triggerBackendNodeId: number,
  files: ReadonlyArray<string>,
  deadlineAt?: number,
): Promise<"ok" | "field_mismatch" | "params_not_allowed" | "unavailable"> {
  if (!session.onMessage || !session.offMessage) return "field_mismatch";
  const remaining = deadlineAt !== undefined ? Math.max(0, deadlineAt - Date.now()) : FILE_CHOOSER_TIMEOUT_MS;
  const waitMs = Math.min(FILE_CHOOSER_TIMEOUT_MS, remaining);
  if (waitMs <= 0) return "unavailable";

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
    readonly backendNodeId?: number;
    readonly mode?: string;
  }

  let resolveChooser: ((ev: ChooserEvent | null) => void) | null = null;
  const chooserPromise = new Promise<ChooserEvent | null>((resolve) => {
    resolveChooser = resolve;
  });

  const onMessage = (_event: unknown, method: string, params: unknown): void => {
    if (method !== "Page.fileChooserOpened" || !resolveChooser) return;
    const p = (params ?? {}) as { frameId?: unknown; backendNodeId?: unknown; mode?: unknown };
    const ev: ChooserEvent = {
      ...(typeof p.frameId === "string" && p.frameId.length > 0 ? { frameId: p.frameId } : {}),
      ...(typeof p.backendNodeId === "number" && Number.isInteger(p.backendNodeId) && p.backendNodeId > 0
        ? { backendNodeId: p.backendNodeId }
        : {}),
      ...(typeof p.mode === "string" ? { mode: p.mode } : {}),
    };
    const done = resolveChooser;
    resolveChooser = null;
    done(ev);
  };

  session.onMessage(onMessage);
  let timer: ReturnType<typeof setTimeout> | undefined;
  let armed = false;
  try {
    await session.send("Page.setInterceptFileChooserDialog", { enabled: true });
    armed = true;
    await session.send("Input.dispatchMouseEvent", { type: "mouseMoved", x: center.x, y: center.y });
    await session.send("Input.dispatchMouseEvent", {
      type: "mousePressed",
      x: center.x,
      y: center.y,
      button: "left",
      clickCount: 1,
    });
    await session.send("Input.dispatchMouseEvent", {
      type: "mouseReleased",
      x: center.x,
      y: center.y,
      button: "left",
      clickCount: 1,
    });

    const opened = await Promise.race([
      chooserPromise,
      new Promise<null>((resolve) => {
        timer = setTimeout(() => resolve(null), waitMs);
      }),
    ]);
    if (!opened || opened.backendNodeId === undefined) return "field_mismatch";
    if (files.length > 1 && opened.mode !== "selectMultiple") return "params_not_allowed";

    const sendForFrame = session.sendForFrame;
    const deliver = sendForFrame
      ? (method: string, params: Record<string, unknown>) => sendForFrame(method, params, opened.frameId)
      : session.send;
    await deliver("DOM.setFileInputFiles", {
      backendNodeId: opened.backendNodeId,
      files: [...files],
    });
    return "ok";
  } catch {
    return "unavailable";
  } finally {
    if (timer !== undefined) clearTimeout(timer);
    resolveChooser = null;
    session.offMessage(onMessage);
    if (armed && !session.isDestroyed() && !session.isDevToolsOpened()) {
      await session.send("Page.setInterceptFileChooserDialog", { enabled: false }).catch(() => undefined);
    }
  }
}

/**
 * Sets specialized non-text HTML `<input>` values (`date`, `time`, `datetime-local`, `month`, `week`,
 * `color`, `range`) via the element's owner-realm `HTMLInputElement.prototype` value setter, resetting
 * React's `_valueTracker` and dispatching composed `input`/`change` events.
 * Returns `"not_specialized"` for ordinary text inputs, `<textarea>`, and `contenteditable` editors.
 */
export async function setSpecializedInputViaCdp(
  session: FileChooserSession,
  backendNodeId: number,
  rawValue: string,
): Promise<"ok" | "not_specialized" | "field_mismatch" | "unavailable"> {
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
    const res = (await session.send("Runtime.callFunctionOn", {
      objectId,
      functionDeclaration: fn,
      arguments: [{ value: rawValue.normalize("NFC") }],
      returnByValue: true,
    })) as { readonly result?: { readonly value?: unknown } };
    const status = res.result?.value;
    if (status === "ok" || status === "not_specialized" || status === "field_mismatch") return status;
    return "unavailable";
  } finally {
    if (objectId) {
      await session.send("Runtime.releaseObject", { objectId }).catch(() => undefined);
    }
  }
}
