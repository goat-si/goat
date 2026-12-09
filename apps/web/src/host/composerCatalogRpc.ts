// Web shim over @goat2/client composerCatalogRpc (the `$` skills and `@` Computer Use target codecs and the
// fake-host scenes' defaults). isUnsupportedCommandError stays here until it moves to @goat2/client's
// commandAnswer.ts (Part 3 step 3 slice 3).
import type {
  ComposerSkillCatalog,
  ComposerSkillEntry,
  ComputerUseTargets,
  CuApp,
  CuWindow,
  SkillSourceKind,
} from "@goat2/client";
import type { CommandError } from "@goat2/contracts-rs";
import type * as Web from "../composer/composerCatalogTypes.ts";

export {
  DEFAULT_FAKE_COMPOSER_SKILLS,
  DEFAULT_FAKE_COMPUTER_USE_TARGETS,
  DEFAULT_FAKE_DESKTOP_APPS,
  composerSkillToWire,
  parseComposerSkillCatalog,
  parseComputerUseTargets,
  type ComposerSkillCatalogAnswer,
  type ComputerUseTargetsAnswer,
} from "@goat2/client";

type Same<A, B> = [A] extends [B] ? ([B] extends [A] ? true : false) : false;
type Holds<T extends true> = T;
/** Fails to compile when the web composer types and @goat2/client's copies drift apart. */
export type ComposerCatalogTypesMatch = [
  Holds<Same<Web.SkillSourceKind, SkillSourceKind>>,
  Holds<Same<Web.ComposerSkillEntry, ComposerSkillEntry>>,
  Holds<Same<Web.ComposerSkillCatalog, ComposerSkillCatalog>>,
  Holds<Same<Web.CuWindow, CuWindow>>,
  Holds<Same<Web.CuApp, CuApp>>,
  Holds<Same<Web.ComputerUseTargets, ComputerUseTargets>>,
];

export function isUnsupportedCommandError(error: CommandError | undefined): boolean {
  if (!error) return false;
  const code = error.code.toLowerCase();
  const reason = error.reason.toLowerCase();
  const msg = error.message.toLowerCase();
  return (
    code === "not_available" ||
    code === "unknown_command" ||
    code === "bad_frame" ||
    reason === "not_available" ||
    reason === "unknown_command" ||
    reason === "unsupported" ||
    reason === "bad_frame" ||
    msg.includes("unknown variant") ||
    msg.includes("unknown command") ||
    msg.includes("not supported") ||
    msg.includes("bad_frame")
  );
}
