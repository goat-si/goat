// The New chat composer's quiet "Open terminal (Cmd+J)" ghost at the footer's right end (MUX-2). A terminal runs in a
// thread's folder and the host opens one only for an existing thread (terminal_open, goat2-host-ports terminal/ws.rs),
// so (MUX-3 case 1) the click, like Cmd+J, starts the chat without a first message and opens a terminal beside it,
// [New chat | Terminal]. Without the multiplexer's runner it says why it is unavailable.
import { useEffect, useSyncExternalStore } from "react";
import { useThreadTerminalDrawer } from "../surfaces.ts";
import { useWebT } from "../i18n/index.ts";
import { hasNewChatTerminalRunner, registerNewChatStarter, runNewChatTerminal, subscribeNewChatTerminalRunner, type NewChatStarter } from "./newChatTerminal.ts";
import { OpenTerminalGhost } from "./QuickTerminal.tsx";

export function NewChatOpenTerminal({ onStart }: { readonly onStart?: NewChatStarter }) {
  const t = useWebT();
  const drawer = useThreadTerminalDrawer(null, null);
  const runner = useSyncExternalStore(subscribeNewChatTerminalRunner, hasNewChatTerminalRunner, hasNewChatTerminalRunner);
  // ratchet-allow react-effect-hooks -- publishes this composer's chat starter to the multiplexer's Cmd+J (a module slot)
  useEffect(() => (onStart ? registerNewChatStarter(onStart) : undefined), [onStart]);
  const available = onStart !== undefined && runner;
  return <OpenTerminalGhost shortcut={drawer.shortcutLabel} disabledReason={available ? null : t("mux.quickTerminal.unavailable")} onOpen={() => { runNewChatTerminal(); }} />;
}

