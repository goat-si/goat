import {
  homeRelativeCd,
  isAbsoluteFolder,
  isHomeRelative,
  recentFolderChips,
  resolveTerminalSheetFolder,
  terminalLauncherMachines,
  type LauncherMachineRow,
} from "@goat2/client";
import {
  AuthTerminalOperateScope,
  DEFAULT_PROVIDER_INTERACTION_MODE,
  DEFAULT_RUNTIME_MODE,
  ProjectId,
  ThreadId,
  type EnvironmentId,
} from "@goat2/contracts";
import { squashAtomCommandFailure } from "@goat2/client-runtime/state/runtime";
import { useNavigation } from "@react-navigation/native";
import { useEffect, useRef, useState } from "react";
import { Pressable, ScrollView, TextInput, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { SymbolView, type AppSymbolName } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import { ModalSheet } from "../../components/ui/ModalSheet";
import { useSafeGT } from "../../i18n/safeGT";
import { buildModelOptions, resolveNewTaskModelSelection } from "../../lib/modelOptions";
import { uuidv4 } from "../../lib/uuid";
import { useEnvironmentServerConfig, useProjects, useThreadShells } from "../../state/entities";
import { readEnvironmentScope } from "../../state/session";
import { threadEnvironment } from "../../state/threads";
import { useAtomCommand } from "../../state/use-atom-command";
import { fleetMachineIsOnline } from "../fleet/fleetModel";
import { machineTransportId, threadMachineKey } from "../fleet/threadMachine";
import { useFleetMachines } from "../fleet/useFleetMachines";
import { useAppearancePreferences } from "../settings/appearance/AppearancePreferencesProvider";
import { openTerminalInThread } from "./openThreadTerminal";
import { rememberExecutionMachine } from "../../state/lastExecutionMachine";
import {
  MachineAction,
  MachineNotice,
  machineBlockMessage,
} from "../../components/ui/MachinePicker";
import { useExecutionMachine } from "../../state/execution-machine/useExecutionMachine";
import { NO_PROJECT_START_LOCATION_ID } from "../../lib/initialThreadProject";
import { lastTerminalFolder, rememberTerminalLaunch } from "./terminalLauncherMemory";
import { useTerminalSummariesAcross } from "./useTerminalSummariesAcross";

// A paired machine and a machine linked through it. GOAT 2 hosts do not report their OS to the phone yet (the session's
// server config carries a stand-in platform), so the row shows how the machine is reached rather than guessing an OS.
const DIRECT_MACHINE_ICON: AppSymbolName = "laptopcomputer";
const LINKED_MACHINE_ICON: AppSymbolName = "server.rack";

/**
 * The phone's terminal launcher for people with many machines. Machines come first: a search field once the list is
 * long, recent machines pinned on top, each row with its platform and whether it is online. The folder follows (recent
 * folders on that machine, home, or a typed path) and Open terminal stays in the thumb zone. A terminal runs inside a
 * chat on its machine: it joins that machine's most recent chat in the folder, else its most recent chat, and on a
 * paired machine with no chat it starts an empty one. A linked machine without a chat cannot host one from the phone,
 * so its row says to start a chat there first.
 */
export function NewTerminalSheet(props: { readonly onClose: () => void }) {
  const gt = useSafeGT();
  return (
    <ModalSheet title={gt("New terminal")} onClose={props.onClose} testID="terminal-launcher">
      <NewTerminalLauncher onClose={props.onClose} />
    </ModalSheet>
  );
}

/** The launcher's content inside [NewTerminalSheet]. */
function NewTerminalLauncher(props: { readonly onClose: () => void }) {
  const gt = useSafeGT();
  const navigation = useNavigation();
  const insets = useSafeAreaInsets();
  const { themeVariables } = useAppearancePreferences();
  const ink = themeVariables["--color-foreground"];
  const surface = themeVariables["--color-card"];
  const border = themeVariables["--color-border"];
  const muted = themeVariables["--color-foreground-muted"];
  const fleet = useFleetMachines();
  const shells = useThreadShells();
  const projects = useProjects();
  const createThread = useAtomCommand(threadEnvironment.create, { reportFailure: false });
  const [query, setQuery] = useState("");
  const host = useExecutionMachine();
  const [pickedMachine, setPickedMachine] = useState<{ id: string; label: string } | null>(null);
  // The folder picked or typed belongs to the machine it was chosen on; another machine (picked, or the default after
  // that one went offline) starts from its own folders.
  const [folderChoice, setFolderChoice] = useState<{
    readonly machineId: string | null;
    readonly picked: string | null;
    readonly typed: string;
  }>({ machineId: null, picked: null, typed: "" });
  const [creating, setCreating] = useState(false);
  const creatingRef = useRef(false);
  // A backing chat can finish after the launcher closed; it must not open a terminal the person walked away from.
  const mountedRef = useRef(true);
  // oxlint-disable-next-line goat/react-effect-budget -- marks the launcher closed so a chat creation that settles later does not navigate
  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);
  const [creationError, setCreationError] = useState<string | null>(null);

  const folderOf = (shell: (typeof shells)[number]) => {
    const path =
      shell.worktreePath ??
      projects.find((project) => project.environmentId === shell.environmentId && project.id === shell.projectId)
        ?.workspaceRoot ??
      null;
    // Only a folder the host can open as given: a GOAT Bot chat reports "~", which the host refuses as a cwd.
    return path !== null && isAbsoluteFolder(path) ? path : null;
  };
  const usedAt = (shell: (typeof shells)[number]) => Date.parse(shell.updatedAt) || 0;
  // The chats a terminal can join on a machine, newest first: those with a folder the host can open. Array.prototype
  // .toSorted does not exist on Hermes; sort the filtered copy instead.
  const chatsOn = (machineId: string) =>
    shells
      .filter((shell) => !shell.sideChatOf && threadMachineKey(shell) === machineId && folderOf(shell) !== null)
      .sort((a, b) => usedAt(b) - usedAt(a));

  const machines = fleet.map((machine) => {
    const id = String(machine.environmentId);
    const transport = machineTransportId(machine.environmentId);
    const direct = transport === machine.environmentId;
    const chats = chatsOn(id);
    const awake = fleetMachineIsOnline(machine);
    const canOperate = readEnvironmentScope(transport, AuthTerminalOperateScope);
    const reachable = awake && canOperate;
    return {
      id,
      label: machine.label,
      transport,
      direct,
      awake,
      canOperate,
      needsChat: !direct && chats.length === 0,
      online: reachable && (direct || chats.length > 0),
      lastUsedAt: chats[0] === undefined ? 0 : usedAt(chats[0]),
    };
  });
  const list = terminalLauncherMachines({ machines, lastPickedId: pickedMachine?.id ?? null, query });
  // An explicit pick still belongs to this launch if the machine disappears or loses access.
  const machineId = pickedMachine?.id ?? host.environmentId;
  const notice = pickedMachine === null ? machineBlockMessage(gt, host.resolution) : null;
  const machine = machines.find((entry) => entry.id === machineId) ?? null;
  const transport = machine?.transport ?? null;
  const serverConfig = useEnvironmentServerConfig(machine?.direct === true ? transport : null);
  const terminals = useTerminalSummariesAcross(transport === null ? [] : [transport]);

  const chats = machineId === null ? [] : chatsOn(machineId);
  const folders = recentFolderChips(
    chats.flatMap((shell) => {
      const path = folderOf(shell);
      return path === null ? [] : [{ path, usedAt: usedAt(shell) }];
    }),
  );
  const choice = folderChoice.machineId === machineId ? folderChoice : { picked: null, typed: "" };
  const pickedFolder = choice.picked;
  const customFolder = choice.typed;
  const setPickedFolder = (path: string) => setFolderChoice({ machineId, picked: path, typed: "" });
  const setCustomFolder = (typed: string) => setFolderChoice({ machineId, picked: pickedFolder, typed });
  const remembered = machineId === null ? null : lastTerminalFolder(machineId);
  const custom = customFolder.trim().length > 0 ? resolveTerminalSheetFolder(customFolder) : null;
  const folder = custom?.ok
    ? custom.path
    : (pickedFolder ?? (remembered !== null && folders.some((entry) => entry.path === remembered) ? remembered : null) ?? folders[0]?.path ?? "~");
  const hostThread =
    chats.find((shell) => {
      const path = folderOf(shell);
      return path !== null && (path === folder || path.replace(/[\\/]+$/, "") === folder);
    }) ?? chats[0] ?? null;
  // "~" is reached by the shell itself: the terminal opens in the chat's folder and runs cd once (the host neither
  // expands "~" nor reports the account's home).
  const homeRelative = isHomeRelative(folder);
  const cdCommand = homeRelative ? homeRelativeCd(folder) : null;
  const cwd = homeRelative ? (hostThread === null ? null : folderOf(hostThread)) : folder;
  const blocked = (() => {
    if (machines.length === 0) return gt("Pair a machine to open terminals on it.");
    if (notice !== null) return notice;
    if (!machine && pickedMachine !== null)
      return gt("{machine} is no longer in your fleet.", { machine: pickedMachine.label });
    if (!machine) return gt("No machine is online.");
    if (!machine.awake) return gt("{machine} is offline.", { machine: machine.label });
    if (!machine.canOperate) return gt("No terminal access");
    if (machine.needsChat) {
      return gt("No folders on {machine} yet. Start a thread there first.", { machine: machine.label });
    }
    if ((custom !== null && !custom.ok) || (homeRelative && cdCommand === null)) {
      return gt("Type a full folder path, starting with / or ~.");
    }
    return cwd === null && hostThread !== null
      ? gt("This chat has no folder yet. Pick a recent folder or type a full path.")
      : null;
  })();

  const openTerminal = async () => {
    if (blocked !== null || creatingRef.current || machine === null || machineId === null || transport === null) return;
    let targetId = hostThread?.id;
    const targetCwd = cwd ?? (homeRelative ? "/" : folder);
    if (targetId === undefined) {
      creatingRef.current = true;
      setCreating(true);
      setCreationError(null);
      const createFolderThread = async () => {
        const modelSelection = resolveNewTaskModelSelection({
          draftSelection: null,
          projectDefaultSelection: null,
          stickySelection: null,
          modelOptions: buildModelOptions(serverConfig, null, undefined, null),
        });
        if (modelSelection === null) throw new Error(gt("No models available"));
        const result = await createThread({
          environmentId: transport,
          input: {
            threadId: ThreadId.make(uuidv4()),
            projectId: ProjectId.make("goat2-folder:" + targetCwd),
            title: gt("New chat"),
            modelSelection,
            runtimeMode: DEFAULT_RUNTIME_MODE,
            interactionMode: DEFAULT_PROVIDER_INTERACTION_MODE,
            branch: null,
            worktreePath: null,
            creationSource: "mobile",
          },
        });
        if (result._tag === "Failure") throw squashAtomCommandFailure(result);
        if (!result.value.threadId) throw new Error(gt("An error occurred."));
        return result.value.threadId;
      };
      const created = await createFolderThread().then(
        (threadId) => ({ ok: true as const, threadId }),
        (error: unknown) => ({ ok: false as const, error }),
      );
      creatingRef.current = false;
      if (!mountedRef.current) return;
      setCreating(false);
      if (!created.ok) {
        setCreationError(created.error instanceof Error ? created.error.message : gt("An error occurred."));
        return;
      }
      targetId = created.threadId;
    }
    const primary = host.primary;
    props.onClose();
    openTerminalInThread(navigation as never, {
      environmentId: transport as EnvironmentId,
      threadId: targetId,
      cwd: targetCwd,
      onOpened: () => {
        rememberTerminalLaunch(machineId, folder);
        rememberExecutionMachine(primary, machineId as EnvironmentId);
      },
      ...(cdCommand === null ? {} : { initialInput: cdCommand }),
      listedTerminalIds: terminals
        .filter((entry) => entry.summary.threadId === targetId)
        .map((entry) => entry.summary.terminalId),
    });
  };

  const sectionLabel = (label: string) => (
    <Text style={{ color: muted, fontSize: 13, paddingTop: 8 }}>{label}</Text>
  );

  const machineRow = (row: LauncherMachineRow) => {
    const entry = machines.find((candidate) => candidate.id === row.id);
    const selected = row.id === machineId;
    const status =
      entry === undefined || !entry.awake
        ? gt("Offline")
        : !entry.canOperate
          ? gt("No terminal access")
          : entry.needsChat
            ? gt("Start a chat on this machine first")
            : gt("Online");
    return (
      <Pressable
        key={row.id}
        testID={"terminal-launcher-machine-" + row.id}
        accessibilityRole="button"
        accessibilityLabel={gt("{machine}, {status}", { machine: row.label, status })}
        accessibilityState={{ selected, disabled: row.disabled }}
        disabled={row.disabled}
        onPress={() => {
          setPickedMachine({ id: row.id, label: row.label });
          setCreationError(null);
        }}
        style={{
          minHeight: 56,
          flexDirection: "row",
          alignItems: "center",
          gap: 12,
          paddingHorizontal: 14,
          paddingVertical: 10,
          borderRadius: 14,
          borderWidth: 1,
          borderColor: selected ? ink : border,
          backgroundColor: surface,
          opacity: row.disabled ? 0.45 : 1,
        }}
      >
        <SymbolView
          name={entry?.direct === false ? LINKED_MACHINE_ICON : DIRECT_MACHINE_ICON}
          size={20}
          tintColor={ink}
          type="monochrome"
        />
        <View style={{ flex: 1, minWidth: 0, gap: 2 }}>
          <Text numberOfLines={1} style={{ color: ink, fontSize: 16, fontWeight: "600" }}>
            {row.label}
          </Text>
          <View style={{ flexDirection: "row", alignItems: "center", gap: 6 }}>
            <View
              testID={"terminal-launcher-status-" + row.id}
              className={row.online ? "size-2 rounded-full bg-status-online" : "size-2 rounded-full bg-icon-muted"}
            />
            <Text numberOfLines={1} style={{ color: muted, fontSize: 13, flexShrink: 1 }}>
              {status}
            </Text>
          </View>
        </View>
        {row.id === host.environmentId ? (
          <Text className="text-xs text-foreground-muted">{gt("Default")}</Text>
        ) : null}
        {selected ? (
          <SymbolView name="checkmark" size={16} tintColor={ink} type="monochrome" />
        ) : null}
      </Pressable>
    );
  };

  const chip = (key: string, label: string, selected: boolean, onPress: () => void, testID: string) => (
    <Pressable
      key={key}
      testID={testID}
      accessibilityRole="button"
      accessibilityState={{ selected }}
      onPress={onPress}
      style={{
        height: 36,
        paddingHorizontal: 12,
        justifyContent: "center",
        borderRadius: 18,
        borderWidth: 1,
        borderColor: selected ? ink : border,
        backgroundColor: selected ? ink : surface,
      }}
    >
      <Text numberOfLines={1} style={{ color: selected ? surface : ink, fontSize: 14 }}>
        {label}
      </Text>
    </Pressable>
  );

  const message = notice && machines.length > 0 ? null : (blocked ?? creationError);
  return (
    <View style={{ flex: 1 }}>
      <ScrollView
        keyboardShouldPersistTaps="handled"
        contentContainerStyle={{ paddingHorizontal: 16, paddingTop: 8, paddingBottom: 24, gap: 8 }}
      >
        {notice && machines.length > 0 ? (
          <MachineNotice
            catalog={host}
            message={notice}
            onPick={(id) => {
              setPickedMachine({ id, label: host.machines.find((m) => m.environmentId === id)?.name ?? id });
              setQuery("");
            }}
            retry={host.failed ? host.retry : undefined}
          />
        ) : null}
        {machine?.needsChat && machine.canOperate && machine.awake ? (
          <MachineAction
            title={gt("New thread on {machine}", { machine: machine.label })}
            onPress={() => {
              props.onClose();
              navigation.navigate("Thread", {
                draft: {
                  requestId: uuidv4(),
                  environmentId: machine.id,
                  projectId: NO_PROJECT_START_LOCATION_ID,
                },
              });
            }}
          />
        ) : null}
        {list.searchVisible ? (
          <View
            style={{
              height: 44,
              flexDirection: "row",
              alignItems: "center",
              gap: 8,
              paddingHorizontal: 12,
              borderRadius: 12,
              borderWidth: 1,
              borderColor: border,
              backgroundColor: surface,
            }}
          >
            <SymbolView name="magnifyingglass" size={16} tintColor={muted} type="monochrome" />
            <TextInput
              testID="terminal-launcher-search"
              accessibilityLabel={gt("Search machines")}
              placeholder={gt("Search machines")}
              placeholderTextColor={muted}
              autoCapitalize="none"
              autoCorrect={false}
              clearButtonMode="while-editing"
              value={query}
              onChangeText={setQuery}
              style={{ flex: 1, height: 44, color: ink, fontSize: 16 }}
            />
          </View>
        ) : null}
        {list.recent.length > 0 ? sectionLabel(gt("Recent")) : null}
        {list.recent.map(machineRow)}
        {machines.length > 0 ? sectionLabel(list.recent.length > 0 ? gt("All machines") : gt("Machine")) : null}
        {list.others.map(machineRow)}
        {machines.length > 0 && list.recent.length === 0 && list.others.length === 0 ? (
          <Text testID="terminal-launcher-no-match" style={{ color: muted, fontSize: 14, paddingVertical: 8 }}>
            {gt("No machines match “{query}”.", { query: query.trim() })}
          </Text>
        ) : null}
        {machine?.online ? (
          <>
            {sectionLabel(gt("Folder on {machine}", { machine: machine.label }))}
            <View style={{ flexDirection: "row", flexWrap: "wrap", gap: 8 }}>
              {folders.map((entry) =>
                chip(
                  entry.path,
                  entry.label,
                  custom === null && entry.path === folder,
                  () => setPickedFolder(entry.path),
                  "terminal-launcher-folder-" + entry.label,
                ),
              )}
            </View>
            <TextInput
              testID="terminal-launcher-custom-folder"
              accessibilityLabel={gt("Folder path")}
              placeholder={gt("Or type a folder, e.g. ~/code/app")}
              placeholderTextColor={muted}
              autoCapitalize="none"
              autoCorrect={false}
              value={customFolder}
              onChangeText={setCustomFolder}
              style={{
                height: 44,
                borderRadius: 12,
                borderWidth: 1,
                borderColor: border,
                backgroundColor: surface,
                paddingHorizontal: 12,
                color: ink,
                fontSize: 16,
              }}
            />
          </>
        ) : null}
      </ScrollView>
      <View
        style={{
          gap: 8,
          paddingHorizontal: 16,
          paddingTop: 12,
          paddingBottom: Math.max(insets.bottom, 12),
          borderTopWidth: 1,
          borderTopColor: border,
        }}
      >
        {message !== null ? (
          <Text testID="terminal-launcher-message" style={{ color: muted, fontSize: 13 }}>
            {message}
          </Text>
        ) : machine !== null ? (
          <Text numberOfLines={1} ellipsizeMode="middle" style={{ color: muted, fontSize: 13 }}>
            {gt("{machine} · {folder}", { machine: machine.label, folder })}
          </Text>
        ) : null}
        <Button
          tone="primary"
          fullWidth
          loading={creating}
          label={creating ? gt("Opening terminal…") : gt("Open terminal")}
          disabled={blocked !== null || creating}
          onPress={() => void openTerminal()}
        />
      </View>
    </View>
  );
}
