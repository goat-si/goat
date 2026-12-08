import { fallbackTranslate, type SafeGTFn } from "../../i18n/safeGT";

/** What the chat says under its header for each GOAT Bot availability. */
export function availabilityCopy(
  mainName: string,
  openName: string,
  gt: SafeGTFn = fallbackTranslate,
) {
  return {
    ready: gt("Answers here, works in its own threads"),
    connecting: gt("Connecting to {mainName}…", { mainName }),
    home_offline: gt("{mainName}’s computer is offline.", { mainName }),
    offline: gt(
      "{mainName}'s computer is offline. Messages will be available when it reconnects.",
      { mainName },
    ),
    unsupported: gt("Update the server to use GOAT Bot here."),
    permission: gt("This connection does not have permission to message GOAT Bot."),
    legacy_active: gt("Your global agent is still working. Check again when it finishes."),
    error: gt("Couldn't reach {openName}", { openName }),
  };
}
