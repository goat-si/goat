// set_value: the new text in place of all that a field held, and an answer that says whether the field holds it.
import type { AgentTabRef, AutomationPort } from "../preview/automation/AutomationPort.ts";
import { noteFieldWrite, refuseIfHumanEdited, type FieldNode } from "./ScreenTabHumanEdits.ts";
import { stepRequestId, tapEditingKey } from "./ScreenTabInput.ts";
import { resolveFieldNode } from "./ScreenTabInputLanding.ts";
import { dispatchRichTextSteps, normalizeInputText } from "./ScreenTabRichInput.ts";
import type { WithInput } from "./ScreenTabSharedOps.ts";
import {
  attachVerification,
  checkPendingDialogOutcome,
  isRefusal,
  parseTarget,
  receiptToOutcome,
  refused,
  waitForPostActionSettle,
  type ScreenTabOutcome,
  type ScreenTabTarget,
} from "./ScreenTabVerify.ts";

interface SetValueInput {
  readonly port: AutomationPort;
  readonly id: string;
  readonly tabRef: AgentTabRef;
  readonly request: Record<string, unknown>;
  readonly deadline: number;
  readonly now: () => number;
}

interface FieldWrite {
  readonly port: AutomationPort;
  readonly id: string;
  readonly tabRef: AgentTabRef;
  readonly target: ScreenTabTarget;
  readonly text: string;
  /** What the keyboard types instead of inserting: an editor takes its lines and tabs as keys. */
  readonly keys: { readonly translateEnter: boolean; readonly translateTab: boolean };
}

const LOST: ScreenTabOutcome = { kind: "unknown", reason: "lost_channel" };

/** Only the value that was asked for confirms a set_value. A page may format or cut what it is given. */
function toldOf(outcome: ScreenTabOutcome, matches: boolean): ScreenTabOutcome {
  if (outcome.kind !== "ok") return outcome;
  const told: ScreenTabOutcome = { ...outcome, value: { matches } };
  return matches ? attachVerification(told, { verdict: "confirmed", evidence: ["observed:value_matches"] }) : told;
}

const holdsValue = (outcome: ScreenTabOutcome): boolean => outcome.kind === "ok" && (outcome.value as { matches?: boolean } | undefined)?.matches === true;

/** A dialog holds the page, so it is told without a claim about the value. */
const dialogOver = (port: AutomationPort, tabRef: AgentTabRef, outcome: ScreenTabOutcome) => checkPendingDialogOutcome(port, tabRef, outcome, true);

/** One input over all the field holds, which the page checks as it arrives. Null when the target is no plain text field. */
async function replaceText({ port, id, tabRef, text, target, keys }: FieldWrite, node: FieldNode, withInput: WithInput): Promise<ScreenTabOutcome | null> {
  // An editor takes the text up to its first line break or tab, or a delete, and then the rest as it is typed.
  const first = keys.translateEnter ? text.slice(0, /[\n\t]|$/.exec(text)?.index) : text;
  const rest = text.slice(first.length);
  const args = { op: "set" as const, key: id, text, first, ...(node.frameId !== undefined ? { frameId: node.frameId } : {}) };
  const looks = await port.fieldStep?.(tabRef, node.backendNodeId, { ...args, phase: "looks" });
  if (looks === undefined || (!isRefusal(looks) && looks.said === "field_mismatch")) return null;
  if (isRefusal(looks) || looks.said !== "ok") return refused(isRefusal(looks) ? looks.reason : "unavailable");
  const step = async (phase: "marks" | "going" | "took"): Promise<string | null> => {
    const answer = await port.fieldStep?.(tabRef, node.backendNodeId, { ...args, phase });
    return answer === undefined || isRefusal(answer) ? null : answer.said;
  };
  return withInput(async ({ click, send }) => {
    const clicked = await click(target, node);
    if (clicked.kind !== "ok") return clicked;
    const marked = await step("marks");
    if (marked !== "ok") return marked === "focus_mismatch" ? refused(marked) : LOST;
    // Some editors cancel an insert of nothing.
    const sent = first === ""
      ? await tapEditingKey((params, requestId) => send("Input.dispatchKeyEvent", params, requestId), { key: "Backspace", command: "deleteBackward", id, releaseId: stepRequestId(id, "bu") })
      : await send("Input.insertText", { text: first }, id);
    if ("kind" in sent) return sent;
    const done = receiptToOutcome(sent.receipt);
    if (done.kind !== "ok") return done;
    if (rest !== "") {
      if ((await step("going")) !== "ok") return LOST;
      const typed = await dispatchRichTextSteps({ text: rest, primaryId: stepRequestId(id, "r"), stepId: (suffix) => stepRequestId(id, suffix), ...keys, sendStep: send, receiptToOutcome });
      // A dialog that one of the lines opened kept the ones after it out.
      if (typed.kind !== "ok" || (await dialogOver(port, tabRef, typed))) return LOST;
    }
    const dialog = await dialogOver(port, tabRef, done);
    if (dialog) return dialog;
    const took = await step("took");
    // The field or its page left with the text.
    if (took === "gone") return done;
    return took === "ok" || took === "differs" ? toldOf(done, took === "ok") : LOST;
  });
}

/** Select all, delete and type, for what takes keys and keeps its text to itself: a code editor or a canvas. */
function typeOver({ id, text, target, keys }: FieldWrite, node: FieldNode | undefined, withInput: WithInput): Promise<ScreenTabOutcome> {
  return withInput(async ({ click, send }) => {
    const clicked = await click(target, node);
    if (clicked.kind !== "ok") return clicked;
    const sendKey = (params: Record<string, unknown>, requestId: string) => send("Input.dispatchKeyEvent", params, requestId);
    const selected = await tapEditingKey(sendKey, { key: "a", command: "selectAll", id: stepRequestId(id, "sa"), releaseId: stepRequestId(id, "sau") });
    if ("kind" in selected) return selected;
    const cleared = await tapEditingKey(sendKey, { key: "Backspace", command: "deleteBackward", id: text === "" ? id : stepRequestId(id, "db"), releaseId: stepRequestId(id, "dbu") });
    if ("kind" in cleared) return cleared;
    if (text === "") return receiptToOutcome(cleared.receipt);
    return dispatchRichTextSteps({ text, primaryId: id, stepId: (suffix) => stepRequestId(id, suffix), ...keys, sendStep: send, receiptToOutcome });
  });
}

export async function serveSetValueOp({ port, id, tabRef, request, deadline, now }: SetValueInput, withInput: WithInput): Promise<ScreenTabOutcome> {
  const target = parseTarget(request["target"]);
  const raw = request["text"];
  if (!target || typeof raw !== "string") return refused("params_not_allowed");
  const text = normalizeInputText(raw).replace(/\r\n?/g, "\n");
  const edited = await refuseIfHumanEdited(port, tabRef, target.kind === "ref" ? target.elementRef : undefined, id);
  if (edited) return edited;
  const field = await resolveFieldNode(port, tabRef, target);
  if ("kind" in field) return field;
  const { node } = field;
  const inFrame = node?.frameId !== undefined ? { frameId: node.frameId } : {};
  const note = (outcome: ScreenTabOutcome) => noteFieldWrite(port, tabRef, node, holdsValue(outcome) ? text : null, outcome);
  const spec = node ? await port.setSpecializedInputValue?.(id, tabRef, node.backendNodeId, text, { ...inFrame, deadlineAt: deadline }) : undefined;
  if (spec && "kind" in spec) return receiptToOutcome(spec);
  if (node && spec?.status === "ok" && spec.receipt) {
    const wrote = receiptToOutcome(spec.receipt);
    const dialog = await dialogOver(port, tabRef, wrote);
    if (dialog) return note(dialog);
    // A page may put its own value back a moment later.
    await waitForPostActionSettle({ deadline, now });
    // A field that left the page still has a value, which says nothing about the page.
    const probed = await port.actionProbe?.(tabRef, { backendNodeId: node.backendNodeId, ...inFrame });
    if (probed === undefined || isRefusal(probed) || probed.target?.exists !== true) return note(wrote);
    const held = await port.matchElementValue?.(tabRef, node.backendNodeId, text, node.frameId);
    return note(held === undefined || isRefusal(held) ? wrote : toldOf(wrote, held.matches));
  }
  const rich = spec?.inputKind === "rich_editor";
  const write = { port, id, tabRef, target, text };
  const replaced = node ? await replaceText({ ...write, keys: { translateEnter: rich, translateTab: rich } }, node, withInput) : null;
  if (replaced) return note(replaced);
  const typed = await typeOver({ ...write, keys: { translateEnter: rich || spec?.inputKind === "native_textarea", translateTab: rich } }, node, withInput);
  return note((await dialogOver(port, tabRef, typed)) ?? typed);
}
