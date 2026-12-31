// Writes to a field that run a page script shared with the direct browser engine.
import type { AgentTabRef, AutomationPort, AutomationReceipt } from "../preview/automation/AutomationPort.ts";
import { noteFieldWrite, refuseIfHumanEdited, type FieldNode } from "./ScreenTabHumanEdits.ts";
import { stepRequestId, tapEditingKey } from "./ScreenTabInput.ts";
import { normalizeInputText } from "./ScreenTabRichInput.ts";
import {
  attachVerification,
  captureActionSnapshot,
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

/** The inputs of one leased write. */
interface LeasedInput {
  readonly click: (target: ScreenTabTarget, node: FieldNode) => Promise<ScreenTabOutcome>;
  readonly send: (method: string, params: Record<string, unknown>, requestId: string) => Promise<{ readonly receipt: AutomationReceipt } | ScreenTabOutcome>;
}

/** Replaces the text of a field with one insert. Text goes out only while the clicked field has the focus and is no secret. */
export async function serveReplaceOp(
  { port, id, tabRef, request }: Omit<FieldWriteInput, "deadline" | "snapshotOf">,
  raw: string,
  withInput: (work: (input: LeasedInput) => Promise<ScreenTabOutcome>) => Promise<ScreenTabOutcome>,
): Promise<ScreenTabOutcome> {
  const target = parseTarget(request["target"]);
  if (!target || target.kind === "point") return refused("params_not_allowed");
  const text = normalizeInputText(raw).replace(/\r\n?/g, "\n");
  const node = await resolveTargetNode(port, tabRef, target);
  if ("kind" in node) return node;
  const edited = await refuseIfHumanEdited(port, tabRef, node, id);
  if (edited) return edited;
  let barred = "unavailable";
  const step = async (phase: "looks" | "marks" | "took"): Promise<string | null> => {
    const answer = await port.replaceStep?.(tabRef, node.backendNodeId, { key: id, phase, text, ...(node.frameId !== undefined ? { frameId: node.frameId } : {}) });
    if (answer === undefined || !isRefusal(answer)) return answer?.said ?? null;
    barred = answer.reason;
    return null;
  };
  const looks = await step("looks");
  if (looks !== "ok") return refused(looks === "field_mismatch" || looks === "redaction_refused" ? looks : barred);
  let holds: string | null = null;
  const outcome = await withInput(async ({ click, send }) => {
    const clicked = await click(target, node);
    if (clicked.kind !== "ok") return clicked;
    const marks = await step("marks");
    if (marks === "focus_mismatch") return refused(marks);
    if (marks !== "ok") return marks === "redaction_refused" ? { kind: "unknown", reason: marks } : LOST;
    // Some editors cancel an insert of nothing.
    const sent = text === ""
      ? await tapEditingKey((params, requestId) => send("Input.dispatchKeyEvent", params, requestId), { key: "Backspace", command: "deleteBackward", id, releaseId: stepRequestId(id, "bu") })
      : await send("Input.insertText", { text }, id);
    if ("kind" in sent) return sent;
    const took = await step("took");
    if (took !== "ok" && took !== "differs") return LOST;
    const done = receiptToOutcome(sent.receipt);
    if (took === "ok") holds = text;
    return took === "ok" || done.kind !== "ok" ? done : { ...done, value: { matches: false } };
  });
  return noteFieldWrite(port, tabRef, node, holds, outcome);
}
