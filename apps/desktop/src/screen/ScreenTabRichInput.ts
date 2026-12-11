// B6: Rich editor (ProseMirror / Monaco / CodeMirror / ContentEditable) text & IME/NFC dispatch.
// Normalizes text to Unicode NFC and translates \n / \t into real CDP keyDown/keyUp events while
// delivering ordinary and CJK/IME text runs via Input.insertText so editor transactions stay intact.
import type { AutomationReceipt, CdpLease } from "../preview/automation/AutomationPort.ts";

type RichTextRun =
  | { readonly kind: "text"; readonly text: string }
  | { readonly kind: "key"; readonly key: "Enter" | "Tab" };

/** Normalizes input text to Unicode NFC (preventing NFD Korean/accented jamo splits). */
export function normalizeInputText(raw: string): string {
  return raw.normalize("NFC");
}

/**
 * Splits normalized input text into alternating `Input.insertText` runs and real `Enter`/`Tab`
 * key runs so rich editors (ProseMirror, Monaco, CodeMirror, ContentEditable) handle newlines,
 * indentation, and CJK/NFC text without losing characters or breaking cursor state.
 */
export function splitRichTextRuns(raw: string): ReadonlyArray<RichTextRun> {
  const normalized = normalizeInputText(raw).replace(/\r\n?/g, "\n");
  if (normalized.length === 0) return [];
  const runs: RichTextRun[] = [];
  let buf = "";
  const flush = () => {
    if (buf.length > 0) {
      runs.push({ kind: "text", text: buf });
      buf = "";
    }
  };
  for (let i = 0; i < normalized.length; i += 1) {
    const ch = normalized[i];
    if (ch === "\n") {
      flush();
      runs.push({ kind: "key", key: "Enter" });
    } else if (ch === "\t") {
      flush();
      runs.push({ kind: "key", key: "Tab" });
    } else if (ch !== undefined) {
      buf += ch;
    }
  }
  flush();
  return runs;
}

export async function dispatchRichTextSteps<TOutcome extends { readonly kind: string }>(input: {
  readonly lease: CdpLease;
  readonly text: string;
  readonly primaryId: string;
  readonly stepId: (suffix: string) => string;
  readonly sendStep: (
    method: string,
    params: Record<string, unknown>,
    requestId: string,
  ) => Promise<{ readonly receipt: AutomationReceipt } | TOutcome>;
  readonly receiptToOutcome: (receipt: AutomationReceipt) => TOutcome;
}): Promise<TOutcome> {
  const runs = splitRichTextRuns(input.text);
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
    } else if (run.key === "Enter") {
      const down = await input.sendStep(
        "Input.dispatchKeyEvent",
        {
          type: "keyDown",
          key: "Enter",
          code: "Enter",
          windowsVirtualKeyCode: 13,
          nativeVirtualKeyCode: 13,
          text: "\r",
          unmodifiedText: "\r",
        },
        reqId,
      );
      if ("kind" in down) return down;
      if (idx === 0) primaryReceipt = down.receipt;
      const up = await input.sendStep(
        "Input.dispatchKeyEvent",
        {
          type: "keyUp",
          key: "Enter",
          code: "Enter",
          windowsVirtualKeyCode: 13,
          nativeVirtualKeyCode: 13,
        },
        input.stepId(`t${idx}u`),
      );
      if ("kind" in up) return up;
    } else {
      const down = await input.sendStep(
        "Input.dispatchKeyEvent",
        {
          type: "keyDown",
          key: "Tab",
          code: "Tab",
          windowsVirtualKeyCode: 9,
          nativeVirtualKeyCode: 9,
        },
        reqId,
      );
      if ("kind" in down) return down;
      if (idx === 0) primaryReceipt = down.receipt;
      const up = await input.sendStep(
        "Input.dispatchKeyEvent",
        {
          type: "keyUp",
          key: "Tab",
          code: "Tab",
          windowsVirtualKeyCode: 9,
          nativeVirtualKeyCode: 9,
        },
        input.stepId(`t${idx}u`),
      );
      if ("kind" in up) return up;
    }
  }
  if (!primaryReceipt) {
    const fallback = await input.sendStep("Input.insertText", { text: "" }, input.primaryId);
    return "kind" in fallback ? fallback : input.receiptToOutcome(fallback.receipt);
  }
  return input.receiptToOutcome(primaryReceipt);
}
