import { sanitizeFeatureBranchName } from "@goat2/shared/git";
import { useNavigation, type StaticScreenProps } from "@react-navigation/native";
import { useState } from "react";
import { Platform, Pressable, ScrollView, useWindowDimensions, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { AndroidSheetHeader } from "../../../components/ui/AndroidScreenHeader";
import { SheetHeader } from "../../../components/ui/SheetHeader";
import { ScreenContent } from "../../../components/ui/ScreenContent";
import { NativeStackScreenOptions } from "../../../native/StackHeader";
import { AppText as Text, AppTextInput as TextInput } from "../../../components/ui/AppText";
import { cn } from "../../../lib/cn";
import { useEnvironmentQuery } from "../../../state/query";
import { usePaginatedBranches } from "../../../state/queries";
import { useThreadSelection } from "../../../state/use-thread-selection";
import { useSelectedThreadGitActions } from "../../../state/use-selected-thread-git-actions";
import { useSelectedThreadGitState } from "../../../state/use-selected-thread-git-state";
import { useSelectedThreadWorktree } from "../../../state/use-selected-thread-worktree";
import { vcsEnvironment } from "../../../state/vcs";
import { GitActionFailure, SheetActionButton } from "./gitSheetComponents";
import { useSafeGT } from "../../../i18n/safeGT";

type GitBranchesSheetProps = StaticScreenProps<{
  readonly environmentId: string;
  readonly threadId: string;
}>;

export function GitBranchesSheet(_props: GitBranchesSheetProps) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const insets = useSafeAreaInsets();
  const { height: windowHeight } = useWindowDimensions();
  const { selectedThread } = useThreadSelection();
  const { selectedThreadCwd } = useSelectedThreadWorktree();
  const gitState = useSelectedThreadGitState();
  const gitActions = useSelectedThreadGitActions();
  const canManageBranchRefs =
    gitActions.canManageBranchRefs ?? gitActions.canChangeThreadBranch;

  const gitStatus = useEnvironmentQuery(
    selectedThread !== null && selectedThreadCwd !== null
      ? vcsEnvironment.branch({
          environmentId: selectedThread.environmentId,
          input: { cwd: selectedThreadCwd, ...(selectedThread.id?.startsWith("goat2-remote:") ? { threadId: selectedThread.id } : {}) },
        })
      : null,
  );

  const currentBranchLabel = gitStatus.data?.refName ?? selectedThread?.branch ?? "Detached HEAD";
  const currentWorktreePath = selectedThreadCwd;
  const branchPages = usePaginatedBranches({
    environmentId: selectedThread?.environmentId ?? null,
    cwd: selectedThreadCwd,
    ...(selectedThread?.id?.startsWith("goat2-remote:") ? { threadId: selectedThread.id } : {}),
    query: null,
    refKind: "local",
  });
  // The saved first page shows until the live pages answer, including offline.
  // Servers older than refKind return remote refs too.
  const availableBranches =
    branchPages.data === null
      ? gitState.selectedThreadBranches
      : branchPages.refs.filter((branch) => !branch.isRemote);
  // Live ref pages stay waiting for changes, so only an unanswered first page is loading.
  const branchesLoading =
    branchPages.data === null && branchPages.isPending && availableBranches.length === 0;
  const busy = gitState.gitOperationLabel !== null;

  const [newBranchName, setNewBranchName] = useState("");
  const [worktreeBaseBranchOverride, setWorktreeBaseBranchOverride] = useState<string | null>(null);
  const worktreeBaseBranch =
    worktreeBaseBranchOverride ??
    (currentBranchLabel === "Detached HEAD" ? "main" : currentBranchLabel);
  const [worktreeBranchName, setWorktreeBranchName] = useState("");

  const disabledExistingBranchNames: Array<string> = [];
  for (const branch of availableBranches) {
    if (branch.worktreePath !== null && branch.worktreePath !== currentWorktreePath) {
      disabledExistingBranchNames.push(branch.name);
    }
  }
  const disabledExistingBranches = new Set(disabledExistingBranchNames);

  return (
    <View
      collapsable={false}
      className="bg-sheet ios:flex-1"
      style={Platform.OS === "android" ? { maxHeight: windowHeight * 0.92 } : undefined}
    >
      {Platform.OS === "android" ? (
        <NativeStackScreenOptions
          options={{
            sheetCornerRadius: 28,
            sheetAllowedDetents: "fitToContents",
          }}
        />
      ) : null}
      {Platform.OS === "android" ? (
        <AndroidSheetHeader
          title={gt("Branches & worktrees")}
          onBack={() => navigation.goBack()}
          hideBottomBorder
        />
      ) : (
        <SheetHeader
          presentation="native"
          title={gt("Branches & worktrees")}
          onClose={() => navigation.goBack()}
        />
      )}
      <ScreenContent fitToContents>
        <ScrollView
          nestedScrollEnabled
          className="android:shrink android:grow-0 ios:flex-1"
          contentInsetAdjustmentBehavior={Platform.OS === "ios" ? "automatic" : "never"}
          keyboardShouldPersistTaps="handled"
          showsVerticalScrollIndicator={false}
          contentInset={{ bottom: Math.max(insets.bottom, 18) + 18 }}
          contentContainerClassName="android:gap-2 android:p-2 ios:gap-4 ios:px-5 ios:pt-2"
          contentContainerStyle={
            Platform.OS === "android"
              ? { paddingBottom: Math.max(insets.bottom, 18) + 18 }
              : undefined
          }
        >
          <GitActionFailure />
          <View className="bg-card android:gap-3 android:rounded-[20px] android:p-4 ios:gap-2 ios:rounded-[18px] ios:border ios:border-border ios:px-4 ios:py-4">
            <Text className="android:text-foreground android:text-base android:font-goat-medium ios:text-foreground-secondary ios:text-2xs ios:font-goat-bold ios:tracking-[1px] ios:uppercase">
              {gt("New branch")}
            </Text>
            <TextInput
              value={newBranchName}
              onChangeText={setNewBranchName}
              placeholder="feature/mobile-polish"
              accessibilityLabel={gt("New branch name")}
              className="android:rounded-xl android:bg-sheet-solid ios:rounded-[18px]"
            />
            <SheetActionButton
              icon="plus"
              label={gt("Create & checkout")}
              tone="primary"
              disabled={!canManageBranchRefs || busy || newBranchName.trim().length === 0}
              onPress={() => {
                const branch = sanitizeFeatureBranchName(newBranchName.trim());
                if (branch.length === 0) return;
                void gitActions.onCreateSelectedThreadBranch(branch).then((result) => {
                  if (result === null || !navigation.isFocused()) return;
                  setNewBranchName("");
                  navigation.goBack();
                });
              }}
            />
          </View>

          <View className="bg-card android:gap-3 android:rounded-[20px] android:p-4 ios:gap-2 ios:rounded-[18px] ios:border ios:border-border ios:px-4 ios:py-4">
            <Text className="android:text-foreground android:text-base android:font-goat-medium ios:text-foreground-secondary ios:text-2xs ios:font-goat-bold ios:tracking-[1px] ios:uppercase">
              {gt("New worktree")}
            </Text>
            {Platform.OS === "android" ? (
              <Text className="text-foreground-secondary text-sm">{gt("Base branch")}</Text>
            ) : null}
            <TextInput
              value={worktreeBaseBranch}
              onChangeText={setWorktreeBaseBranchOverride}
              placeholder="main"
              accessibilityLabel={gt("Worktree base branch")}
              className="android:rounded-xl android:bg-sheet-solid ios:rounded-[18px]"
            />
            {Platform.OS === "android" ? (
              <Text className="text-foreground-secondary text-sm">{gt("New branch")}</Text>
            ) : null}
            <TextInput
              value={worktreeBranchName}
              onChangeText={setWorktreeBranchName}
              placeholder="feature/mobile-thread"
              accessibilityLabel={gt("Worktree branch name")}
              className="android:rounded-xl android:bg-sheet-solid ios:rounded-[18px]"
            />
            <SheetActionButton
              icon="square.split.2x1"
              label={gt("Create worktree")}
              tone="primary"
              disabled={
                !(gitActions.canCreateWorktree ?? canManageBranchRefs) ||
                busy ||
                worktreeBaseBranch.trim().length === 0 ||
                worktreeBranchName.trim().length === 0
              }
              onPress={() => {
                const baseBranch = worktreeBaseBranch.trim();
                const newBranch = worktreeBranchName.trim();
                if (baseBranch.length === 0 || newBranch.length === 0) return;
                void gitActions
                  .onCreateSelectedThreadWorktree({ baseBranch, newBranch })
                  .then((result) => {
                    if (result === null || !navigation.isFocused()) return;
                    setWorktreeBranchName("");
                    navigation.goBack();
                  });
              }}
            />
          </View>

          <View className="gap-2">
            <Text className="text-foreground-secondary android:px-4 android:pb-1 android:pt-3 android:text-sm android:font-goat-medium ios:text-2xs ios:font-goat-bold ios:tracking-[1px] ios:uppercase">
              {gt("Existing branches")}
            </Text>
            {branchesLoading ? (
              <Text className="text-foreground-secondary text-sm font-medium android:px-4">
                {gt("Loading branches...")}
              </Text>
            ) : null}
            {!branchesLoading && availableBranches.length === 0 ? (
              <Text className="text-foreground-secondary text-sm font-medium android:px-4">
                {gt("No local branches found.")}
              </Text>
            ) : null}
            {availableBranches.map((branch) => {
              const disabled = disabledExistingBranches.has(branch.name);
              const subtitle = branch.worktreePath
                ? branch.worktreePath === currentWorktreePath
                  ? gt("Checked out in this thread")
                  : gt("Checked out in another worktree")
                : branch.isDefault
                  ? gt("Default branch")
                  : gt("Local branch");

              return (
                <Pressable
                  key={branch.name}
                  className={cn(
                    "gap-1 px-4 py-3 disabled:opacity-[0.45] android:rounded-[20px] android:active:bg-subtle ios:rounded-[18px] ios:border",
                    branch.current
                      ? "android:bg-secondary ios:border-subtle-strong"
                      : "android:bg-card ios:border-border",
                  )}
                  accessibilityRole="button"
                  accessibilityState={{
                    selected: branch.current,
                    disabled: !canManageBranchRefs || busy || disabled,
                  }}
                  disabled={!canManageBranchRefs || busy || disabled}
                  onPress={() => {
                    void gitActions.onCheckoutSelectedThreadBranch(branch.name).then((result) => {
                      if (result === null || !navigation.isFocused()) return;
                      navigation.goBack();
                    });
                  }}
                >
                  {Platform.OS !== "android" ? (
                    <View className="absolute inset-0 rounded-[18px] bg-card" />
                  ) : null}
                  <Text className="text-foreground text-base android:font-goat-medium ios:font-goat-bold">
                    {branch.name}
                  </Text>
                  <Text className="text-foreground-secondary text-xs font-medium">{subtitle}</Text>
                </Pressable>
              );
            })}
            {branchPages.data?.nextCursor != null ? (
              <SheetActionButton
                icon="arrow.down.circle"
                label={gt("Load more")}
                disabled={branchPages.isFetchingNextPage}
                onPress={branchPages.loadNext}
              />
            ) : null}
          </View>
        </ScrollView>
      </ScreenContent>
    </View>
  );
}
