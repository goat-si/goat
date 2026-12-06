import { SheetHeader } from "../../../components/ui/SheetHeader";
import { ScreenContent } from "../../../components/ui/ScreenContent";
import { Button } from "../../../components/ui/Button";
import { useNavigation, type StaticScreenProps } from "@react-navigation/native";
import { useCallback, useState, useSyncExternalStore } from "react";
import { Platform, Pressable, ScrollView, View } from "react-native";
import { formatDiffCount } from "@goat/client-runtime/diff-count";
import { gitTextGenerationStatus, watchGitTextGeneration } from "@goat/client-runtime/goat2/git-text-generation";
import { resolveSourceControlWriterModelSelection, resolveTextGenerationRoute } from "@goat/shared/serverSettings";
import { useAtomValue } from "@effect/atom-react";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { SymbolView } from "../../../components/ui/AppSymbol";
import { NativeStackScreenOptions } from "../../../native/StackHeader";
import { AppText as Text, AppTextInput as TextInput } from "../../../components/ui/AppText";
import { cn } from "../../../lib/cn";
import { useEnvironmentQuery } from "../../../state/query";
import { useThreadSelection } from "../../../state/use-thread-selection";
import { useSelectedThreadGitActions } from "../../../state/use-selected-thread-git-actions";
import { useSelectedThreadGitState } from "../../../state/use-selected-thread-git-state";
import { useSelectedThreadWorktree } from "../../../state/use-selected-thread-worktree";
import { vcsEnvironment } from "../../../state/vcs";
import { serverEnvironment } from "../../../state/server";
import { GitActionFailure } from "./gitSheetComponents";
import { useSafeGT } from "../../../i18n/safeGT";

type GitCommitSheetProps = StaticScreenProps<{
  readonly environmentId: string;
  readonly threadId: string;
}>;

export function GitCommitSheet(_props: GitCommitSheetProps) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const insets = useSafeAreaInsets();
  const { selectedThread } = useThreadSelection();
  const environmentId = selectedThread?.environmentId ?? null;
  const getGitTextGeneration = useCallback(() => gitTextGenerationStatus(environmentId), [environmentId]);
  const goat2Ready = useSyncExternalStore(watchGitTextGeneration, getGitTextGeneration, getGitTextGeneration);
  const config = useAtomValue(serverEnvironment.configValueAtom(environmentId));
  const projectId = selectedThread?.projectId ?? null;
  const gitTextGeneration = goat2Ready ?? (config ? resolveTextGenerationRoute(config.settings, resolveSourceControlWriterModelSelection(config.settings, config.providers, projectId), config.providers, projectId, Date.now()).selection !== null : false);
  const { selectedThreadCwd } = useSelectedThreadWorktree();
  const gitState = useSelectedThreadGitState();
  const gitActions = useSelectedThreadGitActions();
  const { canWriteSourceControl, canChangeThreadBranch } = gitActions;

  const gitStatus = useEnvironmentQuery(
    selectedThread !== null && selectedThreadCwd !== null
      ? vcsEnvironment.status({
          environmentId: selectedThread.environmentId,
          input: { cwd: selectedThreadCwd, ...(selectedThread.id?.startsWith("goat2-remote:") ? { threadId: selectedThread.id } : {}) },
        })
      : null,
  );

  const busy = gitState.gitOperationLabel !== null;
  const isDefaultRef = gitStatus.data?.isDefaultRef ?? false;
  const allFiles = gitStatus.data?.workingTree?.files ?? [];

  const [dialogCommitMessage, setDialogCommitMessage] = useState("");
  const [excludedFiles, setExcludedFiles] = useState<ReadonlySet<string>>(new Set());

  const selectedFiles = allFiles.filter((file) => !excludedFiles.has(file.path));
  const allSelected = selectedFiles.length === allFiles.length;
  const noneSelected = selectedFiles.length === 0;
  const selectedInsertions = selectedFiles.reduce((sum, file) => sum + file.insertions, 0);
  const selectedDeletions = selectedFiles.reduce((sum, file) => sum + file.deletions, 0);

  const runCommitAction = async (featureBranch: boolean) => {
    if (!canWriteSourceControl || (featureBranch && !canChangeThreadBranch)) return;
    const commitMessage = dialogCommitMessage.trim();
    if (!gitTextGeneration && !commitMessage) return;
    // The sheet and its typed message stay until the commit succeeds; a failure shows here.
    const result = await gitActions.onRunSelectedThreadGitAction({
      action: "commit",
      featureBranch,
      ...(commitMessage ? { commitMessage } : {}),
      ...(excludedFiles.size > 0 ? { filePaths: selectedFiles.map((file) => file.path) } : {}),
    });
    if (result !== null && navigation.isFocused()) navigation.goBack();
  };

  const android = Platform.OS === "android";
  const header = (
    <SheetHeader
      presentation={android ? "inline" : "native"}
      title={gt("Commit changes")}
      subtitle={gitStatus.data?.refName ?? gt("(detached HEAD)")}
      onCancel={() => navigation.goBack()}
      accessibilityLabel={gt("Cancel commit")}
    />
  );

  return (
    // Material sheet drags follow the first nested-scrolling native view, and the inline
    // header's Compose button is one, so Android renders content first and reverses the column.
    // Android keeps the route's fixed detents: a fitToContents sheet does not grow for a
    // failure card that appears while it is open, and the buttons end up below the screen.
    <View collapsable={false} className="flex-1 bg-sheet android:flex-col-reverse">
      {android ? <NativeStackScreenOptions options={{ sheetCornerRadius: 28 }} /> : null}
      {android ? null : header}
      <ScreenContent>
        <ScrollView
          nestedScrollEnabled
          contentInsetAdjustmentBehavior="automatic"
          className="flex-1"
          keyboardShouldPersistTaps="handled"
          keyboardDismissMode="on-drag"
          automaticallyAdjustKeyboardInsets
          contentContainerClassName="px-5 pt-4 pb-6 gap-5"
          contentContainerStyle={{ paddingBottom: Math.max(insets.bottom, 18) + 18 }}
        >
          <GitActionFailure />
          {isDefaultRef ? (
            <Text className="text-sm text-warning-foreground">
              {gt("You’re on the default branch. You can create a new branch when committing.")}
            </Text>
          ) : null}
          <View className="gap-2">
            <Text className="text-sm font-goat-medium text-foreground">{gt("Commit message")}</Text>
            <TextInput
              multiline
              accessibilityLabel={gt("Commit message")}
              value={dialogCommitMessage}
              onChangeText={setDialogCommitMessage}
              placeholder={gt("Describe your changes…")}
              textAlignVertical="top"
              className="min-h-24 rounded-xl bg-subtle px-4 py-3 text-base"
            />
            {gitTextGeneration ? (
              <Text className="text-xs text-foreground-muted">
                {gt("Leave empty to generate a message automatically.")}
              </Text>
            ) : null}
          </View>
          <View>
            <View className="flex-row items-center justify-between gap-2 pb-2">
              <View className="flex-1 gap-1">
                <Text className="text-base font-goat-bold text-foreground">
                  {gt("Changed files")}
                </Text>
                <Text className="text-xs text-foreground-muted">
                  {gt("{selected} of {total} selected · +{insertions} −{deletions}", {
                    selected: selectedFiles.length,
                    total: allFiles.length,
                    insertions: formatDiffCount(selectedInsertions),
                    deletions: formatDiffCount(selectedDeletions),
                  })}
                </Text>
              </View>
              {allFiles.length > 0 ? (
                <Button
                  label={allSelected ? gt("Deselect all") : gt("Select all")}
                  tone="text"
                  onPress={() =>
                    setExcludedFiles(
                      allSelected
                        ? new Set([...excludedFiles, ...allFiles.map((file) => file.path)])
                        : new Set(),
                    )
                  }
                />
              ) : null}
            </View>
            {allFiles.length === 0 ? (
              <Text className="py-4 text-sm text-foreground-muted">
                {gt("No changed files to commit.")}
              </Text>
            ) : (
              allFiles.map((file) => {
                const included = !excludedFiles.has(file.path);
                const slash = file.path.lastIndexOf("/");
                const name = file.path.slice(slash + 1);
                const directory = slash >= 0 ? file.path.slice(0, slash) : null;
                return (
                  <Pressable
                    key={file.path}
                    className="min-h-16 flex-row items-center gap-3 border-t border-border-subtle py-3"
                    accessibilityRole="checkbox"
                    accessibilityLabel={file.path}
                    accessibilityState={{ checked: included }}
                    onPress={() =>
                      setExcludedFiles((current) => {
                        const next = new Set(current);
                        if (next.has(file.path)) next.delete(file.path);
                        else next.add(file.path);
                        return next;
                      })
                    }
                  >
                    <View
                      className={cn(
                        "size-5 items-center justify-center rounded-full",
                        included ? "bg-primary" : "border border-input-border",
                      )}
                    >
                      {included ? (
                        <SymbolView
                          name="checkmark"
                          size={13}
                          tintColorClassName="accent-primary-foreground"
                        />
                      ) : null}
                    </View>
                    <View className="flex-1 gap-1">
                      <Text
                        numberOfLines={1}
                        ellipsizeMode="middle"
                        className="text-sm font-goat-medium text-foreground"
                      >
                        {name}
                      </Text>
                      {directory ? (
                        <Text
                          numberOfLines={1}
                          ellipsizeMode="middle"
                          className="text-xs text-foreground-muted"
                        >
                          {directory}
                        </Text>
                      ) : null}
                    </View>
                    <View className="flex-row gap-2">
                      <Text className="text-xs text-adaptive-emerald-700-300">
                        +{formatDiffCount(file.insertions)}
                      </Text>
                      <Text className="text-xs text-adaptive-rose-700-300">
                        −{formatDiffCount(file.deletions)}
                      </Text>
                    </View>
                  </Pressable>
                );
              })
            )}
          </View>
          <View className="gap-2">
            <Button
              label={gt("Commit changes")}
              icon="checkmark"
              tone="primary"
              fullWidth
              disabled={!canWriteSourceControl || noneSelected || busy || (!gitTextGeneration && !dialogCommitMessage.trim())}
              onPress={() => void runCommitAction(false)}
            />
            <Button
              label={gt("Commit on a new branch")}
              icon="arrow.branch"
              tone="text"
              fullWidth
              disabled={!canWriteSourceControl || !canChangeThreadBranch || noneSelected || busy || (!gitTextGeneration && !dialogCommitMessage.trim())}
              onPress={() => void runCommitAction(true)}
            />
          </View>
        </ScrollView>
      </ScreenContent>
      {android ? header : null}
    </View>
  );
}
