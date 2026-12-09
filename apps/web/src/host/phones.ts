// Paired phones (lane R-E over R-D's phones contract). The feed controller and the refusal copy live in @goat2/client
// (phonesFeed.ts, Part 3 slice 5A) so Web and Mobile share them; this module keeps the Web import path and supplies the
// Web machine noun ("Mac", "PC", ...) to the copy that names this machine.
import { PHONE_PAIRING_OUTCOME_COPY, phoneCommandMessage as phoneCommandMessageFor, phonesFullMessage, type CommandResult } from "@goat2/client";
import { machineNounEn } from "../i18n/machine.ts";

export { PhonesFeedController, type PhonePairing, type PhonePairingEnd, type PhonesFeed } from "@goat2/client";

/** How a pairing shown to the person ended (accepted needs no line: the phone joins the list). */
export const PAIRING_OUTCOME: Readonly<Record<string, string>> = {
  ...PHONE_PAIRING_OUTCOME_COPY,
  get full() {
    return phonesFullMessage(machineNounEn());
  },
};

/** What a phone command's refusal says to the person; null when it went through. */
export function phoneCommandMessage(result: CommandResult): string | null {
  return phoneCommandMessageFor(result, machineNounEn());
}
