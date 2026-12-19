// B6: Rich editor (ProseMirror / Monaco / CodeMirror / ContentEditable) & IME / NFC input helpers.
// Normalizes text to Unicode NFC and partitions control characters into real CDP key events only
// when targeting rich editors (or Enter on textareas), avoiding Tab focus jumps or form submission
// on standard <input>/<textarea> controls.
import type { AutomationReceipt } from "../preview/automation/AutomationPort.ts";
export {
  buildVirtualClipboardPasteExpression,
  dispatchVirtualClipboardPaste,
  type OopifClipboardSender,
  type VirtualClipboardPasteInput,
  type VirtualClipboardPasteResult,
} from "../preview/automation/virtualClipboardPaste.ts";

export type RichTextStep =
  | { readonly kind: "text"; readonly text: string }
  | { readonly kind: "key"; readonly key: "Enter" | "Tab" };

export interface RichTextSplitOptions {
  readonly translateEnter?: boolean;
  readonly translateTab?: boolean;
}

/** Normalizes input text to Unicode NFC so decomposed CJK/Hangul (NFD) never splits across input events. */
export function normalizeInputText(raw: string): string {
  return raw.normalize("NFC");
}

/**
 * Splits NFC-normalized text into contiguous text runs plus optional real `Enter`/`Tab` key steps.
 * Converts `\r\n` and `\r` to `\n` before splitting.
 */
export function splitRichTextRuns(raw: string, opts?: RichTextSplitOptions): ReadonlyArray<RichTextStep> {
  const translateEnter = opts?.translateEnter === true;
  const translateTab = opts?.translateTab === true;
  const normalized = normalizeInputText(raw).replace(/\r\n/g, "\n").replace(/\r/g, "\n");
  if (!translateEnter && !translateTab) {
    return normalized.length > 0 ? [{ kind: "text", text: normalized }] : [];
  }
  const steps: RichTextStep[] = [];
  let buf: string[] = [];
  const flush = (): void => {
    if (buf.length > 0) {
      steps.push({ kind: "text", text: buf.join("") });
      buf = [];
    }
  };
  for (let i = 0; i < normalized.length; i += 1) {
    const ch = normalized.charAt(i);
    if (ch === "\n" && translateEnter) {
      flush();
      steps.push({ kind: "key", key: "Enter" });
    } else if (ch === "\t" && translateTab) {
      flush();
      steps.push({ kind: "key", key: "Tab" });
    } else {
      buf.push(ch);
    }
  }
  flush();
  return steps;
}

type RichTextKey = Extract<RichTextStep, { readonly kind: "key" }>["key"];

/** The CDP key events of a key step: Enter is a keyDown carrying "\r" so editors insert a line break, Tab a rawKeyDown. */
const RICH_TEXT_KEY_EVENTS: Readonly<Record<RichTextKey, { readonly down: Record<string, unknown>; readonly up: Record<string, unknown> }>> = {
  Enter: {
    down: { type: "keyDown", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, nativeVirtualKeyCode: 13, text: "\r", unmodifiedText: "\r" },
    up: { type: "keyUp", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, nativeVirtualKeyCode: 13 },
  },
  Tab: {
    down: { type: "rawKeyDown", key: "Tab", code: "Tab", windowsVirtualKeyCode: 9, nativeVirtualKeyCode: 9 },
    up: { type: "keyUp", key: "Tab", code: "Tab", windowsVirtualKeyCode: 9, nativeVirtualKeyCode: 9 },
  },
};

export async function dispatchRichTextSteps<TOutcome extends { readonly kind: string }>(input: {
  readonly text: string;
  readonly primaryId: string;
  readonly stepId: (suffix: string) => string;
  readonly translateEnter?: boolean;
  readonly translateTab?: boolean;
  readonly sendStep: (
    method: string,
    params: Record<string, unknown>,
    requestId: string,
  ) => Promise<{ readonly receipt: AutomationReceipt } | TOutcome>;
  readonly receiptToOutcome: (receipt: AutomationReceipt) => TOutcome;
}): Promise<TOutcome> {
  const runs = splitRichTextRuns(input.text, {
    ...(input.translateEnter !== undefined ? { translateEnter: input.translateEnter } : {}),
    ...(input.translateTab !== undefined ? { translateTab: input.translateTab } : {}),
  });
  if (runs.length === 0) {
    const empty = await input.sendStep("Input.insertText", { text: "" }, input.primaryId);
    return "kind" in empty ? empty : input.receiptToOutcome(empty.receipt);
  }
  let primaryReceipt: AutomationReceipt | undefined;
  for (let idx = 0; idx < runs.length; idx += 1) {
    const run = runs[idx];
    if (!run) continue;
    const reqId = idx === 0 ? input.primaryId : input.stepId(`t${idx}`);
    if (run.kind === "text") {
      const inserted = await input.sendStep("Input.insertText", { text: run.text }, reqId);
      if ("kind" in inserted) return inserted;
      if (idx === 0) primaryReceipt = inserted.receipt;
    } else {
      const events = RICH_TEXT_KEY_EVENTS[run.key];
      const down = await input.sendStep("Input.dispatchKeyEvent", { ...events.down }, reqId);
      if ("kind" in down) return down;
      if (idx === 0) primaryReceipt = down.receipt;
      const up = await input.sendStep("Input.dispatchKeyEvent", { ...events.up }, input.stepId(`t${idx}u`));
      if ("kind" in up) return up;
    }
  }
  if (primaryReceipt) return input.receiptToOutcome(primaryReceipt);
  const fallback = await input.sendStep("Input.insertText", { text: "" }, input.primaryId);
  return "kind" in fallback ? fallback : input.receiptToOutcome(fallback.receipt);
}
