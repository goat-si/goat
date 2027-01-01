// Writes to a field that run a page script shared with the direct browser engine.
import type { AgentTabRef, AutomationPort, AutomationReceipt } from "../preview/automation/AutomationPort.ts";
import { noteFieldWrite, refuseIfHumanEdited, type FieldNode } from "./ScreenTabHumanEdits.ts";
import { stepRequestId, tapEditingKey } from "./ScreenTabInput.ts";
import { dispatchRichTextSteps, normalizeInputText, splitRichTextRuns } from "./ScreenTabRichInput.ts";
import {
  attachVerification,
  captureActionSnapshot,
  checkPendingDialogOutcome,
  classifyBrowserActionOutcome,
  isRefusal,
  parseTarget,
  receiptToOutcome,
  refused,
  resolveTargetNode,
  type ScreenTabOutcome,
  type ScreenTabTarget,
} from "./ScreenTabVerify.ts";

type SnapshotOptions = NonNullable<Parameters<typeof captureActionSnapshot>[2]>;

export interface FieldWriteInput {
  readonly port: AutomationPort;
  readonly id: string;
  readonly tabRef: AgentTabRef;
  readonly request: Record<string, unknown>;
  readonly deadline: number;
  readonly snapshotOf: (node: FieldNode, before?: Awaited<ReturnType<typeof captureActionSnapshot>>) => SnapshotOptions;
}

const isText = (value: unknown): value is string | undefined => value === undefined || typeof value === "string";

/** The port checks the rest: how many values, and an index only on its own. */
export async function serveSelectOp({ port, id, tabRef, request, deadline, snapshotOf }: FieldWriteInput): Promise<ScreenTabOutcome> {
  const target = parseTarget(request["target"]);
  const { value, label, values, index } = request;
  if (!target || !isText(value) || !isText(label) || (values !== undefined && !Array.isArray(values)) || (index !== undefined && typeof index !== "number")) {
    return refused("params_not_allowed");
  }
  const node = await resolveTargetNode(port, tabRef, target);
  if ("kind" in node) return node;
  const edited = await refuseIfHumanEdited(port, tabRef, node, id);
  if (edited) return edited;
  const before = await captureActionSnapshot(port, tabRef, snapshotOf(node));
  const receipt = await port.selectOption(id, tabRef, node.backendNodeId, {
    ...(value !== undefined ? { value } : {}),
    ...(label !== undefined ? { label } : {}),
    ...(values !== undefined ? { values: values as ReadonlyArray<string> } : {}),
    ...(index !== undefined ? { index } : {}),
    ...(node.frameId !== undefined ? { frameId: node.frameId } : {}),
    deadlineAt: deadline,
  });
  const known = value !== undefined && label === undefined && values === undefined ? value : null;
  const outcome = noteFieldWrite(port, tabRef, node, known, receiptToOutcome(receipt));
  if (outcome.kind !== "ok" || !before) return outcome;
  const after = await captureActionSnapshot(port, tabRef, snapshotOf(node, before));
  return attachVerification(outcome, classifyBrowserActionOutcome("select", before, after));
}

const LOST: ScreenTabOutcome = { kind: "unknown", reason: "lost_channel" };
/** serveTextOp("set") leaves a target that is no plain text field (a code editor, a canvas) to the keyboard. */
export const NOT_A_TEXT_FIELD: ScreenTabOutcome = refused("field_mismatch");

/** What a field holds after a set_value. Only the value that was asked for confirms it. */
export function setValueOutcome(outcome: ScreenTabOutcome, matches: boolean): ScreenTabOutcome {
  if (outcome.kind !== "ok") return outcome;
  const told: ScreenTabOutcome = { ...outcome, value: { matches } };
  return matches ? attachVerification(told, { verdict: "confirmed", evidence: ["observed:value_matches"] }) : told;
}

/** The inputs of one leased write. */
interface LeasedInput {
  readonly click: (target: ScreenTabTarget, node: FieldNode) => Promise<ScreenTabOutcome>;
  readonly send: (method: string, params: Record<string, unknown>, requestId: string) => Promise<{ readonly receipt: AutomationReceipt } | ScreenTabOutcome>;
}

export type WithInput = (work: (input: LeasedInput) => Promise<ScreenTabOutcome>) => Promise<ScreenTabOutcome>;

/** The field a set_value resolved, which a point may name too. Lines and tabs go into an editor as keys. */
interface SetField { readonly node: FieldNode; readonly keys: boolean }

/**
 * Replaces the text of a field, or pastes at the caret. Text goes out only while the clicked field has the focus and, but for
 * a set_value, is no secret. A paste goes to the page as an event first, and only what the page leaves alone is inserted.
 */
export async function serveTextOp(op: "replace" | "paste" | "set", { port, id, tabRef, request }: Omit<FieldWriteInput, "deadline" | "snapshotOf">, withInput: WithInput, set?: SetField): Promise<ScreenTabOutcome> {
  const target = parseTarget(request["target"]);
  const { text: raw, html = false } = request;
  const focused = op === "paste" && request["target"] === undefined;
  if (typeof raw !== "string" || typeof html !== "boolean" || (op === "paste" && raw === "") || (!target && !focused) || (target?.kind === "point" && !set)) return refused("params_not_allowed");
  const text = normalizeInputText(raw).replace(/\r\n?/g, "\n");
  const node = set ? set.node : target ? await resolveTargetNode(port, tabRef, target) : undefined;
  if (node && "kind" in node) return node;
  const edited = set ? null : await refuseIfHumanEdited(port, tabRef, node, id);
  if (edited) return edited;
  const keys = { translateEnter: set?.keys === true, translateTab: set?.keys === true };
  const [run] = splitRichTextRuns(text, keys);
  const first = run?.kind === "text" ? run.text : undefined;
  let barred = "unavailable";
  const step = async (phase: "looks" | "marks" | "paste" | "took"): Promise<string | null> => {
    const answer = await port.fieldStep?.(tabRef, node?.backendNodeId, { op, key: id, phase, text, html, ...(first !== undefined ? { first } : {}), ...(node?.frameId !== undefined ? { frameId: node.frameId } : {}) });
    if (answer === undefined || !isRefusal(answer)) return answer?.said ?? null;
    barred = answer.reason;
    return null;
  };
  const looks = await step("looks");
  if (op === "set" && looks === "field_mismatch") return NOT_A_TEXT_FIELD;
  if (looks !== "ok") return refused(looks === "field_mismatch" || looks === "redaction_refused" ? looks : barred);
  let holds: string | null = null;
  const outcome = await withInput(async ({ click, send }) => {
    let done: ScreenTabOutcome = target && node ? await click(target, node) : { kind: "ok" };
    if (done.kind !== "ok") return done;
    const ready = await step(op === "paste" ? "paste" : "marks");
    // Without a target nothing was clicked.
    if (ready === "focus_mismatch") return refused(target ? ready : "field_mismatch");
    if (ready === "redaction_refused") return { kind: "unknown", reason: ready };
    const insert = op !== "paste" && ready === "ok" ? text : ready?.startsWith("insert\n") ? ready.slice("insert\n".length) : null;
    if (insert === null && ready !== "handled") return LOST;
    if (insert && set?.keys) {
      done = await dispatchRichTextSteps({ text: insert, primaryId: id, stepId: (suffix) => stepRequestId(id, suffix), ...keys, sendStep: send, receiptToOutcome });
      if (done.kind !== "ok") return done;
    } else if (insert !== null) {
      // Some editors cancel an insert of nothing.
      const sent = insert === ""
        ? await tapEditingKey((params, requestId) => send("Input.dispatchKeyEvent", params, requestId), { key: "Backspace", command: "deleteBackward", id, releaseId: stepRequestId(id, "bu") })
        : await send("Input.insertText", { text: insert }, id);
      if ("kind" in sent) return sent;
      done = receiptToOutcome(sent.receipt);
    }
    // A dialog that the input opened holds the page: nothing tells what the field holds.
    const dialog = op === "set" ? await checkPendingDialogOutcome(port, tabRef, done, true) : null;
    if (dialog) return dialog;
    const took = await step("took");
    if (op === "set" && took === "gone") return done;
    if (took !== "ok" && took !== "differs") return LOST;
    if (took === "ok" && op !== "paste") holds = text;
    if (op === "set") return setValueOutcome(done, took === "ok");
    return took === "ok" || done.kind !== "ok" ? done : { ...done, value: { matches: false } };
  });
  return noteFieldWrite(port, tabRef, node, holds, outcome);
}
