// The chunk of both cloud dialogs. A new key per dialog: a handoff never opens with the choices of the one before.
import { CloudHandoffDialog } from "./CloudHandoffDialog.tsx";
import { CloudSessionDialog } from "./CloudSessionDialog.tsx";
import type { CloudDialog, HandoffRequest } from "./cloudDialogs.ts";

const keys = new WeakMap<HandoffRequest, string>();
let made = 0;
function keyOf(request: HandoffRequest): string {
  const key = keys.get(request) ?? "handoff-" + (made += 1);
  keys.set(request, key);
  return key;
}

export function CloudDialogs({ dialog }: { readonly dialog: CloudDialog }) {
  return dialog.kind === "session"
    ? <CloudSessionDialog key={dialog.id} client={dialog.client} id={dialog.id} machine={dialog.machine} />
    : <CloudHandoffDialog key={keyOf(dialog.request)} client={dialog.client} request={dialog.request} />;
}
