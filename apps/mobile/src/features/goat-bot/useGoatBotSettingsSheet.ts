import type { RuntimeMode } from "@goat2/contracts";
import { StackActions, useFocusEffect, useNavigation } from "@react-navigation/native";
import { useCallback, useEffect, useRef, type RefObject } from "react";

import type { ComposerEditorHandle } from "../../components/ComposerEditor";
import { buildModelOptions } from "../../lib/modelOptions";
import { useEnvironmentServerConfig } from "../../state/entities";
import { useExistingThreadSettingsRoutePresentation } from "../threads/existing-thread-settings-route";
import { useThreadSettingsSheetPresentation } from "../threads/use-thread-settings-sheet-presentation";
import { createGoatBotSettingsSession } from "./goatBotSettingsSession";
import type { GoatBotModelPillMenu } from "./goatBotModelPillMenu";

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
  const config = useEnvironmentServerConfig(input.menu?.environmentId ?? null);
  const menu = input.menu;
  const selection = menu?.selection;
  const inherited = menu?.items.find((item) => item.id === "same" || item.id === "automatic");
  const session = menu?.environmentId && selection && menu.selectSelection && (menu.canChange || menu.saving) && config
    ? createGoatBotSettingsSession({
        ownerId: input.ownerId,
        environmentId: menu.environmentId,
        selection,
        options: buildModelOptions(config, selection, undefined, null),
        runtimeMode: input.runtimeMode,
        onUpdateRuntimeMode: input.onUpdateRuntimeMode,
        prompt: input.prompt,
        onPromptChange: input.onPromptChange,
        select: menu.selectSelection,
        inheritedModelChoice: inherited ? { label: inherited.title, selected: inherited.selected, select: () => menu.select(inherited.id) } : undefined,
      })
    : null;
  const current = useRef({ session, route, presentation });
  useEffect(() => { current.current = { session, route, presentation }; });
  useEffect(() => () => current.current.route.clear(input.ownerId), [input.ownerId]);
  const pushed = useRef(false);
  const selectionKey = JSON.stringify(selection ?? null);
  useEffect(() => {
    const value = current.current;
    if (!presentation.isActive) return;
    if (value.session) value.route.present(value.session);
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
  return session === null || !menu?.canChange ? undefined : () => {
    current.current.route.present(session);
    current.current.presentation.open();
  };
}
