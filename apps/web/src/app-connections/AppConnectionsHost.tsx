// Where the App Connections dialog lives in the window. Its code loads on first use and stays mounted after that, so it
// closes with its own transition.
import { Suspense, useState } from "react";
import { LazyRouteBoundary, LazyRouteLoaded } from "../components/LazyRouteBoundary.tsx";
import { AppConnectionsDialog } from "../app/workspacePrewarm.ts";
import { SETTINGS_CHANNELS_PATH, SETTINGS_GOAT_BOT_PATH, SETTINGS_PROJECTS_GIT_PATH, SETTINGS_SKILLS_MCP_PATH } from "../settings/SettingsMode.tsx";
import { useAppConnectionsState } from "./appConnectionsOpen.ts";

interface AppConnectionsHostProps {
  /** The main bot, whose AI the "use another AI" action changes. */
  readonly main: { readonly botId: string; readonly card?: { readonly machine?: { readonly nodeId: string } | null | undefined } | null | undefined } | null | undefined;
  readonly onOpenSettings: (path: string, search: Record<string, string>) => void;
}

export function AppConnectionsHost({ main, onOpenSettings }: AppConnectionsHostProps) {
  const { open } = useAppConnectionsState();
  const [used, setUsed] = useState(false);
  if (open && !used) setUsed(true);
  if (!open && !used) return null;
  return (
    <LazyRouteBoundary route="app-connections">
      <Suspense fallback={null}>
        <AppConnectionsDialog
          onOpenChannel={(platform) => (platform === "github" ? onOpenSettings(SETTINGS_PROJECTS_GIT_PATH, {}) : onOpenSettings(SETTINGS_CHANNELS_PATH, { channel: platform }))}
          onOpenAdvanced={() => onOpenSettings(SETTINGS_SKILLS_MCP_PATH, {})}
          onSwitchAi={() => onOpenSettings(SETTINGS_GOAT_BOT_PATH, { botId: main?.botId ?? "main", ...(main?.card?.machine ? { scopeMachine: main.card.machine.nodeId } : {}) })}
        />
        <LazyRouteLoaded route="app-connections" />
      </Suspense>
    </LazyRouteBoundary>
  );
}
