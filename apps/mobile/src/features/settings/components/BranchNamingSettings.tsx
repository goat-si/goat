import { BranchNamingMode, type ServerSettingsPatch } from "@goat2/contracts";
import { useEffect, useEffectEvent, useRef } from "react";
import { View } from "react-native";

import { AppText as Text, AppTextInput } from "../../../components/ui/AppText";
import { useSafeGT, type SafeGTFn } from "../../../i18n/safeGT";
import { SettingsChoiceRow } from "./SettingsChoiceRow";
import { SettingsSection } from "./SettingsSection";

function branchNamingModeCopy(
  mode: BranchNamingMode,
  gt: SafeGTFn,
): { readonly label: string; readonly description: string } {
  switch (mode) {
    case "static":
      return {
        label: gt("Static prefix"),
        description: gt("Add your prefix to the generated branch name."),
      };
    case "semantic":
      return {
        label: gt("Semantic prefix"),
        description: gt("Let the model choose feat/, fix/, refactor/, or another prefix."),
      };
    case "custom":
      return {
        label: gt("Custom instructions"),
        description: gt("Generate the complete name with no added prefix or suffix."),
      };
  }
}

export function BranchNamingSettings(props: {
  mode: BranchNamingMode | null;
  prefix: string | null;
  instructions: string | null;
  disabled: boolean;
  onChange: (patch: ServerSettingsPatch) => void;
}) {
  const gt = useSafeGT();
  // Save on exit too: Android Back hides the keyboard without ending editing.
  type Field = "branchNamePrefix" | "branchNameInstructions";
  const drafts = useRef<Partial<Record<Field, { text: string; over: string | null }>>>({});
  const savedValue = (field: Field) =>
    field === "branchNamePrefix" ? props.prefix : props.instructions;
  const edit = (field: Field, text: string) => {
    drafts.current[field] = { text, over: savedValue(field) };
  };
  // Drop a draft typed over an older saved value: the updated value has already remounted its input.
  const take = (field: Field): ServerSettingsPatch => {
    const draft = drafts.current[field];
    delete drafts.current[field];
    const saved = savedValue(field);
    // Save even while disabled; the route queues behind pending writes and checks access.
    if (draft === undefined || draft.over !== saved) return {};
    const value = draft.text.trim();
    return saved === null || value !== saved ? { [field]: value } : {};
  };
  const send = (patch: ServerSettingsPatch) => {
    if (Object.keys(patch).length > 0) props.onChange(patch);
  };
  // One patch, because the screen drops writes while another is in flight.
  const saveDrafts = useEffectEvent(() =>
    send({ ...take("branchNamePrefix"), ...take("branchNameInstructions") }),
  );
  useEffect(() => () => saveDrafts(), []);
  return (
    <SettingsSection
      title={gt("Worktree branch naming")}
      trailing={
        props.mode === null ? <Text className="text-xs text-foreground-muted">{gt("Mixed")}</Text> : null
      }
    >
      {BranchNamingMode.literals.map((mode, index) => {
        const copy = branchNamingModeCopy(mode, gt);
        return (
          <SettingsChoiceRow
            key={mode}
            label={copy.label}
            description={copy.description}
            selected={props.mode === mode}
            separated={index > 0}
            disabled={props.disabled}
            onPress={() => props.onChange({ branchNamingMode: mode })}
          />
        );
      })}
      {props.mode === "static" ? (
        <View className="gap-2 px-4 py-3">
          <Text className="text-sm text-foreground-muted">
            {gt("Use goat or goat/ for goat/add-search. Leave empty for no prefix.")}
          </Text>
          <AppTextInput
            key={props.prefix}
            accessibilityLabel={gt("Branch prefix")}
            onChangeText={(text) => edit("branchNamePrefix", text)}
            defaultValue={props.prefix ?? ""}
            placeholder={props.prefix === null ? gt("Mixed") : gt("No prefix")}
            editable={!props.disabled}
            autoCapitalize="none"
            autoCorrect={false}
            className="min-h-11 rounded-xl px-3 py-2 text-base text-foreground"
            onEndEditing={() => send(take("branchNamePrefix"))}
          />
        </View>
      ) : null}
      {props.mode === "custom" ? (
        <View className="gap-2 px-4 py-3">
          <Text className="text-sm text-foreground-muted">
            {gt("Append instructions to the naming prompt.")}
          </Text>
          <AppTextInput
            key={props.instructions}
            accessibilityLabel={gt("Branch naming instructions")}
            onChangeText={(text) => edit("branchNameInstructions", text)}
            defaultValue={props.instructions ?? ""}
            placeholder={
              props.instructions === null
                ? gt("Mixed. Enter instructions for all selected targets.")
                : gt("Use feature/ followed by the issue ID and a short description.")
            }
            editable={!props.disabled}
            multiline
            autoCapitalize="sentences"
            className="min-h-24 rounded-xl px-3 py-2 text-base text-foreground"
            onEndEditing={() => send(take("branchNameInstructions"))}
          />
        </View>
      ) : null}
    </SettingsSection>
  );
}
