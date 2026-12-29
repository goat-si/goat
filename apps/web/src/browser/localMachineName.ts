// The name of the machine this window's host runs on, for the browser engine pill ("in GOAT browser · <machine>",
// PRD part3/engines.md:92,181). GOAT 2's built-in browser is this desktop's own <webview>, so it always runs on the
// machine whose host this window is connected to. Null until the host has sent a fleet snapshot on the current
// connection (hostLoad.ts useFleetLoad), so the pill never names a machine from a stale or missing reading.
import { findLocalFleetMachine } from "../fleet/localMachine.ts";
import { useFleetSummaryLoad } from "../hostLoad.ts";

export function useLocalMachineName(): string | null {
  const { snapshot, connected } = useFleetSummaryLoad();
  if (!connected) return null;
  const name = findLocalFleetMachine(snapshot)?.status.machine.name.trim();
  return name ? name : null;
}
