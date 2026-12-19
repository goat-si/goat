const MAX_VIRTUAL_PASTE_BYTES = 512 * 1024;
const MAX_SHADOW_DESCENT_DEPTH = 32;

export interface VirtualClipboardPasteInput {
  readonly text: string;
  readonly html?: string;
  readonly frameId?: string;
}

export interface VirtualClipboardPasteResult {
  readonly dispatched: boolean;
  readonly handledByPage: boolean;
  readonly insertedFallback: boolean;
  readonly targetTag: string | null;
  readonly inShadowDom: boolean;
}

/**
 * Builds an in-frame script that locates the deepest active element across open Shadow DOM
 * boundaries (up to 32 levels), constructs a synthetic `ClipboardEvent("paste")` backed by a
 * virtual `DataTransfer` (never touching the host OS clipboard), and returns whether the page
 * handled it or requires fallback text insertion.
 */
export function buildVirtualClipboardPasteExpression(text: string, html?: string): string {
  const payloadJson = JSON.stringify({ text, html: html ?? null, maxDepth: MAX_SHADOW_DESCENT_DEPTH });
  return `(() => {
    const payload = ${payloadJson};
    let active = document.activeElement;
    let depth = 0;
    let inShadowDom = false;
    while (active && active.shadowRoot && active.shadowRoot.activeElement && depth < payload.maxDepth) {
      active = active.shadowRoot.activeElement;
      depth += 1;
      inShadowDom = true;
    }
    const target = active || document.body || document.documentElement;
    if (!target) {
      return { dispatched: false, handledByPage: false, insertedFallback: false, targetTag: null, inShadowDom };
    }
    let dt = null;
    try {
      dt = new DataTransfer();
      dt.setData("text/plain", payload.text);
      if (typeof payload.html === "string") {
        dt.setData("text/html", payload.html);
      }
    } catch {
      dt = null;
    }
    let event;
    try {
      event = new ClipboardEvent("paste", {
        bubbles: true,
        cancelable: true,
        composed: true,
        ...(dt ? { clipboardData: dt } : {}),
      });
    } catch {
      event = new Event("paste", { bubbles: true, cancelable: true, composed: true });
    }
    if (dt && !event.clipboardData) {
      try {
        Object.defineProperty(event, "clipboardData", { value: dt, configurable: true });
      } catch {}
    }
    const notCanceled = target.dispatchEvent(event);
    const handledByPage = !notCanceled;
    let insertedFallback = false;
    if (!handledByPage) {
      const tag = String(target.tagName || "").toUpperCase();
      if ((tag === "INPUT" || tag === "TEXTAREA") && !target.readOnly && !target.disabled) {
        const start = typeof target.selectionStart === "number" ? target.selectionStart : target.value.length;
        const end = typeof target.selectionEnd === "number" ? target.selectionEnd : target.value.length;
        target.setRangeText(payload.text, start, end, "end");
        target.dispatchEvent(new InputEvent("input", { bubbles: true, composed: true, inputType: "insertFromPaste", data: payload.text }));
        insertedFallback = true;
      } else if (target.isContentEditable) {
        try {
          insertedFallback = document.execCommand("insertText", false, payload.text);
        } catch {
          insertedFallback = false;
        }
      }
    }
    return {
      dispatched: true,
      handledByPage,
      insertedFallback,
      targetTag: typeof target.tagName === "string" ? target.tagName.toLowerCase() : null,
      inShadowDom,
    };
  })()`;
}

export interface OopifClipboardSender {
  sendForFrame(method: string, params?: Record<string, unknown>, frameId?: string): Promise<unknown>;
}

/**
 * Pastes text/HTML into the focused element across Shadow DOM and OOPIF boundaries using a
 * virtual `ClipboardEvent("paste")` + `DataTransfer` (and `Input.insertText` fallback if needed),
 * strictly isolated from the host OS clipboard.
 */
export async function dispatchVirtualClipboardPaste(
  sender: OopifClipboardSender,
  input: VirtualClipboardPasteInput,
): Promise<VirtualClipboardPasteResult> {
  if (typeof input.text !== "string") {
    throw new Error("virtual clipboard paste requires string text");
  }
  const totalBytes =
    Buffer.byteLength(input.text, "utf8") + (input.html !== undefined ? Buffer.byteLength(input.html, "utf8") : 0);
  if (totalBytes > MAX_VIRTUAL_PASTE_BYTES) {
    throw new Error(`virtual clipboard paste exceeds ${MAX_VIRTUAL_PASTE_BYTES} byte cap`);
  }
  const expression = buildVirtualClipboardPasteExpression(input.text, input.html);
  const evalRes = (await sender.sendForFrame(
    "Runtime.evaluate",
    { expression, returnByValue: true, awaitPromise: false, userGesture: true },
    input.frameId,
  )) as {
    readonly result?: { readonly value?: VirtualClipboardPasteResult };
  };
  const outcome: VirtualClipboardPasteResult = evalRes.result?.value ?? {
    dispatched: false,
    handledByPage: false,
    insertedFallback: false,
    targetTag: null,
    inShadowDom: false,
  };
  if (outcome.dispatched && !outcome.handledByPage && !outcome.insertedFallback && input.text.length > 0) {
    await sender.sendForFrame("Input.insertText", { text: input.text }, input.frameId);
    return { ...outcome, insertedFallback: true };
  }
  return outcome;
}
