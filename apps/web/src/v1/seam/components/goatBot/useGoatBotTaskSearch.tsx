// Seam (G20) for v1 apps/web/src/components/goatBot/useGoatBotTaskSearch.tsx @916b5ccc1b2:
// GOAT 2 bot worker threads are searched via useThreadShells/useThreadSearch; no separate bot-task RPC yet.
import type { CommandPaletteView } from "../../../components/CommandPalette.logic";

const EMPTY_RESULT: {
  readonly groups: CommandPaletteView["groups"];
  readonly status: string | null;
} = {
  groups: [],
  status: null,
};

export function useGoatBotTaskSearch(
  _bots: ReadonlyArray<unknown>,
  _query: string,
  _enabled: boolean,
  _navigate: unknown,
) {
  return EMPTY_RESULT;
}

export function BotTaskSearchStatus(_props: { readonly status: string | null }) {
  return null;
}
