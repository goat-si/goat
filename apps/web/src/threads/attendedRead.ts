// Which reads a person made. A window that marks its open conversation read moves the unread dot and leaves the phone's
// alert alone; the first real input there clears the phone.
import { useEffect } from "react";
import { useClient } from "../host/HostProvider.tsx";

/** The browser is handling an input of the person right now (a click that opened the conversation, say). */
export const readByPerson = (): boolean => !!navigator.userActivation?.isActive;

/** Reads the open conversation when the person is really there (attendedReadWatch.ts). */
export function useAttendedRead(key: string | null | undefined): void {
  const client = useClient();
  // ratchet-allow react-effect-hooks -- Listens to window input for as long as a conversation is open.
  useEffect(() => {
    if (!key) return;
    let stop: (() => void) | null | undefined;
    void import("./attendedReadWatch.ts").then((m) => { if (stop !== null) stop = m.watchAttendedReads(client, key); });
    return () => { stop?.(); stop = null; };
  }, [client, key]);
}
