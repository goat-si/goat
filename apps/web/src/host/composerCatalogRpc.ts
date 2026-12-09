// Web shim over @goat2/client composerCatalogRpc (the `$` skills and `@` Computer Use target codecs and the
// fake-host scenes' defaults).
import type {
  ComposerSkillCatalog,
  ComposerSkillEntry,
  ComputerUseTargets,
  CuApp,
  CuWindow,
  SkillSourceKind,
} from "@goat2/client";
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
