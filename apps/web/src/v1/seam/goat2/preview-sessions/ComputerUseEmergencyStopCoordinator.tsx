import { useEscEmergencyStop } from "../cua/ComputerUseEscStopNotice.tsx";
import { useComputerUseSessions } from "./useComputerUseSessions.ts";

/**
 * App-lifetime Escape emergency-stop coordinator for active desktop Computer Use sessions.
 * Stays mounted across started threads, new drafts, settings, and other modes so pressing
 * Escape always halts background desktop automation regardless of the visible screen.
 */
export function ComputerUseEmergencyStopCoordinator() {
  const { desktopActive, client } = useComputerUseSessions({ trackPreviewExpiry: false });
  useEscEmergencyStop({
    active: desktopActive && client !== null,
    capture: true,
    onEmergencyStop: (source) => {
      if (source === "keyboard" && client) {
        void client.stopComputerUse("Stopped with Esc");
      }
    },
  });
  return null;
}
