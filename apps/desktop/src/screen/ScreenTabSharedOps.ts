// Writes to a field that run a page script shared with the direct browser engine.
import type { AgentTabRef, AutomationPort } from "../preview/automation/AutomationPort.ts";
import { noteFieldWrite, refuseIfHumanEdited, type FieldNode } from "./ScreenTabHumanEdits.ts";
import {
  attachVerification,
  captureActionSnapshot,
  classifyBrowserActionOutcome,
  parseTarget,
  receiptToOutcome,
  refused,
  resolveTargetNode,
  type ScreenTabOutcome,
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
