import { useState } from "react";
import { ScrollView } from "react-native";

import { useSafeGT } from "../i18n/safeGT";
import { newFolderNameProblem } from "../lib/newFolder";
import { AppText as Text, AppTextInput as TextInput } from "./ui/AppText";
import { Button } from "./ui/Button";
import { Sheet } from "./ui/Sheet";

/**
 * New folder (Files viewer and Add project, #5382): one name field. Create sends the trimmed name; an empty one closes
 * the sheet. A refusal stays under the field until the name changes, so it can be fixed. The caller closes the sheet
 * once the folder exists. `nested` takes `a/b` (Files viewer); Add project takes one plain name.
 */
export function NewFolderSheet(props: {
  readonly location: string;
  readonly initialName: string;
  readonly nested: boolean;
  /** The host's refusal as a sentence, or null once the folder is made. */
  readonly onSubmit: (name: string) => Promise<string | null>;
  readonly onClose: () => void;
}) {
  const gt = useSafeGT();
  const [name, setName] = useState(props.initialName);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const trimmed = name.trim();
  // The keyboard's return sends the text the native field holds, composed (IME) text included.
  const submit = async (typed: string) => {
    if (busy) return;
    const folder = typed.trim();
    if (!folder) {
      props.onClose();
      return;
    }
    const problem = newFolderNameProblem(folder, props.nested, gt);
    if (problem !== null) {
      setError(problem);
      return;
    }
    setBusy(true);
    setError(null);
    const failure = await props.onSubmit(folder).catch(() => gt("The folder could not be created."));
    if (failure !== null) {
      setBusy(false);
      setError(failure);
    }
  };
  return (
    <Sheet title={gt("New folder")} onClose={props.onClose}>
      <ScrollView
        contentInsetAdjustmentBehavior="automatic"
        keyboardShouldPersistTaps="handled"
        contentContainerClassName="gap-3 p-4"
      >
        <Text className="text-sm text-foreground-muted" numberOfLines={2}>
          {gt("New folder in {location}", { location: props.location })}
        </Text>
        <TextInput
          accessibilityLabel={gt("Folder name")}
          placeholder={gt("Folder name")}
          value={name}
          editable={!busy}
          autoFocus
          autoCapitalize="none"
          autoCorrect={false}
          returnKeyType="done"
          submitBehavior="submit"
          onChangeText={(value) => {
            setName(value);
            setError(null);
          }}
          onSubmitEditing={(event) => {
            const typed = event.nativeEvent.text;
            setName(typed);
            void submit(typed);
          }}
        />
        {props.nested ? (
          <Text className="text-xs text-foreground-muted">
            {gt("Use / for nested folders, like a/b.")}
          </Text>
        ) : null}
        {error !== null ? (
          <Text accessibilityRole="alert" className="text-sm text-danger-foreground">
            {error}
          </Text>
        ) : null}
        <Button
          label={gt("Create")}
          tone="primary"
          fullWidth
          loading={busy}
          disabled={!trimmed}
          onPress={() => void submit(name)}
        />
      </ScrollView>
    </Sheet>
  );
}
