import { useState } from "react";
import { useGT } from "gt-react";
import { useWebT } from "../../../../i18n/index";
import type { HostClient } from "../../../../host/client";
import { Button } from "../../../components/ui/button";
import { AlertDialog, AlertDialogPopup, AlertDialogHeader, AlertDialogTitle, AlertDialogDescription, AlertDialogFooter } from "../../../components/ui/alert-dialog";

/** Remove by thread identity on the owner; never send the remote path to this host. */
export function RemoteWorktreeRemove({ client, threadId, machine, path }: { client: HostClient; threadId: string; machine: { nodeId: string; name: string }; path: string }) {
  const t = useWebT();
  const gt = useGT();
  const [open, setOpen] = useState(false);
  const [pending, setPending] = useState(false);
  const [message, setMessage] = useState("");
  async function remove() {
    setOpen(false); setPending(true); setMessage("");
    try {
      const result = await client.removeWorktree({ threadId, machine });
      if (!result.ok) setMessage(result.error?.message ?? t("worktree.setupRefusal.failed"));
    } catch (error) { setMessage(error instanceof Error ? error.message : String(error)); }
    finally { setPending(false); }
  }
  return <>
    <Button size="xs" variant="outline" disabled={pending} onClick={() => setOpen(true)}>{gt("Remove")}</Button>
    {message && <p role="alert">{message}</p>}
    <AlertDialog open={open} onOpenChange={setOpen}>
      <AlertDialogPopup><AlertDialogHeader><AlertDialogTitle>{t("settings.storage.worktrees.confirmTitle")}</AlertDialogTitle><AlertDialogDescription>{t("settings.storage.worktrees.confirmDescription", { path })}</AlertDialogDescription></AlertDialogHeader><AlertDialogFooter><Button variant="outline" onClick={() => setOpen(false)}>{gt("Cancel")}</Button><Button variant="destructive" onClick={() => void remove()}>{gt("Remove")}</Button></AlertDialogFooter></AlertDialogPopup>
    </AlertDialog>
  </>;
}
