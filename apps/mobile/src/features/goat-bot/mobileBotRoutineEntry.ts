import type { SafeGTFn } from "../../i18n/safeGT";

/**
 * What the bot sheet offers for creating routines, decided in one place so the section's action and
 * its copy can never disagree.
 *
 * New routine drafts "Set up a routine: " into the bot's chat and the bot creates the schedule on
 * its computer, so it works on every host whenever the chat can take a draft. Only the structural
 * paths are desktop-only on a GOAT 2 paired phone: the check-in form here, and editing or deleting
 * an existing routine. The copy therefore never says routines are created on desktop while the
 * action to start one is on screen.
 */
export interface MobileBotRoutineEntry {
  /** The section header shows New routine. */
  readonly newRoutine: boolean;
  /** The check-in form (a structural create) shows above the list. */
  readonly checkInForm: boolean;
  /** The empty card's next step. */
  readonly emptyNext: string;
  /** What stays on desktop, under the list or the empty card; null where nothing does. */
  readonly footnote: string | null;
}

export function mobileBotRoutineEntry(
  input: {
    /** This phone reaches the bot's computer as a GOAT 2 paired phone (operational routines only). */
    readonly goat2Phone: boolean;
    /** The computer's presentation has loaded, so goat2Phone is an answer and not a default. */
    readonly presentationKnown: boolean;
    /** The chat behind the sheet can take a drafted request now. */
    readonly canDraft: boolean;
  },
  botName: string,
  gt: SafeGTFn,
): MobileBotRoutineEntry {
  return {
    newRoutine: input.canDraft,
    // Hidden until the presentation loads, so a desktop-only form never flashes on a GOAT 2 phone.
    checkInForm: input.presentationKnown && !input.goat2Phone,
    emptyNext: input.canDraft
      ? gt("Ask {name} in chat to set up a routine, or start with New routine.", { name: botName })
      : gt("Ask {name} in chat to set up a routine.", { name: botName }),
    footnote: input.goat2Phone ? gt("Edit or delete routines on desktop.") : null,
  };
}
