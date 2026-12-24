// The chunk of both cloud dialogs. A new key per dialog: a handoff never opens with the choices of the one before.
import { CloudHandoffDialog } from "./CloudHandoffDialog.tsx";
import { CloudSessionDialog } from "./CloudSessionDialog.tsx";
import type { CloudDialog } from "./cloudDialogs.ts";

export function CloudDialogs({ dialog }: { readonly dialog: CloudDialog }) {
  return dialog.kind === "session"
    ? <CloudSessionDialog key={dialog.id} client={dialog.client} id={dialog.id} machine={dialog.machine} />
    : <CloudHandoffDialog client={dialog.client} request={dialog.request} />;
}
