// The rows of Settings > Shortcuts: existing shortcuts by group, and the row that adds one.
import type { KeyboardEvent } from "react";
import { useGT, useMessages } from "gt-react";
import type { KeybindingCommand, ServerUpsertKeybindingInput } from "@goat2/contracts";
import { KeybindingPill } from "../../components/settings/KeybindingPill";
import {
  KeybindingConflictWarning,
  KeybindingHoverSlot,
  KeybindingPillButton,
  KeybindingRowTitle,
} from "../../components/settings/KeybindingSettingsParts";
import {
  commandLabel,
  type KeybindingCommandOption,
  type KeybindingGroup,
  type KeybindingRow,
  type WhenVariableOption,
} from "../../components/settings/KeybindingsSettings.logic";
import { SettingsRow, SettingsSection } from "../../components/settings/settingsLayout";
import { useKeybindingDisplayLabel } from "../../components/settings/useKeybindingDisplayLabel";
import { EllipsisIcon, XIcon } from "../../components/solar";
import { Button } from "../../components/ui/button";
import {
  Combobox,
  ComboboxEmpty,
  ComboboxItem,
  ComboboxList,
  ComboboxPopup,
  ComboboxSearchInput,
  ComboboxTrigger,
} from "../../components/ui/combobox";
import { Input } from "../../components/ui/input";
import { Kbd } from "../../components/ui/kbd";
import { Menu, MenuItem, MenuPopup, MenuTrigger } from "../../components/ui/menu";
import { SelectButton } from "../../components/ui/select";
import { Tooltip, TooltipPopup, TooltipTrigger } from "../../components/ui/tooltip";
import { formatShortcutLabel } from "../../keybindings";
import { WhenClauseControl } from "./KeybindingWhenEditor.tsx";
import {
  type KeybindingRowEditor,
  type NewKeybindingDraft,
  useKeybindingRowEditor,
  useNewKeybindingDraft,
} from "./useKeybindingDrafts.ts";

export interface KeybindingRowActions {
  allRows: ReadonlyArray<KeybindingRow>;
  variables: ReadonlyArray<WhenVariableOption>;
  onSave: (input: ServerUpsertKeybindingInput) => void;
  onReset: (row: KeybindingRow) => void;
  onUnassign: (row: KeybindingRow) => void;
  onRemove: (row: KeybindingRow) => void;
}

type KeybindingRowProps = KeybindingRowActions & {
  row: KeybindingRow;
  isSaving: boolean;
  anchorId?: string | undefined;
};

function ShortcutInput({
  label,
  keyDraft,
  isRecording,
  autoFocus = false,
  onRecordingChange,
  onKeyDraftChange,
  onKeyDown,
}: {
  label: string;
  keyDraft: string;
  isRecording: boolean;
  autoFocus?: boolean;
  onRecordingChange: (isRecording: boolean) => void;
  onKeyDraftChange: (keyDraft: string) => void;
  onKeyDown: (event: KeyboardEvent<HTMLInputElement>) => void;
}) {
  const gt = useGT();
  return (
    <Input
      data-keybinding-capture=""
      autoFocus={autoFocus}
      aria-label={gt("Keybinding for {command}", { command: label })}
      value={isRecording ? "" : keyDraft}
      placeholder={isRecording ? gt("Press shortcut") : gt("Unassigned")}
      size="sm"
      font="mono"
      className="w-44"
      onFocus={() => onRecordingChange(true)}
      onBlur={() => onRecordingChange(false)}
      onChange={(event) => onKeyDraftChange(event.currentTarget.value)}
      onKeyDown={onKeyDown}
    />
  );
}

function WhenField({
  label,
  draft,
  variables,
}: {
  label: string;
  draft: KeybindingRowEditor | NewKeybindingDraft;
  variables: ReadonlyArray<WhenVariableOption>;
}) {
  const gt = useGT();
  return (
    <span className="flex h-6 items-center gap-1.5">
      <span className="text-xs leading-none text-secondary-label">
        {gt("When", { $context: "Condition under which a keyboard shortcut is active" })}
      </span>
      <WhenClauseControl
        label={label}
        expression={draft.whenDraftExpression}
        value={draft.whenDraft}
        variables={variables}
        onChange={(whenDraft) => draft.setDraft({ whenDraft })}
        onValidityChange={(isWhenDraftValid) => draft.setDraft({ isWhenDraftValid })}
      />
    </span>
  );
}

function KeybindingKeyControl({
  row,
  editor,
  isSaving,
}: {
  row: KeybindingRow;
  editor: KeybindingRowEditor;
  isSaving: boolean;
}) {
  const {
    keyDraft,
    isRecording,
    isDirty,
    isWhenDraftValid,
    setDraft,
    setKeyDraft,
    save,
    captureKeybinding,
    pillRef,
  } = editor;
  const gt = useGT();
  const labelForCommand = useKeybindingDisplayLabel();
  const showPill = !isRecording && keyDraft === row.key && row.key.length > 0 && !isDirty;
  return (
    <>
      {isDirty ? (
        <Button
          size="sm"
          disabled={isSaving || keyDraft.trim().length === 0 || !isWhenDraftValid}
          onClick={save}
        >
          {isSaving ? gt("Saving") : gt("Save")}
        </Button>
      ) : null}
      {showPill ? (
        <KeybindingPillButton
          buttonRef={pillRef}
          onClick={() => setDraft({ isRecording: true })}
          label={gt("Edit shortcut for {command}: {shortcut}", {
            command: labelForCommand(row.command),
            shortcut: row.isUnassigned
              ? gt("Unassigned")
              : formatShortcutLabel(row.binding.shortcut),
          })}
        >
          {row.isUnassigned ? (
            <span className="text-sm text-muted-foreground">{gt("Unassigned")}</span>
          ) : (
            <KeybindingPill shortcut={row.binding.shortcut} />
          )}
        </KeybindingPillButton>
      ) : (
        <ShortcutInput
          label={labelForCommand(row.command)}
          keyDraft={keyDraft}
          isRecording={isRecording}
          autoFocus={isRecording}
          onRecordingChange={(recording) => setDraft({ isRecording: recording })}
          onKeyDraftChange={setKeyDraft}
          onKeyDown={captureKeybinding}
        />
      )}
    </>
  );
}

function KeybindingRowMenu({
  row,
  isSaving,
  onReset,
  onUnassign,
  onRemove,
}: {
  row: KeybindingRow;
  isSaving: boolean;
  onReset: (row: KeybindingRow) => void;
  onUnassign: (row: KeybindingRow) => void;
  onRemove: (row: KeybindingRow) => void;
}) {
  const gt = useGT();
  const labelForCommand = useKeybindingDisplayLabel();
  const canReset = row.source === "Custom" && row.defaultKey !== null;
  const canUnassign = row.source === "Default";
  const canRemove = row.source !== "Default" && !row.isUnassigned;
  return (
    <Menu>
      <MenuTrigger
        render={
          <Button
            type="button"
            variant="ghost-muted"
            size="icon-sm"
            disabled={isSaving}
            aria-label={gt("Actions for {command}", { command: labelForCommand(row.command) })}
          />
        }
      >
        <EllipsisIcon className="size-3.5" />
      </MenuTrigger>
      <MenuPopup align="end">
        {canReset ? (
          <MenuItem disabled={isSaving} onClick={() => onReset(row)}>
            {gt("Reset to default")}
          </MenuItem>
        ) : null}
        {canUnassign ? (
          <MenuItem variant="destructive" disabled={isSaving} onClick={() => onUnassign(row)}>
            {gt("Unassign")}
          </MenuItem>
        ) : null}
        {canRemove ? (
          <MenuItem variant="destructive" disabled={isSaving} onClick={() => onRemove(row)}>
            {gt("Remove")}
          </MenuItem>
        ) : null}
      </MenuPopup>
    </Menu>
  );
}

function KeybindingSettingsRow(props: KeybindingRowProps) {
  const gt = useGT();
  const labelForCommand = useKeybindingDisplayLabel();
  const { row, isSaving, anchorId, allRows, variables, onSave, onReset, onUnassign, onRemove } =
    props;
  const editor = useKeybindingRowEditor({ row, allRows, onSave });

  return (
    <SettingsRow
      id={anchorId}
      className="group/row rounded-none"
      title={<KeybindingRowTitle row={row} />}
      description={
        row.isUnassigned && !editor.isDirty ? (
          gt("No keyboard shortcut assigned. Click Unassigned to set one.")
        ) : (
          <WhenField label={labelForCommand(row.command)} draft={editor} variables={variables} />
        )
      }
      control={
        <div className="flex flex-wrap items-center justify-end gap-1.5">
          <KeybindingConflictWarning labels={editor.conflictLabels} />
          <KeybindingHoverSlot>
            <KeybindingRowMenu
              row={row}
              isSaving={isSaving}
              onReset={onReset}
              onUnassign={onUnassign}
              onRemove={onRemove}
            />
          </KeybindingHoverSlot>
          <KeybindingKeyControl row={row} editor={editor} isSaving={isSaving} />
        </div>
      }
    />
  );
}

interface NewKeybindingProps {
  commandOptions: ReadonlyArray<KeybindingCommandOption>;
  allRows: ReadonlyArray<KeybindingRow>;
  variables: ReadonlyArray<WhenVariableOption>;
  isSaving: boolean;
  onSave: (input: ServerUpsertKeybindingInput) => void;
  onCancel: () => void;
}

function NewKeybindingCommandSelect({
  draft,
  commandOptions,
  allRows,
  className,
}: {
  draft: NewKeybindingDraft;
  commandOptions: ReadonlyArray<KeybindingCommandOption>;
  allRows: ReadonlyArray<KeybindingRow>;
  className?: string | undefined;
}) {
  const gt = useGT();
  const labelForCommand = useKeybindingDisplayLabel();
  const shortcutsByCommand = new Map<
    KeybindingCommand,
    Array<{ id: string; label: string; when: string }>
  >();
  for (const row of allRows) {
    for (const label of row.previewLabels) {
      const shortcuts = shortcutsByCommand.get(row.command) ?? [];
      shortcuts.push({ id: `${row.id}:${label}`, label, when: row.when });
      shortcutsByCommand.set(row.command, shortcuts);
    }
  }
  return (
    <Combobox
      items={commandOptions}
      defaultOpen
      itemToStringLabel={labelForCommand}
      filter={(command, query) =>
        `${command} ${commandLabel(command)} ${labelForCommand(command)}`
          .toLowerCase()
          .includes(query.trim().toLowerCase())
      }
      autoHighlight
      value={draft.commandDraft || null}
      onValueChange={(value) => value && draft.setCommandDraft(value)}
    >
      <ComboboxTrigger
        aria-label={gt("Command")}
        render={<SelectButton size="sm" />}
        className={className}
      >
        {draft.commandDraft ? labelForCommand(draft.commandDraft) : gt("Command")}
      </ComboboxTrigger>
      <ComboboxPopup aria-label={gt("Command")} className="w-96">
        <ComboboxSearchInput autoFocus placeholder={gt("Search")} aria-label={gt("Search")} />
        <ComboboxEmpty>{gt("No results found.")}</ComboboxEmpty>
        <ComboboxList>
          {(command: KeybindingCommandOption) => {
            const shortcuts = shortcutsByCommand.get(command);
            return (
              <ComboboxItem key={command} value={command}>
                <div className="flex min-w-0 flex-1 items-center justify-between gap-3">
                  <span>{labelForCommand(command)}</span>
                  {shortcuts && (
                    <span className="flex shrink-0 flex-col items-end gap-1">
                      {shortcuts.map((shortcut) => (
                        <Kbd key={shortcut.id} title={shortcut.when || undefined}>
                          {shortcut.label}
                        </Kbd>
                      ))}
                    </span>
                  )}
                </div>
              </ComboboxItem>
            );
          }}
        </ComboboxList>
      </ComboboxPopup>
    </Combobox>
  );
}

function NewKeybindingCancelIcon({
  isSaving,
  onCancel,
}: {
  isSaving: boolean;
  onCancel: () => void;
}) {
  const gt = useGT();
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            type="button"
            variant="ghost-muted"
            size="icon-sm"
            disabled={isSaving}
            aria-label={gt("Cancel new keybinding")}
            onClick={onCancel}
          />
        }
      >
        <XIcon className="size-3.5" />
      </TooltipTrigger>
      <TooltipPopup side="top">{gt("Cancel")}</TooltipPopup>
    </Tooltip>
  );
}

export function NewKeybindingSettingsRow(props: NewKeybindingProps) {
  const gt = useGT();
  const { commandOptions, allRows, variables, isSaving, onSave, onCancel } = props;
  const draft = useNewKeybindingDraft({ allRows, onSave });

  return (
    <SettingsRow
      className="bg-muted/15"
      title={gt("New keybinding")}
      description={<WhenField label={draft.commandLabelText} draft={draft} variables={variables} />}
    >
      {/* Below the title: beside it, these controls left the title a column of two or three letters. */}
      <div className="flex flex-wrap items-center gap-2 pt-3 pb-2">
        <NewKeybindingCommandSelect
          draft={draft}
          commandOptions={commandOptions}
          allRows={allRows}
          className="w-56"
        />
        <KeybindingConflictWarning labels={draft.conflictLabels} />
        <ShortcutInput
          label={draft.commandLabelText}
          keyDraft={draft.keyDraft}
          isRecording={draft.isRecording}
          onRecordingChange={(isRecording) => draft.setDraft({ isRecording })}
          onKeyDraftChange={(keyDraft) => draft.setDraft({ keyDraft })}
          onKeyDown={draft.captureKeybinding}
        />
        <Button size="sm" disabled={isSaving || !draft.canSave} onClick={draft.save}>
          {isSaving ? gt("Saving") : gt("Save")}
        </Button>
        <NewKeybindingCancelIcon isSaving={isSaving} onCancel={onCancel} />
      </div>
    </SettingsRow>
  );
}

interface KeybindingsGroupsProps extends KeybindingRowActions {
  groups: ReadonlyArray<KeybindingGroup>;
  anchorIds: ReadonlyMap<string, string>;
  savingCommand: KeybindingCommand | null;
}

export function KeybindingsGroups(props: KeybindingsGroupsProps) {
  const m = useMessages();
  const { groups, anchorIds, savingCommand, ...rowActions } = props;
  return groups.map((group) => (
    <SettingsSection key={group.id} id={`keybindings-${group.id}`} title={m(group.title)}>
      {group.rows.map((row) => (
        <KeybindingSettingsRow
          key={row.id}
          row={row}
          anchorId={anchorIds.get(row.id)}
          isSaving={savingCommand === row.command}
          {...rowActions}
        />
      ))}
    </SettingsSection>
  ));
}
