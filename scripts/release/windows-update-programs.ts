import { WINDOWS_HELPER_OWNED_PROGRAMS } from "../../apps/desktop/src/updates/windowsHelperScript.ts";

/** Programs in the install folder a person runs. An update never ends them: it waits, then names them as what holds it back. */
export const WINDOWS_PERSON_RUN_PROGRAMS: readonly string[] = ["resources\\bin\\goat2.exe"];

/**
 * Refuses a Windows package with a program the update helper does not know (programs: windowsInstalledPrograms, exeName:
 * the app itself). The helper waits for every program that runs from the install folder and ends only the ones on its
 * list, so an unknown one that outlives GOAT holds each update back until it gives up. aside-acp.exe shipped that way.
 */
export function assertUpdateHelperKnowsPrograms(programs: readonly string[], exeName: string): void {
  const known = new Set([exeName, ...WINDOWS_HELPER_OWNED_PROGRAMS, ...WINDOWS_PERSON_RUN_PROGRAMS].map((rel) => rel.toLowerCase()));
  const unknown = programs.filter((rel) => !known.has(rel.toLowerCase()));
  if (unknown.length === 0) return;
  throw new Error(
    "The Windows update helper does not know " + unknown.join(", ") +
      ". Add a program GOAT starts to WINDOWS_HELPER_OWNED_PROGRAMS, or one a person runs to WINDOWS_PERSON_RUN_PROGRAMS.",
  );
}
