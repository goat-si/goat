import type { deriveGoatBotModelSettings } from "@goat2/client-runtime/goatBot";
import {
  PROVIDER_DISPLAY_NAMES,
  ProviderDriverKind,
  type ModelSelection,
  type ServerSettings,
  type ServerSettingsPatch,
} from "@goat2/contracts";
import { formatModelSlugName } from "@goat2/shared/model";

import type { GoatBotNextModel } from "./deferredProviderSwitch";

type GoatBotModelSettings = ReturnType<typeof deriveGoatBotModelSettings>;
type ProviderInstances = ServerSettings["providerInstances"];

const AUTOMATIC = "automatic";
const SAME_AS_MAIN = "same";

export interface GoatBotModelMenuItem {
  readonly id: string;
  readonly title: string;
  readonly subtitle: string;
  readonly selected: boolean;
}

/** Format a raw model slug into a readable label before the provider catalog arrives. */
function formatFallbackModelLabel(modelSlug: string): string {
  const stripped = modelSlug.replace(/^(?:[^\s/]+\/)+(?=\S)/, "");
  return formatModelSlugName(stripped);
}

/** The provider name a person knows for a selection: its ready choice's, else its provider entry's. */
function providerLabelOf(state: GoatBotModelSettings, selection: ModelSelection): string {
  return (
    state.choices.find((choice) => choice.instanceId === selection.instanceId)?.providerLabel ??
    state.entries.find((entry) => entry.instanceId === selection.instanceId)?.displayName ??
    selection.instanceId
  );
}

/**
 * The provider a selection runs on, for its icon (display-only; never mutates the sent selection).
 * Falls back to settings.providerInstances and built-in default instance IDs while providers load.
 */
function providerOf(
  state: GoatBotModelSettings,
  selection: ModelSelection,
  providerInstances?: ProviderInstances,
): ProviderDriverKind | null {
  const fromEntry = state.entries.find((entry) => entry.instanceId === selection.instanceId)?.driverKind;
  if (fromEntry !== undefined) return fromEntry;
  const fromSettings = providerInstances?.[selection.instanceId]?.driver;
  if (fromSettings !== undefined) return fromSettings;
  const id = String(selection.instanceId);
  if (id === "claude") return ProviderDriverKind.make("claudeAgent");
  if (Object.prototype.hasOwnProperty.call(PROVIDER_DISPLAY_NAMES, id)) {
    return ProviderDriverKind.make(id);
  }
  return null;
}

/** The main bot's chosen model for its next turn; null while it follows Automatic. */
function mainNextModel(state: GoatBotModelSettings): GoatBotNextModel | null {
  return state.separate
    ? { selection: state.selection, providerLabel: providerLabelOf(state, state.selection) }
    : null;
}

/** The header menu: Automatic first, then every ready model, with the current one marked. */
export function goatBotModelMenu(
  state: GoatBotModelSettings,
  botName = "GOAT Bot",
  providerInstances?: ProviderInstances,
) {
  const current = state.choices.find(
    (choice) =>
      choice.instanceId === state.selection.instanceId && choice.model === state.selection.model,
  );
  const modelName = current?.label ?? formatFallbackModelLabel(state.selection.model);
  const items: GoatBotModelMenuItem[] = [
    {
      id: AUTOMATIC,
      title: "Automatic",
      subtitle: state.automaticDescription,
      selected: !state.separate,
    },
    ...state.choices.map((choice) => ({
      id: choice.key,
      title: choice.label,
      subtitle: choice.providerLabel,
      selected: state.separate && choice === current,
    })),
  ];
  return {
    label: modelName,
    accessibilityLabel: `${botName} model: ${modelName}${state.separate ? "" : " (automatic)"}`,
    provider: providerOf(state, state.selection, providerInstances),
    items,
    next: mainNextModel(state),
  };
}

/** The settings change for a menu choice, or null when it is already in effect. */
export function goatBotModelMenuPatch(
  state: GoatBotModelSettings,
  id: string,
): ServerSettingsPatch | null {
  if (id === AUTOMATIC) return state.separate ? { goatBotModelSelection: null } : null;
  const choice = state.choices.find((entry) => entry.key === id);
  if (!choice) return null;
  const unchanged =
    state.separate &&
    state.selection.instanceId === choice.instanceId &&
    state.selection.model === choice.model;
  return unchanged ? null : { goatBotModelSelection: choice.selection };
}

const sameModel = (left: ModelSelection | null, right: ModelSelection) =>
  left !== null && left.instanceId === right.instanceId && left.model === right.model;

/**
 * A member bot's header menu: the main bot's model first, then every ready model. The label is the
 * model its next turn really uses, its own or the main bot's.
 */
export function goatBotMemberModelMenu(
  state: GoatBotModelSettings,
  member: { readonly name: string; readonly defaultModelSelection: ModelSelection | null },
  mainName: string,
  providerInstances?: ProviderInstances,
) {
  const own = member.defaultModelSelection;
  const label =
    own === null
      ? goatBotModelMenu(state, mainName, providerInstances).label
      : (state.choices.find((choice) => sameModel(own, choice.selection))?.label ??
        formatFallbackModelLabel(own.model));
  const items: GoatBotModelMenuItem[] = [
    {
      id: SAME_AS_MAIN,
      title: `Same as ${mainName}`,
      subtitle: state.summaryLabel,
      selected: own === null,
    },
    ...state.choices.map((choice) => ({
      id: choice.key,
      title: choice.label,
      subtitle: choice.providerLabel,
      selected: sameModel(own, choice.selection),
    })),
  ];
  return {
    label,
    accessibilityLabel: `${member.name} model: ${label}${own === null ? ` (same as ${mainName})` : ""}`,
    provider: providerOf(state, own ?? state.selection, providerInstances),
    items,
    // A member on the main bot's model takes the main bot's own menu's next model (goatBotModelPillMenu): this
    // machine's settings do not hold the main bot's profile model on a GOAT 2 host.
    followsMain: own === null,
    next: own === null ? null : { selection: own, providerLabel: providerLabelOf(state, own) },
  };
}

/** A member's model for a menu choice: null for the main bot's, undefined when nothing changes. */
export function goatBotMemberModelChoice(
  state: GoatBotModelSettings,
  current: ModelSelection | null,
  id: string,
): ModelSelection | null | undefined {
  if (id === SAME_AS_MAIN) return current === null ? undefined : null;
  const choice = state.choices.find((entry) => entry.key === id);
  if (!choice || sameModel(current, choice.selection)) return undefined;
  return choice.selection;
}
