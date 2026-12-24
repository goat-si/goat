// Opening "Replace with a new computer" makes a fresh invite code, once per opening: a code works a single time.
import { useRef, useState } from "react";
import type { MachineInvite } from "@goat2/contracts-rs";
import { useRecoveryHost } from "../auth/useRecoveryHost.ts";

export interface ReplaceWizard {
  readonly isOpen: boolean;
  readonly canInvite: boolean;
  readonly invite: MachineInvite | null;
  readonly busy: boolean;
  readonly error: string | null;
  readonly open: () => void;
  readonly close: () => void;
  readonly renew: () => void;
}

export function useReplaceWizard(): ReplaceWizard {
  const { client, canInvite } = useRecoveryHost();
  const [isOpen, setOpen] = useState(false);
  const [invite, setInvite] = useState<MachineInvite | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const asked = useRef(0);
  const renew = () => {
    if (client === null || !canInvite) return;
    const mine = ++asked.current;
    setInvite(null);
    setError(null);
    setBusy(true);
    void client.machineInviteCreate().then((answer) => {
      if (mine !== asked.current) return;
      setBusy(false);
      if (answer.ok) setInvite(answer.value);
      else setError(answer.message);
    });
  };
  return {
    isOpen,
    canInvite,
    invite,
    busy,
    error,
    renew,
    open: () => {
      setOpen(true);
      renew();
    },
    // The code goes with the dialog: it is never kept while nobody looks at it.
    close: () => {
      asked.current += 1;
      setOpen(false);
      setInvite(null);
      setBusy(false);
      setError(null);
    },
  };
}
