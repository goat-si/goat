import { useGT } from "gt-react";
import { useDeferredValue, useRef, useState } from "react";
import { AuthOrchestrationOperateScope, AuthSettingsWriteScope } from "@goat2/contracts";
import { mergeWithDefaultKeybindings } from "@goat2/client/runtime/shared/keybindings";
import { FileJsonIcon, PlusIcon } from "~/components/solar";
import { isAtomCommandInterrupted, squashAtomCommandFailure } from "~/lib/atomCommands.ts";
import { useLocation } from "~/npm-shims/tanstack-react-router.tsx";
import { useOpenInPreferredEditor } from "../../editorPreferences";
import { isElectron } from "../../electronEnv";
import { useClientSettings } from "../../hooks/useSettings";
import { localizeFixedMessage } from "../../settings/fixedMessages.ts";
import {
  type KeybindingRowActions,
  KeybindingsGroups,
  NewKeybindingSettingsRow,
} from "../../settings/keybindings/KeybindingRows.tsx";
import { useKeybindingMutations } from "../../settings/keybindings/useKeybindingMutations.ts";
import {
  readEnvironmentScope,
  useEnvironmentScope,
  useEnvironmentsWithScope,
} from "../../state/session";
import { Button } from "../ui/button";
import { toastManager } from "../ui/toast";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../ui/tooltip";
import {
  BrowserKeybindingNotice,
  keybindingAnchorIds,
  KeybindingsGroupsSkeleton,
  KeybindingsSearchInput,
} from "./KeybindingSettingsParts";
import {
  buildKeybindingCommandOptions,
  buildKeybindingRows,
  buildWhenVariableOptions,
  filterKeybindingRows,
  groupKeybindingRows,
} from "./KeybindingsSettings.logic";
import { SettingsGroup } from "./SettingsGroup";
import { SettingsPageContainer, SettingsSection } from "./settingsLayout";
import { useSettingsScope } from "./SettingsScopeContext";
import { useKeybindingDisplayLabel } from "./useKeybindingDisplayLabel";
import { useTranslatedSearchableSetting } from "./useTranslatedSearchableSetting";

// Cache rows in a separate hook so the compiler does not rebuild them per search keystroke.
function useKeybindingCatalog() {
  const sendShortcut = useClientSettings((settings) => settings.sendShortcut);
  const serverKeybindings = useSettingsScope().environment?.serverConfig?.keybindings;
  const merged = mergeWithDefaultKeybindings(serverKeybindings ?? []);
  return {
    commandOptions: buildKeybindingCommandOptions(merged),
    allRows: buildKeybindingRows(merged, navigator.platform, sendShortcut),
  };
}

export function KeybindingsSettingsPanel() {
  const gt = useGT();
  const setting = useTranslatedSearchableSetting();
  const labelForCommand = useKeybindingDisplayLabel();
  const { environment: primaryEnvironment, connectedEnvironments } = useSettingsScope();
  const canOpenKeybindingsFile = useEnvironmentScope(
    primaryEnvironment?.environmentId ?? null,
    AuthOrchestrationOperateScope,
  );
  const writableIds = useEnvironmentsWithScope(connectedEnvironments, AuthSettingsWriteScope);
  const canWriteSettings =
    connectedEnvironments.length > 0 &&
    connectedEnvironments.every((target) => writableIds.has(target.environmentId));
  const keybindingsConfigPath = primaryEnvironment?.serverConfig?.keybindingsConfigPath ?? null;
  const availableEditors = primaryEnvironment?.serverConfig?.availableEditors ?? [];
  const openInPreferredEditor = useOpenInPreferredEditor(
    primaryEnvironment?.environmentId ?? null,
    availableEditors,
  );
  const [query, setQuery] = useState("");
  const searchInputRef = useRef<HTMLInputElement>(null);
  const [isAddingBinding, setIsAddingBinding] = useState(false);
  const { savingCommand, saveKeybinding, removeKeybinding, unassignKeybinding, resetKeybinding } =
    useKeybindingMutations({
      primaryEnvironment,
      connectedEnvironments,
      onSaved: () => setIsAddingBinding(false),
    });
  const searchTargetId = useLocation({ select: (location) => location.hash.replace(/^#/, "") });
  const [handledSearchTargetId, setHandledSearchTargetId] = useState(searchTargetId);

  if (searchTargetId !== handledSearchTargetId) {
    setHandledSearchTargetId(searchTargetId);
    if (searchTargetId.startsWith("keybinding-")) setQuery("");
  }
  const whenVariables = buildWhenVariableOptions();
  const { commandOptions, allRows } = useKeybindingCatalog();
  const rows = filterKeybindingRows(allRows, query, labelForCommand);
  const groups = groupKeybindingRows(rows);
  // Building every row takes a long frame, so the page opens at once and the list fills in
  // without blocking input. A search the user types renders the same way.
  const shownGroups = useDeferredValue(groups, null);
  const anchorIds = keybindingAnchorIds(rows);

  const openKeybindingsFile = () => {
    if (
      !keybindingsConfigPath ||
      !primaryEnvironment ||
      !readEnvironmentScope(primaryEnvironment.environmentId, AuthOrchestrationOperateScope)
    )
      return;
    void (async () => {
      const result = await openInPreferredEditor(keybindingsConfigPath);
      if (result._tag === "Success" || isAtomCommandInterrupted(result)) {
        return;
      }
      const error = squashAtomCommandFailure(result);
      toastManager.add({
        title: gt("Unable to open keybindings file"),
        description:
          error instanceof Error ? localizeFixedMessage(error.message) : gt("The keybindings file was not opened."),
        type: "error",
      });
    })();
  };

  const cancelAdd = () => setIsAddingBinding(false);

  const rowActions: KeybindingRowActions = {
    allRows,
    variables: whenVariables,
    onSave: saveKeybinding,
    onReset: resetKeybinding,
    onUnassign: unassignKeybinding,
    onRemove: removeKeybinding,
  };

  return (
    <SettingsPageContainer>
      <SettingsSection
        {...setting("keybindings")}
        headerAction={!isElectron ? <BrowserKeybindingNotice /> : null}
      >
        <div className="flex flex-wrap items-center gap-2 px-3 py-3 sm:px-4">
          <KeybindingsSearchInput query={query} onChange={setQuery} inputRef={searchInputRef} />
          <Button
            type="button"
            variant="outline"
            disabled={isAddingBinding || !canWriteSettings}
            onClick={() => setIsAddingBinding(true)}
          >
            <PlusIcon aria-hidden className="size-4" />
            {gt("Add keybinding")}
          </Button>
          <Tooltip>
            <TooltipTrigger
              render={
                <Button
                  type="button"
                  variant="outline"
                  size="icon"
                  disabled={!keybindingsConfigPath || !canOpenKeybindingsFile}
                  onClick={openKeybindingsFile}
                  aria-label={gt("Open keybindings.json")}
                >
                  <FileJsonIcon aria-hidden className="size-4" />
                </Button>
              }
            />
            <TooltipPopup side="top">{gt("Open keybindings.json")}</TooltipPopup>
          </Tooltip>
        </div>
      </SettingsSection>

      {!canWriteSettings ? (
        <p className="text-xs text-muted-foreground">
          {connectedEnvironments.length === 0
            ? gt("Connect an environment to change keybindings.")
            : gt("This connection can view keybindings but cannot change them.")}
        </p>
      ) : null}
      <div inert={!canWriteSettings} className="flex flex-col gap-8">
        {isAddingBinding ? (
          <SettingsGroup>
            <NewKeybindingSettingsRow
              commandOptions={commandOptions}
              allRows={allRows}
              variables={whenVariables}
              isSaving={savingCommand !== null}
              onSave={saveKeybinding}
              onCancel={cancelAdd}
            />
          </SettingsGroup>
        ) : null}

        {shownGroups === null ? (
          <KeybindingsGroupsSkeleton />
        ) : shownGroups.length > 0 ? (
          <KeybindingsGroups
            groups={shownGroups}
            anchorIds={anchorIds}
            savingCommand={savingCommand}
            {...rowActions}
          />
        ) : (
          <SettingsGroup>
            <div className="px-4 py-12 text-center text-sm text-muted-foreground">
              {gt("No keybindings match your search.")}
            </div>
          </SettingsGroup>
        )}
      </div>
    </SettingsPageContainer>
  );
}
