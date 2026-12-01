import { useNavigation } from "@react-navigation/native";
import { useState } from "react";
import { Pressable, ScrollView, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { SymbolView, type AppSymbolName } from "../../components/ui/AppSymbol";
import { AppText as Text, AppTextInput as TextInput } from "../../components/ui/AppText";
import { GlassSurface } from "../../components/ui/GlassSurface";
import { uuidv4 } from "../../lib/uuid";
import { useProjects, useThreadShells } from "../../state/entities";
import { useEnvironments } from "../../state/environments";
import { useWorkspaceState } from "../../state/workspace";
import { MobileBotLibrary } from "../goat-bot/MobileBotLibrary";
import { MobileBotMemory } from "../goat-bot/MobileBotMemory";
import type { MobileNoteWording, MobileNoteWordings } from "../goat-bot/mobileNoteWordings";
import { openSettings } from "../settings/settings-navigation";
import {
  isMobilePreviewDemoAllowed,
  useMobilePreviewDemoState,
} from "../showcase/mobilePreviewDemo";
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
  const { presentationById } = useEnvironments();
  const projects = useProjects();
  const threads = useThreadShells();
  const demo = useMobilePreviewDemoState();
  const demoEnabled = demo.enabled && isMobilePreviewDemoAllowed();

  const [localSegment, setLocalSegment] = useState<LibrarySegment>("memory");
  const [machineIndex, setMachineIndex] = useState(0);
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState("");
  const [wordings, setWordings] = useState<MobileNoteWordings>(() => new Map());

  const segment: LibrarySegment = demoEnabled ? demo.librarySegment : localSegment;
  const environments = workspace.environments;
  const activeEnvironment =
    environments.length > 0 ? (environments[machineIndex % environments.length] ?? null) : null;
  const activeCapabilities = activeEnvironment
    ? presentationById.get(activeEnvironment.environmentId)?.serverConfig?.environment.capabilities
    : undefined;
  const activeConnected = activeEnvironment?.connectionState === "connected";
  const supportsBotLibrary = activeCapabilities?.goatBotLibrary === true;
  const supportsBotNotes = activeCapabilities?.goatBotNotes === true;

  const environmentProjects = activeEnvironment
    ? projects.filter((project) => project.environmentId === activeEnvironment.environmentId)
    : [];
  const normalizedQuery = searchQuery.trim().toLowerCase();
  const filteredProjects =
    normalizedQuery.length === 0
      ? environmentProjects
      : environmentProjects.filter(
          (project) =>
            project.title.toLowerCase().includes(normalizedQuery) ||
            project.workspaceRoot.toLowerCase().includes(normalizedQuery),
        );

  const bottomClearance = museDockBottomClearance({
    bottomInset: insets.bottom,
    showsComposer: false,
  });

  const machineLabel = demoEnabled
    ? segment === "files"
      ? "Mac Studio"
      : "juns"
    : (activeEnvironment?.environmentLabel ?? "No machine");
  const pathLabel =
    segment === "memory"
      ? `${demoEnabled || supportsBotNotes ? "~/.goat/memory" : "~/.goat2/memory"} · ${machineLabel}`
      : demoEnabled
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

  const handleToggleSearch = () => {
    setSearchOpen((open) => {
      if (open) setSearchQuery("");
      return !open;
    });
  };

  const handleWordingChange = (key: string, wording: MobileNoteWording | null) => {
    setWordings((current) => {
      const next = new Map(current);
      if (wording === null) next.delete(key);
      else next.set(key, wording);
      return next;
    });
  };

  const accountInitial = demoEnabled ? demo.accountName : "G";

  const renderPairMachineCard = (title: string, body: string) => (
    <View className="rounded-[20px] border border-border bg-card p-5">
      <Text className="font-goat-bold text-[15px] text-foreground">{title}</Text>
      <Text className="mt-1 mb-4 text-sm text-foreground-muted">{body}</Text>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel="Scan pairing QR code"
        onPress={() => openSettings(navigation, "SettingsEnvironmentNew")}
        className="min-h-[44px] flex-row items-center justify-center gap-2 rounded-full bg-primary px-4 py-2.5 active:opacity-80"
      >
        <SymbolView
          name="qrcode.viewfinder"
          size={16}
          tintColorClassName="accent-primary-foreground"
        />
        <Text className="font-goat-bold text-[15px] text-primary-foreground">Scan QR code</Text>
      </Pressable>
    </View>
  );

  return (
    <View className="flex-1 bg-screen" style={{ paddingTop: insets.top }}>
      {/* Top Bar */}
      <View className="flex-row items-center justify-between px-4 pt-2 pb-1">
        <AccountAvatarButton label={accountInitial} onPress={props.onOpenAccountMenu} />
        <GlassSurface style={{ width: 38, height: 38, borderRadius: 19 }}>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel="Filter library"
            onPress={handleToggleSearch}
            className="flex-1 items-center justify-center active:opacity-75"
          >
            <SymbolView
              name={searchOpen ? "xmark" : "magnifyingglass"}
              size={18}
              tintColorClassName="accent-icon"
            />
          </Pressable>
        </GlassSurface>
      </View>

      <Text className="px-4 pt-1 pb-2.5 font-goat-bold text-[28px] leading-[34px] text-foreground">
        Library
      </Text>

      {/* Inline Search Input */}
      {!demoEnabled && searchOpen ? (
        <View className="mx-4 mb-3 flex-row items-center gap-2 rounded-xl border border-input-border bg-input px-3 py-2">
          <SymbolView name="magnifyingglass" size={15} tintColorClassName="accent-icon-muted" />
          <TextInput
            accessibilityLabel="Search projects"
            placeholder="Filter projects by name or path"
            value={searchQuery}
            onChangeText={setSearchQuery}
            autoCapitalize="none"
            autoCorrect={false}
            className="min-w-0 flex-1 text-[15px] text-foreground"
          />
          {searchQuery.length > 0 ? (
            <Pressable
              accessibilityRole="button"
              accessibilityLabel="Clear search"
              onPress={() => setSearchQuery("")}
              hitSlop={8}
            >
              <SymbolView name="xmark.circle.fill" size={16} tintColorClassName="accent-icon-muted" />
            </Pressable>
          ) : null}
        </View>
      ) : null}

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
        {demoEnabled ? (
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
            {filteredProjects.length > 0 ? (
              <View>
                {filteredProjects.map((project) => {
                  const projectThreads = threads.filter(
                    (thread) =>
                      thread.environmentId === project.environmentId &&
                      thread.projectId === project.id &&
                      thread.deletedAt === null,
                  );
                  const activeProjectThreads = projectThreads.filter(
                    (thread) => thread.archivedAt === null,
                  );
                  const threadCount = activeProjectThreads.length;
                  const threadCountLabel = `${threadCount} ${threadCount === 1 ? "thread" : "threads"}`;
                  const sampleThread = activeProjectThreads[0] ?? projectThreads[0];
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
                          navigation.navigate("Thread", {
                            draft: {
                              requestId: uuidv4(),
                              environmentId: String(project.environmentId),
                              projectId: String(project.id),
                              title: project.title,
                            },
                          });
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
                          {project.workspaceRoot} · {threadCountLabel}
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
            ) : environmentProjects.length > 0 && normalizedQuery.length > 0 ? (
              <View className="rounded-[20px] border border-border bg-card p-5">
                <Text className="font-goat-bold text-[15px] text-foreground">
                  No matching folders
                </Text>
                <Text className="mt-1 text-sm text-foreground-muted">
                  No workspace folders match “{searchQuery.trim()}”.
                </Text>
              </View>
            ) : activeEnvironment ? (
              <View className="rounded-[20px] border border-border bg-card p-5">
                <Text className="font-goat-bold text-[15px] text-foreground">
                  No workspace folders yet
                </Text>
                <Text className="mt-1 text-sm text-foreground-muted">
                  Projects opened on {activeEnvironment.environmentLabel} will appear here.
                </Text>
              </View>
            ) : (
              renderPairMachineCard(
                "Pair a machine to browse files",
                "Scan your desktop QR code to inspect workspace folders and files from your phone.",
              )
            )}

            {activeEnvironment !== null && supportsBotLibrary ? (
              <MobileBotLibrary
                environmentId={activeEnvironment.environmentId}
                connected={activeConnected}
                supported={true}
              />
            ) : null}
          </View>
        ) : (
          <View className="gap-4 px-4 pt-1">
            {activeEnvironment !== null && supportsBotNotes ? (
              <MobileBotMemory
                environmentId={activeEnvironment.environmentId}
                connected={activeConnected}
                supported={true}
                member={false}
                wordings={wordings}
                onWordingChange={handleWordingChange}
              />
            ) : activeEnvironment !== null ? (
              <View className="rounded-[20px] border border-border bg-card p-5">
                <Text className="font-goat-bold text-[15px] text-foreground">
                  Machine memory browsing coming soon
                </Text>
                <Text className="mt-1 text-sm text-foreground-muted">
                  Browsing ~/.goat2/memory on {activeEnvironment.environmentLabel} is not yet
                  available over GOAT 2.
                </Text>
              </View>
            ) : (
              renderPairMachineCard(
                "Memory lives on your machine",
                "Pair a machine to view workspace folders and machine memory (~/.goat2/memory).",
              )
            )}
          </View>
        )}
      </ScrollView>
    </View>
  );
}
