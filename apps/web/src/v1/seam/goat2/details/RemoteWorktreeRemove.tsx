import { useState, type ReactNode } from "react";
import { useGT } from "gt-react";
import { useWebT } from "../../../../i18n/index";
import type { HostClient } from "../../../../host/client";
import { TrashIcon } from "../../../components/solar";
import { Button } from "../../../components/ui/button";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../../components/ui/tooltip";
import { cn } from "../../../lib/utils";
import { AlertDialog, AlertDialogPopup, AlertDialogHeader, AlertDialogTitle, AlertDialogDescription, AlertDialogFooter } from "../../../components/ui/alert-dialog";

// Outside the component: React Compiler does not compile try/finally.
async function removeRemoteWorktree(
  { client, threadId, machine, t, setOpen, setPending, setMessage }: {
    client: HostClient;
    threadId: string;
    machine: { nodeId: string; name: string };
    t: ReturnType<typeof useWebT>;
    setOpen: (open: boolean) => void;
    setPending: (pending: boolean) => void;
    setMessage: (message: string) => void;
  },
) {
  setOpen(false); setPending(true); setMessage("");
  try {
    const result = await client.removeWorktree({ threadId, machine });
    if (!result.ok) setMessage(result.error?.message ?? t("worktree.setupRefusal.failed"));
  } catch (error) { setMessage(error instanceof Error ? error.message : String(error)); }
  finally { setPending(false); }
}

/**
 * Remove by thread identity on the owner; never send the remote path to this host. The trigger is a quiet trailing icon
 * for the "Worktree · <machine>" row (RemoteRunContextRow action), shown on row hover or keyboard focus and always on
 * touch; the owner's refusal is a compact line under the row (notice). Owner request 2026-12-07: no standalone button.
 */
export function RemoteWorktreeRemove({ client, threadId, machine, path, children }: {
  client: HostClient;
  threadId: string;
  machine: { nodeId: string; name: string };
  path: string;
  children: (parts: { action: ReactNode; notice: ReactNode }) => ReactNode;
}) {
  const t = useWebT();
  const gt = useGT();
  const [open, setOpen] = useState(false);
  const [pending, setPending] = useState(false);
  const [message, setMessage] = useState("");
  const remove = () => removeRemoteWorktree({ client, threadId, machine, t, setOpen, setPending, setMessage });
  const label = t("details.removeWorktree");
  const action = (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            type="button"
            size="icon-xs"
            variant="ghost"
            aria-label={label}
            disabled={pending}
            data-remote-worktree-remove=""
            className={cn(
              "-me-1 shrink-0 text-muted-foreground opacity-0 transition-opacity group-hover/run-context:opacity-100 focus-visible:opacity-100 pointer-coarse:opacity-100",
              (open || pending) && "opacity-100",
            )}
            onClick={() => setOpen(true)}
          />
        }
      >
        <TrashIcon className="size-3.5" />
      </TooltipTrigger>
      <TooltipPopup>{label}</TooltipPopup>
    </Tooltip>
  );
  const notice = message ? <p role="alert" className="mx-2 mt-0.5 mb-1 text-xs text-destructive">{message}</p> : null;
  return <>
    {children({ action, notice })}
    <AlertDialog open={open} onOpenChange={setOpen}>
      <AlertDialogPopup><AlertDialogHeader><AlertDialogTitle>{t("settings.storage.worktrees.confirmTitle")}</AlertDialogTitle><AlertDialogDescription>{t("settings.storage.worktrees.confirmDescription", { path })}</AlertDialogDescription></AlertDialogHeader><AlertDialogFooter><Button variant="outline" onClick={() => setOpen(false)}>{gt("Cancel")}</Button><Button variant="destructive" onClick={() => void remove()}>{gt("Remove")}</Button></AlertDialogFooter></AlertDialogPopup>
    </AlertDialog>
  </>;
}
