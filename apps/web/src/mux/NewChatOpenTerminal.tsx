// The host requires a thread for terminal_open, so Cmd+J starts the chat without sending a first message.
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

