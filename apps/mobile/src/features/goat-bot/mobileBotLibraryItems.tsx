import type { BotId, EnvironmentId } from "@goat2/contracts";

import type { SafeGTFn } from "../../i18n/safeGT";
import { sectionLabel } from "./MobileBotFollowedThread";
import { MobileBotLibrary } from "./MobileBotLibrary";
import { MobileBotMemory } from "./MobileBotMemory";
import type { MobileNoteWording, MobileNoteWordings } from "./mobileNoteWordings";
import type { MobileBotHomeItem } from "./MobileBotTaskList";

/**
 * The Library tab: the computer's saved files, then the bot's Memory under its own heading, so
 * notes the bot keeps never read as files. Both read only while the tab shows in an open sheet.
 */
export function mobileBotLibraryItems(
  props: {
    readonly environmentId: EnvironmentId | null;
    readonly connected: boolean;
    /** The sheet is open on this tab. */
    readonly active: boolean;
    readonly botName: string;
    readonly member: { readonly botId: BotId } | null;
    readonly capabilities:
      | {
          readonly goatBotLibrary?: boolean | undefined;
          readonly goatBotNotes?: boolean | undefined;
          readonly goatBotPrivateNotes?: boolean | undefined;
        }
      | undefined;
    readonly onDraft: ((text: string) => boolean) | undefined;
    readonly refreshKey: string | undefined;
    readonly wordings: MobileNoteWordings;
    readonly onWordingChange: (note: string, wording: MobileNoteWording | null) => void;
  },
  gt: SafeGTFn,
): MobileBotHomeItem[] {
  const { environmentId, connected, active, botName, member, capabilities } = props;
  return [
    sectionLabel("files-label", gt("Files"), true),
    {
      key: "library",
      card: "only",
      render: () => (
        <MobileBotLibrary
          environmentId={environmentId}
          connected={connected}
          botName={botName}
          supported={capabilities?.goatBotLibrary === true}
          active={active}
        />
      ),
    },
    sectionLabel("notes-label", gt("Memory")),
    {
      key: "notes",
      card: "only",
      render: () => (
        <MobileBotMemory
          environmentId={environmentId}
          connected={connected}
          supported={capabilities?.goatBotNotes === true}
          member={member !== null}
          botId={member?.botId}
          scoped={capabilities?.goatBotPrivateNotes === true}
          botName={botName}
          onDraft={props.onDraft}
          refreshKey={props.refreshKey}
          wordings={props.wordings}
          onWordingChange={props.onWordingChange}
          active={active}
        />
      ),
    },
  ];
}
