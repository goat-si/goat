import { useNavigation } from "@react-navigation/native";
import { useState } from "react";
import { Pressable, ScrollView, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { SymbolView, type AppSymbolName } from "../../components/ui/AppSymbol";
import { AppText as Text } from "../../components/ui/AppText";
import { GlassSurface } from "../../components/ui/GlassSurface";
import { useProjects, useThreadShells } from "../../state/entities";
import { useWorkspaceState } from "../../state/workspace";
import { MobileBotLibrary } from "../goat-bot/MobileBotLibrary";
import { MobileBotMemory } from "../goat-bot/MobileBotMemory";
import type { MobileNoteWording, MobileNoteWordings } from "../goat-bot/mobileNoteWordings";
import { useMobileBotRoster } from "../goat-bot/useMobileBotRoster";
import { openSettings } from "../settings/settings-navigation";
import { useMobilePreviewDemoState } from "../showcase/mobilePreviewDemo";
import { AccountAvatarButton } from "./AccountMenuPopover";
import { museDockBottomClearance } from "./WorkspaceMuseDock";

type LibrarySegment = "files" | "memory";

interface LibraryRowSpec {
  readonly id: string;
  readonly icon: AppSymbolName;
  readonly title: string;
  readonly subtitle?: string;
}

const MEMORY_TAXONOMY_ROWS: ReadonlyArray<LibraryRowSpec> = [
  { id: "episodic", icon: "folder.fill", title: "episodic", subtitle: "3 files" },
  { id: "projects", icon: "folder.fill", title: "projects", subtitle: "12 files" },
  { id: "people", icon: "folder.fill", title: "people" },
  { id: "agent", icon: "folder.fill", title: "agent" },
  { id: "concepts", icon: "folder.fill", title: "concepts" },
  { id: "bots", icon: "folder.fill", title: "bots", subtitle: "Per-bot MEMORY.md" },
  { id: "routines", icon: "folder.fill", title: "routines" },
  { id: "MEMORY.md", icon: "doc.text", title: "MEMORY.md", subtitle: "4 minutes ago" },
  { id: "USER.md", icon: "doc.text", title: "USER.md" },
];

const DEMO_FILES_ROWS: ReadonlyArray<LibraryRowSpec> = [
  { id: "apps", icon: "folder.fill", title: "apps", subtitle: "desktop, engine-helper, mobile, web" },
  { id: "crates", icon: "folder.fill", title: "crates", subtitle: "14 folders" },
  { id: "design", icon: "folder.fill", title: "design" },
  { id: "docs", icon: "folder.fill", title: "docs" },
  { id: "pen", icon: "folder.fill", title: "pen" },
  { id: "scripts", icon: "folder.fill", title: "scripts", subtitle: "lane-merge.sh, build-dev-app.sh" },
  { id: "AGENTS.md", icon: "doc.text", title: "AGENTS.md", subtitle: "Edited 12 minutes ago · 18 KB" },
  { id: "Cargo.toml", icon: "doc.text", title: "Cargo.toml" },
];

/**
 * GOAT 2 Library Tab (Part 9 boards C1 / 1M9S-0 and C4 / 33KF-0):
 * Top Files | Memory segmented switch, machine/folder path bar with Change,
 * and live workspace files / bot memory views.
 */
export function LibraryTabScreen(props: { readonly onOpenAccountMenu: () => void }) {
  const insets = useSafeAreaInsets();
  const navigation = useNavigation();
  const workspace = useWorkspaceState();
  const projects = useProjects();
  const threads = useThreadShells();
  const roster = useMobileBotRoster();
  const demo = useMobilePreviewDemoState();

  const [localSegment, setLocalSegment] = useState<LibrarySegment>("memory");
  const [machineIndex, setMachineIndex] = useState(0);
  const [wordings, setWordings] = useState<MobileNoteWordings>(() => new Map());

  const segment: LibrarySegment = demo.enabled ? demo.librarySegment : localSegment;
  const environments = workspace.environments;
  const activeEnvironment =
    environments.length > 0 ? environments[machineIndex % environments.length] : null;
  const environmentProjects = activeEnvironment
    ? projects.filter((project) => project.environmentId === activeEnvironment.environmentId)
    : [];

  const bottomClearance = museDockBottomClearance({
    bottomInset: insets.bottom,
    showsComposer: false,
  });

  const machineLabel = demo.enabled
    ? segment === "files"
      ? "Mac Studio"
      : "juns"
    : (activeEnvironment?.environmentLabel ?? "No machine");
  const pathLabel =
    segment === "memory"
      ? `~/.goat/memory · ${machineLabel}`
      : demo.enabled
        ? `~/Developer/goat2 · ${machineLabel}`
        : environmentProjects[0]
          ? `${environmentProjects[0].workspaceRoot} · ${machineLabel}`
          : `No workspace · ${machineLabel}`;

  const handleChangeMachine = () => {
    if (environments.length > 1) {
      setMachineIndex((idx) => (idx + 1) % environments.length);
      return;
    }
    openSettings(navigation, "SettingsEnvironments");
  };

  const handleWordingChange = (key: string, wording: MobileNoteWording | null) => {
    setWordings((current) => {
      const next = new Map(current);
      if (wording === null) next.delete(key);
      else next.set(key, wording);
      return next;
    });
  };

  const accountInitial = demo.enabled ? demo.accountName : "G";

  return (
    <View className="flex-1 bg-screen" style={{ paddingTop: insets.top }}>
      {/* Top Bar */}
      <View className="flex-row items-center justify-between px-4 pt-2 pb-1">
        <AccountAvatarButton label={accountInitial} onPress={props.onOpenAccountMenu} />
        <GlassSurface style={{ width: 38, height: 38, borderRadius: 19 }}>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel="Machines"
            onPress={() => openSettings(navigation, "SettingsEnvironments")}
            className="flex-1 items-center justify-center active:opacity-75"
          >
            <SymbolView name="magnifyingglass" size={18} tintColorClassName="accent-icon" />
          </Pressable>
        </GlassSurface>
      </View>

      <Text className="px-4 pt-1 pb-2.5 font-goat-bold text-[28px] leading-[34px] text-foreground">
        Library
      </Text>

      {/* Files | Memory Segmented Control */}
      <View className="mx-4 mb-3 flex-row rounded-xl bg-grouped-card p-1">
        {(
          [
            ["files", "Files"],
            ["memory", "Memory"],
          ] as const
        ).map(([key, label]) => {
          const active = segment === key;
          return (
            <Pressable
              key={key}
              accessibilityRole="tab"
              accessibilityState={{ selected: active }}
              onPress={() => setLocalSegment(key)}
              className={
                active
                  ? "min-h-[36px] flex-1 items-center justify-center rounded-lg bg-card py-1.5"
                  : "min-h-[36px] flex-1 items-center justify-center rounded-lg py-1.5"
              }
            >
              <Text
                className={
                  active
                    ? "font-goat-bold text-[14px] text-foreground"
                    : "font-goat-medium text-[14px] text-foreground-muted"
                }
              >
                {label}
              </Text>
            </Pressable>
          );
        })}
      </View>

      {/* Path & Machine Selector Row */}
      <View className="flex-row items-center gap-2 px-4 pb-2.5">
        <SymbolView name="folder" size={15} tintColorClassName="accent-icon-muted" />
        <Text numberOfLines={1} className="min-w-0 flex-1 text-[13px] text-foreground-muted">
          {pathLabel}
        </Text>
        <Pressable
          accessibilityRole="button"
          accessibilityLabel="Change machine"
          onPress={handleChangeMachine}
          hitSlop={8}
        >
          <Text className="font-goat-bold text-[13px] text-foreground">Change</Text>
        </Pressable>
      </View>

      <ScrollView
        className="flex-1"
        contentContainerStyle={{ paddingBottom: bottomClearance }}
        showsVerticalScrollIndicator={false}
      >
        {demo.enabled ? (
          <View className="px-4">
            {(segment === "memory" ? MEMORY_TAXONOMY_ROWS : DEMO_FILES_ROWS).map((row) => (
              <Pressable
                key={row.id}
                accessibilityRole="button"
                accessibilityLabel={row.title}
                onPress={() => openSettings(navigation, "SettingsEnvironments")}
                className="min-h-[54px] flex-row items-center gap-3.5 border-b border-border py-2.5 active:bg-row-hover"
              >
                <SymbolView name={row.icon} size={18} tintColorClassName="accent-icon" />
                <View className="min-w-0 flex-1">
                  <Text numberOfLines={1} className="font-goat-medium text-[16px] text-foreground">
                    {row.title}
                  </Text>
                  {row.subtitle ? (
                    <Text numberOfLines={1} className="text-[12px] text-foreground-muted">
                      {row.subtitle}
                    </Text>
                  ) : null}
                </View>
                <SymbolView
                  name="chevron.right"
                  size={12}
                  tintColorClassName="accent-icon-muted"
                />
              </Pressable>
            ))}
          </View>
        ) : segment === "files" ? (
          <View className="gap-4 px-4 pt-1">
            {environmentProjects.length > 0 ? (
              <View>
                {environmentProjects.map((project) => {
                  const sampleThread = threads.find(
                    (thread) =>
                      thread.environmentId === project.environmentId &&
                      thread.projectId === project.id,
                  );
                  return (
                    <Pressable
                      key={`${project.environmentId}:${project.id}`}
                      accessibilityRole="button"
                      accessibilityLabel={`Browse ${project.title}`}
                      onPress={() => {
                        if (sampleThread) {
                          navigation.navigate("ThreadFiles", {
                            environmentId: String(sampleThread.environmentId),
                            threadId: String(sampleThread.id),
                          });
                        } else {
                          openSettings(navigation, "SettingsEnvironments");
                        }
                      }}
                      className="min-h-[54px] flex-row items-center gap-3.5 border-b border-border py-2.5 active:bg-row-hover"
                    >
                      <SymbolView name="folder.fill" size={18} tintColorClassName="accent-icon" />
                      <View className="min-w-0 flex-1">
                        <Text
                          numberOfLines={1}
                          className="font-goat-medium text-[16px] text-foreground"
                        >
                          {project.title}
                        </Text>
                        <Text numberOfLines={1} className="text-[12px] text-foreground-muted">
                          {project.workspaceRoot}
                        </Text>
                      </View>
                      <SymbolView
                        name="chevron.right"
                        size={12}
                        tintColorClassName="accent-icon-muted"
                      />
                    </Pressable>
                  );
                })}
              </View>
            ) : (
              <View className="rounded-[20px] border border-border bg-card p-5">
                <Text className="font-goat-bold text-[15px] text-foreground">
                  {activeEnvironment ? "No workspace folders yet" : "Pair a machine to browse files"}
                </Text>
                <Text className="mt-1 text-sm text-foreground-muted">
                  Choose a paired machine to inspect its projects and saved bot artifacts.
                </Text>
              </View>
            )}

            {roster.environmentId !== null ? (
              <MobileBotLibrary
                environmentId={roster.environmentId}
                connected={roster.connected}
                supported={true}
              />
            ) : null}
          </View>
        ) : (
          <View className="gap-4 px-4 pt-1">
            {roster.environmentId !== null ? (
              <MobileBotMemory
                environmentId={roster.environmentId}
                connected={roster.connected}
                supported={true}
                member={false}
                wordings={wordings}
                onWordingChange={handleWordingChange}
              />
            ) : (
              <View className="rounded-[20px] border border-border bg-card p-5">
                <Text className="font-goat-bold text-[15px] text-foreground">
                  Memory lives on your machine
                </Text>
                <Text className="mt-1 text-sm text-foreground-muted">
                  Pair a machine to view and edit ~/.goat/memory (episodic, projects, people,
                  routines, MEMORY.md).
                </Text>
              </View>
            )}
          </View>
        )}
      </ScrollView>
    </View>
  );
}
