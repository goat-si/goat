import { useNavigation } from "@react-navigation/native";
import { useEffect, useState } from "react";
import { Pressable, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { AsyncResult } from "effect/reactivity";
import * as Option from "effect/Option";
import * as Cause from "effect/Cause";
import { EnvironmentId } from "@goat2/contracts";
import { AppBar } from "../../components/ui/AppBar";
import { ScreenScrollView as ScrollView } from "../../components/ui/ScreenScrollView";
import { AppText as Text, AppTextInput as TextInput } from "../../components/ui/AppText";
import { EmptyState } from "../../components/ui/EmptyState";
import { Notice } from "../../components/ui/Notice";
import { localizeNoteStatus } from "../../components/ui/statusLabels";
import { PerceivedLatencySkeleton } from "../../components/motion/PerceivedLatencySkeleton";
import { ScreenContentReveal } from "../../components/motion/ScreenContentReveal";
import { useSafeGT } from "../../i18n/safeGT";
import { useSavedRemoteConnections } from "../../state/use-remote-environment-registry";
import { Button } from "../../components/ui/Button";
import { noteListRows, noteSyncLabel } from "./notes-model";
import {
  notesError,
  notesOutbox,
  useNotesFeed,
  useNotesOutbox,
  useNoteDraftAccess,
} from "./notes-state";
import { NotePath } from "@goat2/contracts";
import * as Schema from "effect/Schema";

const decodeNotePath = Schema.decodeUnknownOption(NotePath);

export function NotesRouteScreen() {
  const gt = useSafeGT();
  const { savedConnectionsById } = useSavedRemoteConnections();
  const environments = Object.values(savedConnectionsById);
  const [selected, setSelected] = useState<string | null>(null);
  const environment =
    environments.find((entry) => entry.environmentId === selected) ?? environments[0];
  const navigation = useNavigation();
  const insets = useSafeAreaInsets();
  return (
    <View className="flex-1 bg-sheet">
      <AppBar title={gt("Notes")} sidebar={false} onBack={() => navigation.goBack()} />
      <ScrollView
        contentInsetAdjustmentBehavior="automatic"
        className="flex-1"
        contentContainerClassName="gap-4 p-4"
        bottomPadding={insets.bottom + 24}
        keyboardShouldPersistTaps="handled"
      >
        <Text className="text-sm text-foreground-muted">
          {gt("Notes live on the selected hub. Edits save on this phone before syncing.")}
        </Text>
        <View className="flex-row flex-wrap gap-2">
          {environments.map((entry) => (
            <Button
              key={entry.environmentId}
              label={entry.environmentLabel}
              tone={entry === environment ? "primary" : "secondary"}
              onPress={() => setSelected(entry.environmentId)}
            />
          ))}
        </View>
        {environment ? (
          <EnvironmentNotes
            key={environment.environmentId}
            environmentId={environment.environmentId}
          />
        ) : (
          <EmptyState
            title={gt("Connect a hub")}
            detail={gt("Pair with your hub to read and edit notes.")}
          />
        )}
      </ScrollView>
    </View>
  );
}

function EnvironmentNotes({ environmentId }: { readonly environmentId: EnvironmentId }) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const feed = useNotesFeed(environmentId);
  const outbox = useNotesOutbox();
  const { canEdit: canWrite, connected } = useNoteDraftAccess(environmentId);
  const [path, setPath] = useState("");
  const [error, setError] = useState<string | null>(null);
  const value = Option.getOrNull(AsyncResult.value(feed));
  const rows = noteListRows(environmentId, value?.notes ?? [], outbox);
  useEffect(() => {
    void notesOutbox.restore().catch((error: unknown) => setError(notesError(error)));
  }, []);
  const create = () => {
    const canonical = path.trim().normalize("NFC");
    const valid = decodeNotePath(canonical);
    if (Option.isNone(valid)) {
      setError(gt("Use note.md or folder/note.md without hidden or empty path segments."));
      return;
    }
    if (rows.some((row) => row.path === valid.value)) {
      setError(gt("A note with this path already exists. Open it from the list."));
      return;
    }
    setError(null);
    navigation.navigate("Note", { environmentId, path: valid.value, create: true });
  };
  return (
    <View className="gap-4">
      {!connected ? (
        <Notice
          message={gt(
            "Offline drafts stay on this phone and sync when this connection has edit access.",
          )}
        />
      ) : null}
      {canWrite ? (
        <View className="gap-2">
          <TextInput
            accessibilityLabel={gt("New note path")}
            placeholder="folder/note.md"
            autoCapitalize="none"
            value={path}
            onChangeText={setPath}
            className="rounded-xl border border-input-border bg-input p-3 text-foreground"
          />
          <Button
            fullWidth
            label={gt("Create note")}
            tone="secondary"
            disabled={!path.trim()}
            onPress={create}
          />
        </View>
      ) : (
        <Text className="text-sm text-foreground-muted">
          {gt("This connection has read-only access.")}
        </Text>
      )}
      {error ? <Notice tone="danger" message={error} onDismiss={() => setError(null)} /> : null}
      {AsyncResult.isFailure(feed) ? (
        <Notice
          tone="danger"
          message={gt("{error} Saved edits remain on this phone.", {
            error: notesError(Cause.squash(feed.cause)),
          })}
        />
      ) : null}
      {value?.error ? <Notice tone="danger" message={value.error} /> : null}
      {value?.truncated ? (
        <Text className="text-sm text-foreground-muted">
          {gt("The hub returned a partial list.")}
        </Text>
      ) : null}
      <ScreenContentReveal
        loading={rows.length === 0 && !value}
        skeleton={
          <View className="gap-2">
            <Text className="text-foreground-muted">{gt("Connecting to the hub…")}</Text>
            <PerceivedLatencySkeleton variant="notes" label={gt("Connecting to the hub…")} />
          </View>
        }
      >
        <View className="gap-4">
          {rows.length === 0 && value ? (
            <EmptyState
              title={gt("No notes yet.")}
              detail={gt("Create a note above to save it on this phone and sync with your hub.")}
            />
          ) : null}
          {rows.map((row, index) => {
            const groupLabel = row.pinned ? gt("Pinned") : (row.folder ?? gt("Notes"));
            const syncLabel = noteSyncLabel(row.sync, gt);
            return (
              <View key={row.path} className="gap-2">
                {index === 0 || rows[index - 1]?.group !== row.group ? (
                  <Text className="font-goat-bold text-lg text-foreground">{groupLabel}</Text>
                ) : null}
                <Pressable
                  accessibilityRole="button"
                  onPress={() => navigation.navigate("Note", { environmentId, path: row.path })}
                  className="gap-1 rounded-xl border border-border bg-card p-4"
                >
                  <Text className="font-goat-bold text-foreground">{row.title}</Text>
                  {row.preview ? (
                    <Text className="text-sm text-foreground-muted" numberOfLines={2}>
                      {row.preview}
                    </Text>
                  ) : null}
                  <Text className="text-sm text-foreground-muted">
                    {localizeNoteStatus(row.status, gt)} · {row.path}
                  </Text>
                  {syncLabel ? (
                    <View className="flex-row items-center gap-2">
                      <View
                        className={
                          row.sync === "conflict"
                            ? "size-1.5 rounded-full bg-warning-foreground"
                            : "size-1.5 rounded-full bg-foreground-muted"
                        }
                      />
                      <Text className="text-xs text-foreground-muted">{syncLabel}</Text>
                    </View>
                  ) : null}
                </Pressable>
              </View>
            );
          })}
        </View>
      </ScreenContentReveal>
    </View>
  );
}
