import {
  defaultMachineId,
  homeRelativeCd,
  isHomeRelative,
  machineChips,
  recentFolderChips,
  resolveTerminalSheetFolder,
} from "@goat2/client";
import { AuthTerminalOperateScope, DEFAULT_RUNTIME_MODE, DEFAULT_PROVIDER_INTERACTION_MODE, ProjectId, ThreadId, type EnvironmentId } from "@goat/contracts";
import { squashAtomCommandFailure } from "@goat/client-runtime/state/runtime";
import { useNavigation } from "@react-navigation/native";
import { useRef, useState } from "react";
import { Pressable, ScrollView, TextInput, View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import { SymbolView, type AppSymbolName } from "../../components/ui/AppSymbol";
import { Button } from "../../components/ui/Button";
import { Sheet } from "../../components/ui/Sheet";
import { useSafeGT } from "../../i18n/safeGT";
import { readEnvironmentScope } from "../../state/session";
import { useEnvironmentServerConfig, useProjects, useThreadShells } from "../../state/entities";
import { useAtomCommand } from "../../state/use-atom-command";
import { threadEnvironment } from "../../state/threads";
import { buildModelOptions, resolveNewTaskModelSelection } from "../../lib/modelOptions";
import { uuidv4 } from "../../lib/uuid";
import { useWorkspaceEnvironments } from "../../state/workspace";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { openTerminalInThread } from "../terminal/openThreadTerminal";
import { useTerminalSummariesAcross } from "../terminal/useTerminalSummariesAcross";

/**
 * The phone's unified "+" sheet (Part 7 MUX-4): two named choices. New chat starts the usual new chat in one tap. New
 * terminal unfolds its machine (online first; offline ones are disabled) and folder (up to six recent ones, home, or a
 * typed path), both already filled in, so Open terminal is one more tap. Terminals run inside a chat on the host, so the
 * terminal joins the machine's most recent chat in that folder, else its most recent chat, or creates an empty chat.
 */
/**
 * Runs Open terminal's chat creation and turns any failure into its message. Kept outside the component because React
 * Compiler cannot lower a throw inside try/catch or a finally clause.
 */
async function settleChatCreation<T>(
  create: () => Promise<T>,
  fallbackMessage: string,
): Promise<{ readonly ok: true; readonly value: T } | { readonly ok: false; readonly message: string }> {
  try {
    return { ok: true, value: await create() };
  } catch (error) {
    return { ok: false, message: error instanceof Error ? error.message : fallbackMessage };
  }
}

export function NewChatOrTerminalSheet(props: { readonly onNewChat: () => void; readonly onClose: () => void }) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const { themeVariables } = useAppearancePreferences();
  const ink = themeVariables["--color-foreground"];
  const surface = themeVariables["--color-card"];
  const border = themeVariables["--color-border"];
  const muted = themeVariables["--color-foreground-muted"];
  const [terminalOpen, setTerminalOpen] = useState(false);
  const [creating, setCreating] = useState(false);
  const creatingRef = useRef(false);
  const [creationError, setCreationError] = useState<string | null>(null);
  const createThread = useAtomCommand(threadEnvironment.create, { reportFailure: false });
  const environments = useWorkspaceEnvironments();
  const chips = machineChips(
    environments.map((environment) => ({
      id: environment.environmentId,
      label: environment.environmentLabel,
      online: environment.isEnabled && environment.connectionState === "connected",
    })),
  );
  const [pickedMachine, setPickedMachine] = useState<string | null>(null);
  const machineId = defaultMachineId(chips, pickedMachine);
  const serverConfig = useEnvironmentServerConfig(machineId as EnvironmentId | null);
  const shells = useThreadShells();
  const projects = useProjects();
  const terminals = useTerminalSummariesAcross(machineId === null ? [] : [machineId as EnvironmentId]);
  const threads = shells
    .filter((shell) => shell.environmentId === machineId && !shell.sideChatOf)
    .toSorted((a, b) => Date.parse(b.updatedAt) - Date.parse(a.updatedAt));
  const folderOf = (shell: (typeof threads)[number]) =>
    shell.worktreePath ??
    projects.find((project) => project.environmentId === shell.environmentId && project.id === shell.projectId)
      ?.workspaceRoot ??
    null;
  const folders = recentFolderChips(
    threads.flatMap((shell) => {
      const path = folderOf(shell);
      return path === null ? [] : [{ path, usedAt: Date.parse(shell.updatedAt) || 0 }];
    }),
  );
  const [pickedFolder, setPickedFolder] = useState<string | null>(null);
  const [customFolder, setCustomFolder] = useState("");
  const custom = customFolder.trim().length > 0 ? resolveTerminalSheetFolder(customFolder) : null;
  const folder = custom?.ok ? custom.path : (pickedFolder ?? folders[0]?.path ?? "~");
  const hostThread =
    threads.find((shell) => {
      const path = folderOf(shell);
      return path !== null && (path === folder || path.replace(/[\\/]+$/, "") === folder);
    }) ?? threads[0] ?? null;
  // "~" is reached by the shell itself: the terminal opens in the chat's folder and runs cd once (the host neither
  // expands "~" nor reports the account's home).
  const homeRelative = isHomeRelative(folder);
  const cdCommand = homeRelative ? homeRelativeCd(folder) : null;
  const cwd = homeRelative ? (hostThread === null ? null : folderOf(hostThread)) : folder;
  const canOperate = machineId !== null && readEnvironmentScope(machineId as EnvironmentId, AuthTerminalOperateScope);
  const blocked =
    machineId === null
      ? gt("No machine is online.")
      : !canOperate
        ? gt("This connection cannot open terminals on this machine.")
        : custom !== null && !custom.ok
            ? gt("Type a full folder path, starting with / or ~.")
            : homeRelative && cdCommand === null
              ? gt("Type a full folder path, starting with / or ~.")
              : cwd === null && hostThread !== null
                ? gt("This chat has no folder yet. Pick a recent folder or type a full path.")
                : null;

  const chip = (key: string, label: string, selected: boolean, disabled: boolean, onPress: () => void, testID: string) => (
    <Pressable
      key={key}
      testID={testID}
      accessibilityRole="button"
      accessibilityState={{ selected, disabled }}
      disabled={disabled}
      onPress={onPress}
      style={{
        height: 36,
        paddingHorizontal: 12,
        justifyContent: "center",
        borderRadius: 18,
        borderWidth: 1,
        borderColor: selected ? ink : border,
        backgroundColor: selected ? ink : surface,
        opacity: disabled ? 0.45 : 1,
      }}
    >
      <Text numberOfLines={1} style={{ color: selected ? surface : ink, fontSize: 14 }}>
        {label}
      </Text>
    </Pressable>
  );

  const choice = (input: {
    readonly testID: string;
    readonly icon: AppSymbolName;
    readonly title: string;
    readonly detail: string;
    readonly expanded?: boolean;
    readonly onPress: () => void;
  }) => (
    <Pressable
      testID={input.testID}
      accessibilityRole="button"
      accessibilityLabel={input.title}
      accessibilityHint={input.detail}
      {...(input.expanded === undefined ? {} : { accessibilityState: { expanded: input.expanded } })}
      onPress={input.onPress}
      style={{
        minHeight: 64,
        flexDirection: "row",
        alignItems: "center",
        gap: 12,
        paddingHorizontal: 14,
        paddingVertical: 12,
        borderRadius: 14,
        borderWidth: 1,
        borderColor: input.expanded ? ink : border,
        backgroundColor: surface,
      }}
    >
      <SymbolView name={input.icon} size={20} tintColor={ink} type="monochrome" />
      <View style={{ flex: 1, gap: 2 }}>
        <Text style={{ color: ink, fontSize: 16, fontWeight: "600" }}>{input.title}</Text>
        <Text style={{ color: muted, fontSize: 13 }}>{input.detail}</Text>
      </View>
    </Pressable>
  );

  return (
    <Sheet title={gt("New")} onClose={props.onClose}>
      <ScrollView contentContainerStyle={{ padding: 16, gap: 12 }} keyboardShouldPersistTaps="handled">
        {choice({
          testID: "new-sheet-chat",
          icon: { ios: "bubble.left", android: "chat_bubble" },
          title: gt("New chat"),
          detail: gt("Ask an agent in a new conversation"),
          onPress: () => {
            props.onClose();
            props.onNewChat();
          },
        })}
        {choice({
          testID: "new-sheet-terminal",
          icon: "terminal",
          title: gt("New terminal"),
          detail: gt("Open a shell on one of your machines"),
          expanded: terminalOpen,
          onPress: () => setTerminalOpen((open) => !open),
        })}
        {terminalOpen ? (
          <>
            <Text style={{ color: muted, fontSize: 13 }}>{gt("Machine")}</Text>
            <ScrollView horizontal showsHorizontalScrollIndicator={false} contentContainerStyle={{ gap: 8 }}>
              {chips.map((machine) =>
                chip(
                  machine.id,
                  machine.disabled ? gt("{machine} (offline)", { machine: machine.label }) : machine.label,
                  machine.id === machineId,
                  machine.disabled,
                  () => {
                    setPickedMachine(machine.id);
                    setPickedFolder(null);
                  },
                  "new-sheet-machine-" + machine.id,
                ),
              )}
            </ScrollView>
            <Text style={{ color: muted, fontSize: 13 }}>{gt("Folder")}</Text>
            <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
              {folders.map((entry) =>
                chip(entry.path, entry.label, custom === null && entry.path === folder, false, () => {
                  setCustomFolder("");
                  setPickedFolder(entry.path);
                }, "new-sheet-folder-" + entry.label),
              )}
            </View>
            <TextInput
              testID="new-sheet-custom-folder"
              accessibilityLabel={gt("Folder path")}
              placeholder={gt("Or type a folder, e.g. ~/code/app")}
              placeholderTextColor={muted}
              autoCapitalize="none"
              autoCorrect={false}
              value={customFolder}
              onChangeText={setCustomFolder}
              style={{ height: 44, borderRadius: 10, borderWidth: 1, borderColor: border, paddingHorizontal: 12, color: ink }}
            />
            {blocked !== null || creationError !== null ? <Text style={{ color: muted, fontSize: 13 }}>{blocked ?? creationError}</Text> : null}
            <Button
              tone="primary"
              label={creating ? gt("Opening terminal…") : gt("Open terminal")}
              disabled={blocked !== null || creating}
              onPress={async () => {
                if (blocked !== null || creatingRef.current || machineId === null) return;
                let targetId = hostThread?.id;
                const targetCwd = cwd ?? (homeRelative ? "/" : folder);
                if (targetId === undefined) {
                  creatingRef.current = true;
                  setCreating(true);
                  setCreationError(null);
                  const created = await settleChatCreation(async () => {
                    const modelSelection = resolveNewTaskModelSelection({ draftSelection: null, projectDefaultSelection: null, stickySelection: null, modelOptions: buildModelOptions(serverConfig, null, undefined, null) });
                    if (modelSelection === null) throw new Error(gt("No models available"));
                    const result = await createThread({ environmentId: machineId as EnvironmentId, input: { threadId: ThreadId.make(uuidv4()), projectId: ProjectId.make(`goat2-folder:${targetCwd}`), title: gt("New chat"), modelSelection, runtimeMode: DEFAULT_RUNTIME_MODE, interactionMode: DEFAULT_PROVIDER_INTERACTION_MODE, branch: null, worktreePath: null, creationSource: "mobile" } });
                    if (result._tag === "Failure") throw squashAtomCommandFailure(result);
                    if (!result.value.threadId) throw new Error(gt("An error occurred."));
                    return result.value.threadId;
                  }, gt("An error occurred."));
                  creatingRef.current = false;
                  setCreating(false);
                  if (!created.ok) {
                    setCreationError(created.message);
                    return;
                  }
                  targetId = created.value;
                }
                props.onClose();
                openTerminalInThread(navigation as never, {
                  environmentId: machineId as EnvironmentId,
                  threadId: targetId,
                  cwd: targetCwd,
                  ...(cdCommand === null ? {} : { initialInput: cdCommand }),
                  listedTerminalIds: terminals
                    .filter((entry) => entry.summary.threadId === targetId)
                    .map((entry) => entry.summary.terminalId),
                });
              }}
            />
          </>
        ) : null}
      </ScrollView>
    </Sheet>
  );
}
