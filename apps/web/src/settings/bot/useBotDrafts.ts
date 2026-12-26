// The unsaved edits of every bot on one machine, kept while the app is open: leaving Settings, or a save that ends after
// the page is gone, finds them here.
import type { BotProfile } from "@goat2/contracts-rs";
import { keptPlace, useKeptText } from "../../ui-state/keptText.ts";
import { hasUnsavedDrafts, updateBotDraft, type BotDrafts } from "./botSettingsModel.ts";

const NO_DRAFTS: Readonly<Record<string, BotDrafts>> = {};

export function useBotDrafts(bots: Readonly<Record<string, BotProfile>>, machineId: string | null) {
  const [kept, setDrafts] = useKeptText<Readonly<Record<string, BotDrafts>>>(keptPlace("bot-settings", machineId));
  const drafts = kept ?? NO_DRAFTS;
  const updateDraft =
    <K extends keyof BotDrafts>(id: string, key: K) =>
    (update: (current: BotDrafts[K] | undefined) => BotDrafts[K] | undefined) =>
      setDrafts((all) => updateBotDraft(all ?? NO_DRAFTS, id, key, update));
  const unsavedIds = new Set(
    Object.keys(drafts).filter((id) => {
      const bot = bots[id];
      return bot !== undefined && hasUnsavedDrafts(bot, drafts[id]);
    }),
  );
  return { drafts, updateDraft, unsavedIds };
}
