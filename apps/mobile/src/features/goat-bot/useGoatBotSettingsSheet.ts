import type { RuntimeMode, ServerConfig } from "@goat2/contracts";
import { StackActions, useFocusEffect, useNavigation } from "@react-navigation/native";
import { useCallback, useEffect, useLayoutEffect, useRef, type RefObject } from "react";

import type { ComposerEditorHandle } from "../../components/ComposerEditor";
import { buildModelOptions, type ModelOption } from "../../lib/modelOptions";
import { useStableCallback } from "../../lib/useStableCallback";
import { useEnvironmentServerConfig } from "../../state/entities";
import {
  useExistingThreadSettingsRoutePresentation,
  useExistingThreadSettingsRouteOwner,
} from "../threads/existing-thread-settings-route";
import { useThreadSettingsSheetPresentation } from "../threads/use-thread-settings-sheet-presentation";
import { createGoatBotSettingsSession } from "./goatBotSettingsSession";
import type { GoatBotModelPillMenu } from "./goatBotModelPillMenu";

interface ModelOptionsCache {
  readonly config: ServerConfig;
  readonly selectionKey: string;
  readonly options: ReadonlyArray<ModelOption>;
}

/** Who owns the presented settings session, or null when none is presented: read by the chat under it. */
export function useGoatBotPresentedSettingsOwner(): string | null {
  return useExistingThreadSettingsRouteOwner();
}

export function useGoatBotSettingsSheet(input: {
  readonly menu: GoatBotModelPillMenu | null;
  readonly ownerId: string;
  readonly editorRef: RefObject<ComposerEditorHandle | null>;
  readonly prompt: string;
  readonly onPromptChange: (prompt: string) => void;
  readonly runtimeMode: RuntimeMode | null;
  readonly onUpdateRuntimeMode?: ((mode: RuntimeMode) => void) | undefined;
}) {
  const navigation = useNavigation();
  const route = useExistingThreadSettingsRoutePresentation();
  const presentation = useThreadSettingsSheetPresentation({ editorRef: input.editorRef, isEditorFocused: false });
  const localConfig = useEnvironmentServerConfig(input.menu?.environmentId ?? null);
  const config = input.menu?.relay?.config ?? localConfig;
  const menu = input.menu;
  const selection = menu?.selection;
  const inherited = menu?.items.find((item) => item.id === "same" || item.id === "automatic");
  const selectionKey = JSON.stringify(selection ?? null);
  const presentable = Boolean(
    menu?.environmentId && selection && menu.selectSelection && (menu.canChange || menu.saving) && config,
  );
  // The model list walks every provider and model. It is built when the sheet is first presented and
  // reused while this chat shows the same config and model; a closed sheet or a model that cannot
  // change builds none.
  const built = useRef<ModelOptionsCache | null>(null);
  // Built only when the sheet shows, with the words in the box then: typing builds no session.
  const buildSession = () => {
    if (!presentable || !menu?.environmentId || !selection || !menu.selectSelection || !config) return null;
    if (built.current?.config !== config || built.current.selectionKey !== selectionKey) {
      built.current = { config, selectionKey, options: buildModelOptions(config, selection, undefined, null) };
    }
    return createGoatBotSettingsSession({
      ownerId: input.ownerId,
      environmentId: menu.environmentId,
      selection,
      options: built.current.options,
      runtimeMode: input.runtimeMode,
      onUpdateRuntimeMode: input.onUpdateRuntimeMode,
      prompt: input.prompt,
      onPromptChange: input.onPromptChange,
      select: menu.selectSelection,
      inheritedModelChoice: inherited ? { label: inherited.title, selected: inherited.selected, select: () => menu.select(inherited.id) } : undefined,
    });
  };
  const current = useRef({ buildSession, route, presentation });
  useEffect(() => { current.current = { buildSession, route, presentation }; });
  // Replacing the keyed draft pane retires its settings button before a delayed tap can publish an old prompt.
  const mounted = useRef(false);
  useLayoutEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      built.current = null;
      current.current.route.clear(input.ownerId);
    };
  }, [input.ownerId]);
  const pushed = useRef(false);
  useEffect(() => {
    const value = current.current;
    if (!presentation.isActive) return;
    const session = value.buildSession();
    if (session) value.route.present(session);
    else value.route.clear(input.ownerId);
  }, [presentation.isActive, selectionKey, input.prompt, input.runtimeMode, input.onUpdateRuntimeMode, input.ownerId, menu?.canChange, menu?.saving, menu?.environmentId, inherited?.selected, inherited?.title, config]);
  useEffect(() => {
    if (!presentation.isVisible || pushed.current) return;
    pushed.current = true;
    navigation.dispatch(StackActions.push("ThreadSettingsSheet"));
  }, [navigation, presentation.isVisible]);
  useFocusEffect(useCallback(() => {
    if (!pushed.current) return;
    pushed.current = false;
    current.current.presentation.onDismissed();
    current.current.route.clear(input.ownerId);
  }, [input.ownerId]));
  // One handler for the life of the chat, so the model control keeps its props while the person types.
  // A handler held from an earlier render opens nothing once the chat's model can no longer change.
  const open = useStableCallback(() => {
    if (!mounted.current || !menu?.canChange) return;
    const session = buildSession();
    if (!session) return;
    route.present(session);
    presentation.open();
  });
  return presentable && menu?.canChange ? open : undefined;
}
