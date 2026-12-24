// GOAT 2: split out of components/CommandPalette.tsx (the adapted v1 lift), code moved unchanged.
import { PaletteIcon, SquarePenIcon } from "../../components/solar";
import { useEffectEvent, useLayoutEffect } from "react";
import {
  ADDON_ICON_CLASS,
  type CommandPaletteOpenIntent,
} from "../../components/CommandPalette.logic";
import type { PaletteSessionBag } from "./usePaletteSession";
import type { PaletteAddProjectStateBag } from "./usePaletteAddProjectState";
import type { PaletteProjectRowsBag } from "./usePaletteProjectRows";
import type { PaletteViewNavigationBag } from "./usePaletteViewNavigation";
import "../../i18n/groups/palette.ts";
import { webT } from "../../i18n/index.ts";

/** Applies an open intent (search, add project, new thread in, change theme) after commit. */
type PaletteOpenIntentInput = Pick<
  PaletteSessionBag & PaletteAddProjectStateBag & PaletteProjectRowsBag & PaletteViewNavigationBag,
  | "browseNavigation"
  | "changeThemeItem"
  | "clearOpenIntent"
  | "cloneLookupGeneration"
  | "dispatchSearch"
  | "openAddProjectFlow"
  | "openIntent"
  | "projectThreadItems"
  | "pushPaletteView"
  | "setAddProjectCloneFlow"
  | "setAddProjectEnvironmentId"
  | "setIsRemoteProjectLookingUp"
  | "setLinkedThreadSearch"
  | "setNewProjectFlow"
>;

export function usePaletteOpenIntent(ctx: PaletteOpenIntentInput) {
  const {
    browseNavigation,
    changeThemeItem,
    clearOpenIntent,
    cloneLookupGeneration: cloneLookupGenerationRef,
    dispatchSearch,
    openAddProjectFlow,
    openIntent,
    projectThreadItems,
    pushPaletteView,
    setAddProjectCloneFlow,
    setAddProjectEnvironmentId,
    setIsRemoteProjectLookingUp,
    setLinkedThreadSearch,
    setNewProjectFlow,
  } = ctx;
  // Apply intents after commit but before paint because they clear parent state and may navigate.
  const projectThreadItemCount = projectThreadItems.length;
  const applyOpenIntent = useEffectEvent((intent: CommandPaletteOpenIntent) => {
    clearOpenIntent();
    browseNavigation.invalidate();
    cloneLookupGenerationRef.current += 1;
    setIsRemoteProjectLookingUp(false);
    setAddProjectEnvironmentId(null);
    setAddProjectCloneFlow(null);
    setNewProjectFlow(null);
    setLinkedThreadSearch(intent.kind === "search" ? intent : null);
    dispatchSearch({ type: "reset", query: intent.kind === "search" ? intent.query : "" });
    switch (intent.kind) {
      case "search":
        return;
      case "add-project":
        openAddProjectFlow();
        return;
      case "new-thread-in":
        pushPaletteView({
          addonIcon: <SquarePenIcon className={ADDON_ICON_CLASS} />,
          groups: [{ value: "projects", label: webT("search.palette.group.projects"), items: projectThreadItems }],
        });
        return;
      case "change-theme":
        pushPaletteView({
          addonIcon: <PaletteIcon className={ADDON_ICON_CLASS} />,
          groups: [
            {
              value: changeThemeItem !== null ? "themes" : "appearance",
              label: changeThemeItem !== null ? webT("palette.changeTheme") : webT("palette.changeAppearance"),
              items: [],
            },
          ],
        });
        return;
    }
  });
  // ratchet-allow react-effect-hooks -- GOAT 1's intent effect, moved from CommandPalette.tsx: it clears parent state and may navigate, so it runs after commit.
  useLayoutEffect(() => {
    if (openIntent === null) return;
    if (openIntent.kind === "new-thread-in" && projectThreadItemCount === 0) return;
    // oxlint-disable-next-line react/set-state-in-effect -- applying the intent dispatches to the parent reducer and can navigate, neither of which may run during render.
    applyOpenIntent(openIntent);
  }, [openIntent, projectThreadItemCount]);
  return {};
}

export type PaletteOpenIntentBag = ReturnType<typeof usePaletteOpenIntent>;
