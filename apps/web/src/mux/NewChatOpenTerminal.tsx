// The New chat composer's quiet "Open terminal (Cmd+J)" ghost at the footer's right end (MUX-2). A terminal runs in a
// thread's folder and the host opens one only for an existing thread (terminal_open, goat2-host-ports terminal/ws.rs),
// so on a New chat it says why it is unavailable until the chat starts; in a thread Cmd+J toggles its drawer.
import { useThreadTerminalDrawer } from "@v1/surfaces";
import { useWebT } from "../i18n/index.ts";
import { OpenTerminalGhost } from "./QuickTerminal.tsx";

export function NewChatOpenTerminal() {
  const t = useWebT();
  const drawer = useThreadTerminalDrawer(null, null);
  return <OpenTerminalGhost shortcut={drawer.shortcutLabel} disabledReason={drawer.available ? null : t("mux.quickTerminal.unavailable")} onOpen={drawer.toggle} />;
}

