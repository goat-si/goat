// Holds a message that contains a key before it is sent. The person decides in the same bar as for a paste, and then the
// message goes out. Text without a key is sent at once.
import type { Editor } from "@tiptap/core";
import type { Node as ProseMirrorNode } from "@tiptap/pm/model";
import type { EditorView } from "@tiptap/pm/view";
import { withSecretChips } from "./composerSecretRef.ts";
import { loadedSecretFinder, loadSecretFinder, mightContainSecret } from "./composerSecretDetector.ts";
import { beginShieldCheck, dropWaitingMessage, raiseSecretShield, resendInstead, waitingMessage, wasLetThrough, type ShieldDecision } from "./composerSecretShield.ts";

const CHIP = "\uFFFC";

/** The text of the message with the place of every character. A chip is one character that no key contains. */
function readMessage(doc: ProseMirrorNode): { readonly text: string; readonly places: ReadonlyArray<number> } {
  let text = "";
  const places: number[] = [];
  const add = (part: string, at: number) => {
    text += part;
    for (let index = 0; index < part.length; index += 1) places.push(at + index);
  };
  doc.descendants((node, at) => {
    if (node.isTextblock && text !== "") add("\n", at);
    if (node.isText) add(node.text ?? "", at);
    else if (node.isInline && node.isLeaf) add(node.type.name === "hardBreak" ? "\n" : CHIP, at);
    return true;
  });
  return { text, places };
}

const LOAD_LIMIT_MS = 3_000;

/** The last attempt to send of each composer while the detector loads. Only that one goes on, so nothing is sent twice. */
const loading = new Map<string, object>();
/** Composers whose message goes out now although the detector did not load. A message must never be stuck because of that. */
const unchecked = new Set<string>();

/** Holds the message of an editor. Any change to it ends the wait, because it is not the message that was asked about. */
export function holdMessage(editor: Editor | null, scopeKey: string, resend: () => void): boolean {
  if (editor === null || editor.isDestroyed || !holdText(scopeKey, () => readMessage(editor.state.doc).text, resend)) return false;
  const end = () => {
    editor.off("transaction", onTransaction);
    editor.off("destroy", end);
    dropWaitingMessage(scopeKey);
  };
  const onTransaction = ({ transaction }: { readonly transaction: { readonly docChanged: boolean } }) => { if (transaction.docChanged) end(); };
  editor.on("transaction", onTransaction);
  editor.on("destroy", end);
  return true;
}

/** True when the text has to wait. Resend sends it, once nothing in it is undecided. The latest one counts. */
export function holdText(scopeKey: string, read: () => string, resend: () => void): boolean {
  const text = read();
  if (!mightContainSecret(text)) return false;
  const find = loadedSecretFinder();
  if (find === null) {
    if (unchecked.has(scopeKey)) return false;
    const attempt = {};
    loading.set(scopeKey, attempt);
    const stillOpen = beginShieldCheck(scopeKey);
    const goOn = (loaded: boolean) => {
      const open = stillOpen();
      if (loading.get(scopeKey) !== attempt) return;
      loading.delete(scopeKey);
      // The person may have left, or written on: then this is not the message that was sent.
      if (!open || read() !== text) return;
      if (loaded && holdText(scopeKey, read, resend)) return;
      if (!loaded) unchecked.add(scopeKey);
      resend();
      unchecked.delete(scopeKey);
    };
    const limit = setTimeout(() => goOn(false), LOAD_LIMIT_MS);
    void loadSecretFinder().then(() => true, () => false).then((loaded) => { clearTimeout(limit); goOn(loaded); });
    return true;
  }
  const matches = find(text).filter((match) => !wasLetThrough(scopeKey, match.rawValue));
  if (matches.length === 0) return false;
  if (waitingMessage(scopeKey) === text) {
    resendInstead(scopeKey, resend);
    return true;
  }
  dropWaitingMessage(scopeKey);
  raiseSecretShield(scopeKey, "send", { text, matches, asPlainText: false, resend });
  return true;
}

interface HoldingEditor {
  readonly holdForSecrets?: (options?: { readonly alternateModifier?: boolean }, resend?: () => void) => boolean;
}

/** Every way to send a composer's text goes through here. A message that waits is sent by its editor again (onSubmit). */
export function sendUnlessHeld(editor: { readonly current: HoldingEditor | null }, options: { readonly alternateModifier?: boolean } | undefined, send: () => void): void {
  if (editor.current?.holdForSecrets?.(options) !== true) send();
}

/** Replaces the keys where they stand. False when the message is no longer the one that was asked about. */
export function replaceInMessage(view: EditorView, decision: ShieldDecision, chips: ShieldDecision["chips"]): boolean {
  const { text, places } = readMessage(view.state.doc);
  if (!decision.inMessage || text !== decision.inMessage.was) return false;
  const { schema } = view.state;
  const tr = view.state.tr;
  for (const part of decision.inMessage.parts.toReversed()) {
    const from = places[part.start] ?? 0;
    const inCode = view.state.doc.resolve(from).parent.type.name === "codeBlock";
    const content = withSecretChips([{ type: "text", text: part.text }], inCode ? [] : chips);
    tr.replaceWith(from, (places[part.end - 1] ?? from) + 1, content.map((node) => schema.nodeFromJSON(node)));
  }
  if (decision.inMessage.parts.length > 0) view.dispatch(tr);
  view.focus();
  return true;
}
