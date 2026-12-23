import { type ChannelBotNote } from "@goat2/contracts";

/** Why a note's change or forget request is held back; see goatBotNotesHeldBack. */
export type GoatBotNoteHeldBack = "alike" | "truncated";

// The server compares a request's words this way (collapseNoteText in apps/server).
const noteWords = (text: string) => text.replace(/\s+/gu, " ").trim();

/**
 * Current notes whose change or forget request must not be drafted, by index. A request names its
 * note by its words: "alike" notes share them with another current note once spacing is collapsed,
 * and on a list cut to the newest part of the file every other note is "truncated", since a note
 * out of view may share them. The server refuses such a request; an older one acts on one of them.
 */
export function goatBotNotesHeldBack(result: {
  readonly notes: ReadonlyArray<ChannelBotNote>;
  readonly truncated: boolean;
}): ReadonlyMap<number, GoatBotNoteHeldBack> {
  const current = result.notes.filter((note) => note.replacedBy === undefined);
  const count = new Map<string, number>();
  for (const note of current) {
    const words = noteWords(note.text);
    count.set(words, (count.get(words) ?? 0) + 1);
  }
  const held = new Map<number, GoatBotNoteHeldBack>();
  for (const note of current) {
    if ((count.get(noteWords(note.text)) ?? 0) > 1) held.set(note.index, "alike");
    else if (result.truncated) held.set(note.index, "truncated");
  }
  return held;
}
