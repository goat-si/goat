import { useNavigation, type StaticScreenProps } from "@react-navigation/native";
import { useSafeGT, type SafeGTFn } from "../../i18n/safeGT";
import { isAtomCommandInterrupted } from "@goat/client-runtime/state/runtime";
import * as Dialog from "../../components/ui/Dialog";
import { SettingsRow } from "./components/SettingsRow";
import { commandFailureText } from "../../lib/commandFailureText";
import { AllowedApps } from "./computerUse/AllowedApps";
import {
  AuthSettingsWriteScope,
  CODEX_APP_SERVER_ISOLATION_DEFAULT,
  type EnvironmentId,
} from "@goat/contracts";
import { readEnvironmentScope, useEnvironmentsWithScope } from "../../state/session";
import { ScreenScrollView as ScrollView } from "../../components/ui/ScreenScrollView";
import { AppText as Text } from "../../components/ui/AppText";
import {
  DEFAULT_SERVER_SETTINGS,
  environmentDeliversBuiltInSkill,
  resolveProjectBuiltInSkillEnabled,
  type BuiltInSkillName,
  type ResponseStreamingMode,
  type ServerSettings,
  type ServerSettingsPatch,
  type ThreadEnvMode,
  type WorktreeSubmodules,
  PROJECT_SCOPED_SERVER_SETTING_KEYS,
  type ProjectScopedServerSettingKey,
} from "@goat/contracts";
import type { AgentToolListing } from "@goat/contracts/agentSurface/listing";
import { useEffect, useRef, useState } from "react";
import { View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";

import { RUNTIME_MODE_CHOICES } from "../threads/thread-settings-options";
import { SettingsScreen } from "./components/SettingsScreen";
import {
  AndroidSettingsEnvironmentFilter,
  SettingsEnvironmentFilterHeader,
} from "./components/SettingsEnvironmentFilterHeader";
import { BranchNamingSettings } from "./components/BranchNamingSettings";
import { StandingInstructionsSettings } from "./components/StandingInstructionsSettings";
import { BlockedBrowserHostsSettings } from "./components/BlockedBrowserHostsSettings";
import { DatabaseStorageNotice } from "./components/DatabaseStorageNotice";
import { SettingsChoiceRow } from "./components/SettingsChoiceRow";
import { SettingsSection } from "./components/SettingsSection";
import { SettingsSwitchRow } from "./components/SettingsSwitchRow";
import { TelemetryConsentSection } from "./TelemetryConsentSection";
import { ComputerUseHistoryRetentionRow } from "./computerUse/ComputerUseHistoryRetentionRow";
import {
  ComputerUseAdvancedRow,
  useComputerUseAdvanced,
} from "./computerUse/ComputerUseAdvancedRow";
import { SettingsProjectOverridesSection } from "./components/SettingsProjectOverridesSection";
import { useSettingsEnvironmentFilter } from "./settings-environment-filter";
import { useSettingsWriter } from "./useSettingsWriter";
import { serverEnvironment } from "../../state/server";
import { useAtomCommand } from "../../state/use-atom-command";
import {
  planMobileBuiltInSkillToggle,
  planMobileBuiltInSkillProjectPatch,
  planMobileScopedSettingsClear,
  planMobileScopedSettingsPatch,
  resolveMobileSettingsTargets,
  uniformMobileSetting,
  type ScopedMobileSettingsTarget,
} from "./settings-scoped-server";
import { PullRequestGlyph } from "../pull-requests/pullRequestGlyphs";
import { isSourceControlProviderOffered } from "@goat/client-runtime/operations/projects";
import { sourceControlClients } from "@goat/client-runtime/source-control-clients";
import { AgentWorkspaceTerminalSettings } from "./AgentWorkspaceTerminalSettings";
import { RemoteLiveAccessSection } from "./remoteLiveAccess/RemoteLiveAccessSection";
import { type SettingsPage } from "./settingsServerControlConstants";

function pageTitle(page: SettingsPage, gt: SafeGTFn): string {
  switch (page) {
    case "new-threads":
      return gt("New threads");
    case "source-control":
      return gt("Source control");
    case "agent-behavior":
      return gt("Agent behavior");
    case "maintenance":
      return gt("Maintenance");
  }
}

function localizedSkill(name: BuiltInSkillName, gt: SafeGTFn) {
  if (name === "goat-discipline") {
    return {
      name,
      title: gt("Development discipline skill"),
      subtitle: gt(
        "Built in. On a turn whose message names $goat-discipline, agents get GOAT's longer guidance for code changes. Off keeps it out of the $ menu and out of turns.",
      ),
      projectDescription: gt("Load it in this project when a message names $goat-discipline."),
    };
  }
  return {
    name,
    title: gt("GOAT Docs skill"),
    subtitle: gt(
      "Built in. On a turn whose message names $goat-docs, agents answer questions about GOAT from its user guides and cite them. Off keeps it out of the $ menu and out of turns.",
    ),
    projectDescription: gt("Load it in this project when a message names $goat-docs."),
  };
}

const PAGE_PROJECT_KEYS: Record<SettingsPage, readonly ProjectScopedServerSettingKey[]> = {
  "new-threads": ["defaultThreadEnvMode", "worktreeSubmodules", "defaultRuntimeMode"],
  "source-control": [
    "defaultAutoPull",
    "removeAgentCreditsOnMerge",
    "newWorktreesStartFromOrigin",
    "branchNamingMode",
    "branchNamePrefix",
    "branchNameInstructions",
  ],
  "agent-behavior": [
    "responseStreamingMode",
    "enableAgentBrowserAccess",
    "standingInstructions",
    "agentWorkspaceAccess",
    "agentTerminalAccess",
  ],
  maintenance: ["continueThreadsAfterServerUpdate", "codexTurnsSurviveServerStop"],
};

// choices localized inside ServerSettingsDetail

export function SettingsEnvironmentNewThreadsRouteScreen() {
  return <ServerSettingsDetail page="new-threads" />;
}

export function SettingsEnvironmentSourceControlRouteScreen() {
  return <ServerSettingsDetail page="source-control" />;
}

export function SettingsEnvironmentAgentBehaviorRouteScreen({
  route,
}: Partial<StaticScreenProps<{ readonly environmentId?: EnvironmentId } | undefined>>) {
  return (
    <ServerSettingsDetail page="agent-behavior" focusEnvironmentId={route?.params?.environmentId} />
  );
}

export function SettingsEnvironmentMaintenanceRouteScreen() {
  return <ServerSettingsDetail page="maintenance" />;
}

function ServerSettingsDetail(props: {
  readonly page: SettingsPage;
  /** Set when the composer's computer use setup link opens this page for its environment. */
  readonly focusEnvironmentId?: EnvironmentId | undefined;
}) {
  const gt = useSafeGT();
  const submoduleChoices: ReadonlyArray<{ readonly mode: WorktreeSubmodules | null; readonly label: string; readonly description: string }> = [
    { mode: null, label: gt("Inherit"), description: gt("Use the repository's goat.json, or initialize recursively.") },
    { mode: "recursive", label: gt("Recursive"), description: gt("Initialize nested submodules too.") },
    { mode: "top-level", label: gt("Top level only"), description: gt("Skip submodules declared inside other submodules.") },
    { mode: "none", label: gt("Skip"), description: gt("Leave submodules empty for a setup script.") },
  ];
  const workspaceChoices: ReadonlyArray<{ readonly mode: ThreadEnvMode | null; readonly label: string; readonly description: string }> = [
    { mode: null, label: gt("Inherit"), description: gt("Use the repository's goat.json, or Local.") },
    { mode: "local", label: gt("Local"), description: gt("Start new threads in the existing workspace.") },
    { mode: "worktree", label: gt("New worktree"), description: gt("Give each new thread a separate checkout.") },
  ];
  const streamingChoices: ReadonlyArray<{ readonly mode: ResponseStreamingMode; readonly label: string; readonly description: string }> = [
    { mode: "turn", label: gt("After the turn"), description: gt("Show the answer when the agent finishes.") },
    { mode: "paragraph", label: gt("Finished paragraphs"), description: gt("Show each paragraph or code block as it completes.") },
  ];
  const toolListingChoices: ReadonlyArray<{ readonly listing: AgentToolListing; readonly label: string; readonly description: string }> = [
    { listing: "core", label: gt("Core"), description: gt("Two GOAT tools that look up and run the rest.") },
    { listing: "full", label: gt("All tools"), description: gt("Every tool up front. Can make each agent's first prompt much larger.") },
    { listing: "core_eval", label: gt("Core + goat_eval"), description: gt("Core, plus goat_eval to run several GOAT calls as one program. Opt-in while measured.") },
  ];
  const insets = useSafeAreaInsets();
  const navigation = useNavigation();
  const { selectedTargets, projectGroups, selectedProjectKey, focusEnvironment } =
    useSettingsEnvironmentFilter();
  const { focusEnvironmentId } = props;
  useEffect(() => {
    if (focusEnvironmentId !== undefined) focusEnvironment(focusEnvironmentId);
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- Focus once per link; later user filter changes must stick.
  }, [focusEnvironmentId]);
  const selectedProject = projectGroups.find((group) => group.key === selectedProjectKey);
  const writableEnvironments = useEnvironmentsWithScope(selectedTargets, AuthSettingsWriteScope);
  const projectSelected = selectedProjectKey !== null;
  const targets = resolveMobileSettingsTargets(
    selectedTargets,
    projectSelected ? (selectedProject?.members.map((member) => member.project) ?? []) : null,
  );
  const [pendingWrites, setPendingWrites] = useState(0);
  const writeInFlight = useRef(false);
  // Closing views can save after controls disable; queue those patches behind the pending write.
  const queuedPatch = useRef<{ key: string; patch: ServerSettingsPatch } | null>(null);
  const targetsKey = targets
    .map((target) => `${target.environment.environmentId}:${target.projectId}`)
    .join(",");
  const [pendingTargets, setPendingTargets] = useState<
    readonly ScopedMobileSettingsTarget[] | null
  >(null);
  const canWriteSettings =
    targets.length > 0 &&
    targets.every((target) => writableEnvironments.has(target.environment.environmentId));
  const displayTargets = pendingWrites > 0 && pendingTargets !== null ? pendingTargets : targets;
  const hasConnectedSelection = targets.length > 0;
  const reference = displayTargets[0] ?? null;
  const uniform = <K extends keyof ServerSettings>(key: K) =>
    uniformMobileSetting(displayTargets, key);
  // `uniform` folds a real null into "mixed"; nullable keys need the distinction.
  const isMixed = (key: keyof ServerSettings) =>
    reference === null ||
    displayTargets.some((entry) => entry.settings[key] !== reference.settings[key]);
  const skillOn = (entry: { settings: ServerSettings }, skill = "computer-use") =>
    !entry.settings.disabledBuiltInSkills.includes(skill);
  const computerUseAdvanced = useComputerUseAdvanced();
  const supportedSkills = (["goat-discipline", "goat-docs"] as const)
    .filter(
      (name) =>
        targets.length > 0 &&
        targets.every((target) =>
          environmentDeliversBuiltInSkill(
            target.environment.serverConfig.environment.capabilities,
            name,
          ),
        ),
    )
    .map((name) => localizedSkill(name, gt));
  const skillValues = (name: BuiltInSkillName) =>
    displayTargets.map((target) => ({
      enabled: resolveProjectBuiltInSkillEnabled(
        target.environment.serverConfig.settings,
        target.projectId,
        name,
      ),
      override:
        target.projectId === null
          ? undefined
          : target.environment.serverConfig.settings.projectSettingsOverrides[target.projectId]
              ?.builtInSkills?.[name]?.enabled,
    }));
  const computerUseSkillOn =
    reference !== null && displayTargets.every((entry) => skillOn(entry) === skillOn(reference))
      ? skillOn(reference)
      : null;
  const screenCodeSkillOn =
    reference !== null &&
    displayTargets.every(
      (entry) => skillOn(entry, "screen-code") === skillOn(reference, "screen-code"),
    )
      ? skillOn(reference, "screen-code")
      : null;
  const writeSettings = useSettingsWriter();
  const removeAllowedApp = useAtomCommand(serverEnvironment.removeComputerUseAllowedApp, {
    label: "remove allowed app",
    reportFailure: true,
  });
  const write = (patch: ServerSettingsPatch) => {
    if (writeInFlight.current) {
      const queued = queuedPatch.current;
      queuedPatch.current = {
        key: targetsKey,
        patch: queued?.key === targetsKey ? { ...queued.patch, ...patch } : patch,
      };
      return;
    }
    if (
      !hasConnectedSelection ||
      !targets.every((target) =>
        readEnvironmentScope(target.environment.environmentId, AuthSettingsWriteScope),
      )
    )
      return;
    const writes = planMobileScopedSettingsPatch(targets, projectSelected, patch);
    if (writes.length === 0) return;
    writeInFlight.current = true;
    setPendingTargets(targets);
    setPendingWrites((count) => count + 1);
    void writeSettings(targets, writes).finally(() => {
      writeInFlight.current = false;
      setPendingTargets(null);
      setPendingWrites((count) => count - 1);
      const queued = queuedPatch.current;
      queuedPatch.current = null;
      // These targets may not show this write yet, so send it again with the
      // queued patch; project overrides are replaced whole.
      if (queued?.key === targetsKey) write({ ...patch, ...queued.patch });
    });
  };
  // Each environment gets its own patch; a draft queued over these targets would undo them.
  const writeEach = (writes: Parameters<typeof writeSettings>[1]) => {
    if (
      writeInFlight.current ||
      !targets.every((target) =>
        readEnvironmentScope(target.environment.environmentId, AuthSettingsWriteScope),
      )
    )
      return;
    if (writes.length === 0) return;
    writeInFlight.current = true;
    setPendingTargets(targets);
    setPendingWrites((count) => count + 1);
    void writeSettings(targets, writes).finally(() => {
      writeInFlight.current = false;
      queuedPatch.current = null;
      setPendingTargets(null);
      setPendingWrites((count) => count - 1);
    });
  };
  const clearProjectOverrides = () =>
    writeEach(
      planMobileScopedSettingsClear(
        targets,
        PAGE_PROJECT_KEYS[props.page],
        props.page === "agent-behavior" ? supportedSkills.map((skill) => skill.name) : [],
      ),
    );
  const supportsProjectOverrides = targets.every(
    (target) =>
      target.environment.serverConfig.environment.capabilities.projectSettingsOverrides === true,
  );
  const disabled =
    !canWriteSettings ||
    pendingWrites > 0 ||
    !hasConnectedSelection ||
    (projectSelected && !supportsProjectOverrides);
  const supportsContinuation = targets.every(
    (target) =>
      target.environment.serverConfig.environment.capabilities.threadRestartContinuation === true,
  );
  // Older servers drop the patch, so their switches stay on and disabled.
  const supportsOfferedHosts = targets.every(
    (target) =>
      target.environment.serverConfig.environment.capabilities.offeredSourceControlProviders ===
      true,
  );
  const supportsCodexSurvival = targets.every(
    (target) => target.environment.serverConfig.environment.capabilities.codexTurnSurvival === true,
  );
  const supportsCodexIsolation = targets.every(
    (target) =>
      target.environment.serverConfig.environment.capabilities.codexAppServerIsolation === true,
  );
  const supportsKeepAwake = targets.every(
    (target) =>
      target.environment.serverConfig.environment.capabilities.keepAwakeWhileAgentsWork === true,
  );
  const supportsAutomaticServerUpdates = targets.every(
    (target) =>
      target.environment.serverConfig.environment.capabilities.automaticServerUpdates === true,
  );
  const disabledFor = (key: string) =>
    disabled ||
    (projectSelected &&
      !PROJECT_SCOPED_SERVER_SETTING_KEYS.includes(
        key as (typeof PROJECT_SCOPED_SERVER_SETTING_KEYS)[number],
      ));

  return (
    <>
      <SettingsEnvironmentFilterHeader />
      <SettingsScreen
        title={pageTitle(props.page, gt)}
        trailing={<AndroidSettingsEnvironmentFilter />}
      >
        <ScrollView
          contentInsetAdjustmentBehavior="automatic"
          showsVerticalScrollIndicator={false}
          className="flex-1"
          contentContainerClassName="gap-6 px-5 pt-4"
          contentContainerStyle={{ paddingBottom: Math.max(insets.bottom, 18) + 18 }}
        >
          {!hasConnectedSelection || reference === null ? (
            <Text className="px-2 text-base text-foreground-muted">
              {projectSelected
                ? gt("Select a project with a checkout on a connected environment.")
                : gt("Use the filter above to select a connected environment.")}
            </Text>
          ) : (
            <>
              {projectSelected ? (
                <SettingsProjectOverridesSection
                  projectLabel={selectedProject?.label ?? gt("Unavailable project")}
                  hasOverrides={targets.some((target) => {
                    const projectId = target.projectId;
                    return (
                      PAGE_PROJECT_KEYS[props.page].some(
                        (key) => target.sources[key] === "project",
                      ) ||
                      (props.page === "agent-behavior" &&
                        projectId !== null &&
                        supportedSkills.some(
                          (skill) =>
                            target.environment.serverConfig.settings.projectSettingsOverrides[
                              projectId
                            ]?.builtInSkills?.[skill.name]?.enabled !== undefined,
                        ))
                    );
                  })}
                  supportsOverrides={supportsProjectOverrides}
                  pending={pendingWrites > 0}
                  disabled={!canWriteSettings}
                  onClear={clearProjectOverrides}
                />
              ) : null}
              {props.page === "new-threads" ? (
                <>
                  <SettingsSection
                    title={gt("Default workspace")}
                    trailing={
                      pendingWrites === 0 && isMixed("defaultThreadEnvMode") ? (
                        <MixedValuesLabel projectSelected={projectSelected} />
                      ) : null
                    }
                  >
                    {workspaceChoices.filter(
                      (choice) => choice.mode !== null || !projectSelected,
                    ).map((choice, index) => (
                      <SettingsChoiceRow
                        key={choice.mode ?? "inherit"}
                        label={choice.label}
                        description={choice.description}
                        selected={
                          !isMixed("defaultThreadEnvMode") &&
                          uniform("defaultThreadEnvMode") === choice.mode
                        }
                        separated={index > 0}
                        disabled={disabledFor("defaultThreadEnvMode")}
                        onPress={() => write({ defaultThreadEnvMode: choice.mode })}
                      />
                    ))}
                  </SettingsSection>
                  <SettingsSection
                    title={gt("Worktree submodules")}
                    trailing={
                      pendingWrites === 0 && isMixed("worktreeSubmodules") ? (
                        <MixedValuesLabel projectSelected={projectSelected} />
                      ) : null
                    }
                  >
                    {submoduleChoices.filter(
                      (choice) => choice.mode !== null || !projectSelected,
                    ).map((choice, index) => (
                      <SettingsChoiceRow
                        key={choice.mode ?? "inherit"}
                        label={choice.label}
                        description={choice.description}
                        selected={
                          !isMixed("worktreeSubmodules") &&
                          uniform("worktreeSubmodules") === choice.mode
                        }
                        separated={index > 0}
                        disabled={disabledFor("worktreeSubmodules")}
                        onPress={() => write({ worktreeSubmodules: choice.mode })}
                      />
                    ))}
                  </SettingsSection>
                  <SettingsSection
                    title={gt("Default permissions")}
                    trailing={
                      pendingWrites === 0 && uniform("defaultRuntimeMode") === null ? (
                        <MixedValuesLabel projectSelected={projectSelected} />
                      ) : null
                    }
                  >
                    {RUNTIME_MODE_CHOICES.map((choice, index) => (
                      <SettingsChoiceRow
                        key={choice.mode}
                        label={choice.label}
                        description={choice.description}
                        selected={uniform("defaultRuntimeMode") === choice.mode}
                        separated={index > 0}
                        disabled={disabledFor("defaultRuntimeMode")}
                        onPress={() => write({ defaultRuntimeMode: choice.mode })}
                      />
                    ))}
                  </SettingsSection>
                  <SettingsSection
                    title={gt("Keep Codex turns running")}
                    trailing={
                      pendingWrites === 0 && uniform("codexTurnsSurviveServerStop") === null ? (
                        <MixedValuesLabel projectSelected={projectSelected} />
                      ) : null
                    }
                  >
                    {(
                      [
                        { mode: "off", label: gt("Off") },
                        { mode: "restart", label: gt("Restarts and updates (default)") },
                        { mode: "always", label: gt("Also after quitting the app") },
                      ] as const
                    ).map((choice, index) => (
                      <SettingsChoiceRow
                        key={choice.mode}
                        label={choice.label}
                        description={gt("Keep the current Codex turn running on macOS or Linux.")}
                        selected={uniform("codexTurnsSurviveServerStop") === choice.mode}
                        separated={index > 0}
                        disabled={
                          disabledFor("codexTurnsSurviveServerStop") || !supportsCodexSurvival
                        }
                        onPress={() => write({ codexTurnsSurviveServerStop: choice.mode })}
                      />
                    ))}
                  </SettingsSection>
                  <SettingsSection
                    title={gt("Codex app-servers")}
                    trailing={
                      pendingWrites === 0 && uniform("codexAppServerIsolation") === null ? (
                        <MixedValuesLabel projectSelected={projectSelected} />
                      ) : null
                    }
                  >
                    {(
                      [
                        { mode: "thread", label: gt("One per thread") },
                        { mode: "shared", label: gt("Shared") },
                      ] as const
                    ).map((choice, index) => (
                      <SettingsChoiceRow
                        key={choice.mode}
                        label={
                          choice.mode === CODEX_APP_SERVER_ISOLATION_DEFAULT
                            ? gt("{label} (default)", { label: choice.label })
                            : choice.label
                        }
                        description={
                          projectSelected
                            ? gt("Environment-wide setting. Select All projects to change it.")
                            : gt("Applies to new Codex threads. Existing threads keep their process.")
                        }
                        selected={uniform("codexAppServerIsolation") === choice.mode}
                        separated={index > 0}
                        disabled={disabledFor("codexAppServerIsolation") || !supportsCodexIsolation}
                        onPress={() => write({ codexAppServerIsolation: choice.mode })}
                      />
                    ))}
                  </SettingsSection>
                </>
              ) : null}

              {props.page === "source-control" ? (
                <>
                  <BranchNamingSettings
                    key={targetsKey}
                    mode={uniform("branchNamingMode")}
                    prefix={uniform("branchNamePrefix")}
                    instructions={uniform("branchNameInstructions")}
                    disabled={disabledFor("branchNamingMode")}
                    onChange={write}
                  />
                  <SettingsSection title={gt("Pull requests")}>
                    <SettingsSwitchRow
                      icon={PullRequestGlyph.merged}
                      label={gt("Remove agent credits when merging")}
                      subtitle={gt(
                        "Remove recognized agent credits from merge and squash messages on hosts that support it, keeping human co-authors. Includes auto-merge. Excludes merge queues, stack merges, and existing commits.",
                      )}
                      value={uniform("removeAgentCreditsOnMerge")}
                      disabled={disabledFor("removeAgentCreditsOnMerge")}
                      onValueChange={(value) => write({ removeAgentCreditsOnMerge: value })}
                    />
                  </SettingsSection>
                  {projectSelected ? null : (
                    <SettingsSection
                      title={gt("Project sources")}
                      footer={gt("Hosts offered when adding or publishing a project.")}
                    >
                      {sourceControlClients.definitions.map((definition) => {
                        const offered = displayTargets.map((target) =>
                          isSourceControlProviderOffered(target.settings, definition.kind),
                        );
                        return (
                          <SettingsSwitchRow
                            key={definition.kind}
                            label={definition.pickerLabel}
                            value={
                              offered.every((value) => value === offered[0])
                                ? (offered[0] ?? null)
                                : null
                            }
                            disabled={
                              disabledFor("offeredSourceControlProviders") || !supportsOfferedHosts
                            }
                            onValueChange={(value) =>
                              write({ offeredSourceControlProviders: { [definition.kind]: value } })
                            }
                          />
                        );
                      })}
                    </SettingsSection>
                  )}
                  <SettingsSection title={gt("Default branch")}>
                    <SettingsSwitchRow
                      icon="arrow.down.circle"
                      label={gt("Automatically pull")}
                      subtitle={gt("Keep the default branch current when there are no local changes.")}
                      value={uniform("defaultAutoPull")}
                      disabled={disabledFor("defaultAutoPull")}
                      onValueChange={(value) => write({ defaultAutoPull: value })}
                    />
                  </SettingsSection>
                  <SettingsSection title={gt("Clones")}>
                    <SettingsSwitchRow
                      icon="folder"
                      label={gt("Clone into host folders")}
                      subtitle={gt("Clones go to github.com/owner/repo under the Add project folder, like ghq.")}
                      value={uniform("ghqCloneLayout")}
                      disabled={disabledFor("ghqCloneLayout")}
                      onValueChange={(value) => write({ ghqCloneLayout: value })}
                    />
                  </SettingsSection>
                  <SettingsSection title={gt("Worktrees")}>
                    <SettingsSwitchRow
                      icon="arrow.triangle.branch"
                      label={gt("Start from remote")}
                      subtitle={gt(
                        "Uses the latest commit of the base branch’s tracked remote branch, even if its name differs. Otherwise uses the same-named branch on origin. Uses your local branch if that remote branch is missing.",
                      )}
                      value={uniform("newWorktreesStartFromOrigin")}
                      disabled={disabledFor("newWorktreesStartFromOrigin")}
                      onValueChange={(value) => write({ newWorktreesStartFromOrigin: value })}
                    />
                  </SettingsSection>
                </>
              ) : null}

              {props.page === "agent-behavior" ? (
                <>
                  <AgentWorkspaceTerminalSettings
                    targets={displayTargets}
                    projectSelected={projectSelected}
                    disabled={disabled}
                    write={write}
                    writeEach={writeEach}
                  />
                  {supportedSkills.map((skill) => {
                    const values = skillValues(skill.name);
                    const skillReference = values[0];
                    const skillMixed = values.some(
                      (value) =>
                        value.enabled !== skillReference?.enabled ||
                        value.override !== skillReference?.override,
                    );
                    return (
                      <SettingsSection
                        key={skill.name}
                        title={skill.title}
                        trailing={
                          skillMixed ? <MixedValuesLabel projectSelected={projectSelected} /> : null
                        }
                      >
                        {projectSelected ? (
                          ([undefined, true, false] as const).map((enabled, index) => (
                            <SettingsChoiceRow
                              key={String(enabled)}
                              label={enabled === undefined ? gt("Inherit") : enabled ? gt("On") : gt("Off")}
                              description={
                                enabled === undefined
                                  ? gt("Follow the environment.")
                                  : enabled
                                    ? skill.projectDescription
                                    : gt("Keep it out of this project's $ menu and turns.")
                              }
                              selected={!skillMixed && skillReference?.override === enabled}
                              separated={index > 0}
                              disabled={!canWriteSettings || pendingWrites > 0}
                              onPress={() =>
                                writeEach(
                                  planMobileBuiltInSkillProjectPatch(targets, skill.name, enabled),
                                )
                              }
                            />
                          ))
                        ) : (
                          <SettingsSwitchRow
                            icon="hammer"
                            label={skill.title}
                            subtitle={skill.subtitle}
                            value={skillMixed ? null : (skillReference?.enabled ?? null)}
                            disabled={!canWriteSettings || pendingWrites > 0}
                            onValueChange={(enabled) =>
                              writeEach(planMobileBuiltInSkillToggle(targets, skill.name, enabled))
                            }
                          />
                        )}
                      </SettingsSection>
                    );
                  })}
                  <SettingsSection
                    title={gt("Response streaming")}
                    trailing={
                      pendingWrites === 0 && uniform("responseStreamingMode") === null ? (
                        <MixedValuesLabel projectSelected={projectSelected} />
                      ) : null
                    }
                  >
                    {streamingChoices.map((choice, index) => (
                      <SettingsChoiceRow
                        key={choice.mode}
                        label={choice.label}
                        description={choice.description}
                        selected={uniform("responseStreamingMode") === choice.mode}
                        separated={index > 0}
                        disabled={disabledFor("responseStreamingMode")}
                        onPress={() => write({ responseStreamingMode: choice.mode })}
                      />
                    ))}
                  </SettingsSection>
                  <SettingsSection title={gt("Preview browser")}>
                    <SettingsSwitchRow
                      icon="globe"
                      label={gt("Agent browser access")}
                      subtitle={gt("Allow agents to use the in-app preview browser.")}
                      value={uniform("enableAgentBrowserAccess")}
                      disabled={disabledFor("enableAgentBrowserAccess")}
                      onValueChange={(value) => write({ enableAgentBrowserAccess: value })}
                    />
                    <BlockedBrowserHostsSettings
                      hosts={
                        displayTargets.length === 1
                          ? (reference?.settings.blockedBrowserHosts ?? null)
                          : null
                      }
                      disabled={disabledFor("blockedBrowserHosts")}
                      unsupported={targets.some(
                        (target) =>
                          target.environment.serverConfig.environment.capabilities
                            .blockedBrowserHosts === false,
                      )}
                      onChange={(blockedBrowserHosts) => write({ blockedBrowserHosts })}
                    />
                  </SettingsSection>
                  <SettingsSection title={gt("Computer use")}>
                    <SettingsSwitchRow
                      icon="desktopcomputer"
                      label={gt("Computer use")}
                      subtitle={gt(
                        "Allow agents to see and use apps on the selected environments' computers. By default every app and foreground action is allowed without asking, including unattended work. A Mac also needs Accessibility and Screen Recording, granted at that Mac. A computer without a usable screen says why it cannot turn on.",
                      )}
                      value={uniform("enableCua")}
                      disabled={disabledFor("enableCua")}
                      onValueChange={(value) => write({ enableCua: value })}
                    />
                    <SettingsSwitchRow
                      icon="desktopcomputer"
                      label={gt("Strict input guards")}
                      subtitle={gt(
                        "On by default. Agents cannot paste into apps, and sending chat messages, clicks outside the window and table-cell edits are checked first. Off removes these input checks.",
                      )}
                      value={uniform("cuaStrictInputGuards")}
                      disabled={disabledFor("cuaStrictInputGuards")}
                      onValueChange={(value) => write({ cuaStrictInputGuards: value })}
                    />
                    <ComputerUseHistoryRetentionRow
                      value={uniform("computerUseKeepTypedText")}
                      disabled={disabledFor("computerUseKeepTypedText")}
                      onChange={(value) => write({ computerUseKeepTypedText: value })}
                    />
                    {!projectSelected ? (
                      <AllowedApps
                        targets={displayTargets}
                        disabled={disabledFor("cuaAllowedApps")}
                        onRemove={(environmentId, app) => {
                          if (
                            writeInFlight.current ||
                            !readEnvironmentScope(environmentId, AuthSettingsWriteScope)
                          )
                            return;
                          writeInFlight.current = true;
                          setPendingWrites((count) => count + 1);
                          void removeAllowedApp({ environmentId, input: { app } })
                            .then((result) => {
                              if (result._tag !== "Failure" || isAtomCommandInterrupted(result))
                                return;
                              const label =
                                displayTargets.find(
                                  (target) => target.environment.environmentId === environmentId,
                                )?.environment.label ?? environmentId;
                              Dialog.alert(
                                gt("Could not remove the app"),
                                `${label}: ${commandFailureText(result)}`,
                              );
                            })
                            .finally(() => {
                              writeInFlight.current = false;
                              setPendingWrites((count) => count - 1);
                            });
                        }}
                      />
                    ) : null}
                    <ComputerUseAdvancedRow advanced={computerUseAdvanced} />
                    {computerUseAdvanced.expanded ? (
                      <>
                        <SettingsSwitchRow
                          icon="desktopcomputer"
                          label={gt("Computer Use skill")}
                          subtitle={gt(
                            "Built in. Teaches agents to work one window at a time: look, act once, check the result, and hand sign-ins and other private steps to you. Off keeps the tools without the skill.",
                          )}
                          value={computerUseSkillOn}
                          disabled={disabledFor("disabledBuiltInSkills")}
                          onValueChange={(value) =>
                            writeEach(planMobileBuiltInSkillToggle(targets, "computer-use", value))
                          }
                        />
                        <SettingsSwitchRow
                          icon="desktopcomputer"
                          label={gt("Screen Code skill")}
                          subtitle={gt(
                            "Built in. Teaches agents to run bounded screen cells on attached browser or desktop targets. Off keeps the tools without this guide.",
                          )}
                          value={screenCodeSkillOn}
                          disabled={disabledFor("disabledBuiltInSkills")}
                          onValueChange={(value) =>
                            writeEach(planMobileBuiltInSkillToggle(targets, "screen-code", value))
                          }
                        />
                      </>
                    ) : null}
                  </SettingsSection>
                  {!projectSelected
                    ? selectedTargets.map((target) => (
                        <RemoteLiveAccessSection
                          key={target.environmentId}
                          environmentId={target.environmentId}
                          machine={target.label}
                        />
                      ))
                    : null}
                  <SettingsSection
                    title={gt("GOAT tools agents see")}
                    trailing={
                      pendingWrites === 0 && uniform("agentToolListing") === null ? (
                        <MixedValuesLabel projectSelected={projectSelected} />
                      ) : null
                    }
                  >
                    {toolListingChoices.map((choice, index) => (
                      <SettingsChoiceRow
                        key={choice.listing}
                        label={
                          choice.listing === DEFAULT_SERVER_SETTINGS.agentToolListing
                            ? gt("{label} (default)", { label: choice.label })
                            : choice.label
                        }
                        description={choice.description}
                        selected={uniform("agentToolListing") === choice.listing}
                        separated={index > 0}
                        disabled={disabledFor("agentToolListing")}
                        onPress={() => write({ agentToolListing: choice.listing })}
                      />
                    ))}
                  </SettingsSection>
                  <StandingInstructionsSettings
                    key={targets
                      .map((target) => `${target.environment.environmentId}:${target.projectId}`)
                      .join(",")}
                    instructions={uniform("standingInstructions")}
                    disabled={disabledFor("standingInstructions")}
                    onChange={write}
                  />
                </>
              ) : null}

              {props.page === "maintenance" ? (
                <>
                  {!projectSelected ? (
                    <DatabaseStorageNotice
                      targets={selectedTargets.filter(
                        (target) =>
                          target.serverConfig.environment.capabilities.databaseStorage === true,
                      )}
                    />
                  ) : null}
                  {!projectSelected ? (
                    <SettingsSection title={gt("Manage environments")}>
                      {selectedTargets.map((target) => (
                        <SettingsRow
                          key={target.environmentId}
                          icon="server.rack"
                          label={target.label}
                          value={gt("Server and provider updates")}
                          onPress={() =>
                            navigation.navigate("SettingsEnvironmentDetail", {
                              environmentId: target.environmentId,
                            })
                          }
                        />
                      ))}
                    </SettingsSection>
                  ) : null}
                  <SettingsSection title={gt("Power")}>
                    <SettingsSwitchRow
                      icon="bolt.circle"
                      label={gt("Keep awake while agents work")}
                      subtitle={
                        supportsKeepAwake
                          ? gt("Prevent idle sleep during active runs on the selected servers. Closing a laptop lid can still put it to sleep.")
                          : gt("One or more selected servers does not support this setting.")
                      }
                      disabled={disabledFor("keepAwakeWhileAgentsWork") || !supportsKeepAwake}
                      value={uniform("keepAwakeWhileAgentsWork")}
                      onValueChange={(value) => write({ keepAwakeWhileAgentsWork: value })}
                    />
                  </SettingsSection>
                  <SettingsSection title={gt("Updates")}>
                    <SettingsSwitchRow
                      icon="arrow.clockwise"
                      label={gt("Check provider updates")}
                      subtitle={
                        projectSelected
                          ? gt("Environment-wide setting. Select All projects to change it.")
                          : gt("Check installed provider CLIs for newer versions and fetch model catalog updates. When off, new models may not appear.")
                      }
                      value={uniform("enableProviderUpdateChecks")}
                      disabled={disabledFor("enableProviderUpdateChecks")}
                      onValueChange={(value) => write({ enableProviderUpdateChecks: value })}
                    />
                    <View className="border-t border-border-subtle">
                      <SettingsSwitchRow
                        icon="arrow.down.circle"
                        label={gt("Automatic server updates")}
                        subtitle={
                          projectSelected
                            ? gt("Environment-wide setting. Select All projects to change it.")
                            : supportsAutomaticServerUpdates
                              ? gt("When this server runs as a background service, install new releases from its channel while no threads are running. A failed update rolls back.")
                              : gt("Update this server to change this setting.")
                        }
                        value={uniform("automaticServerUpdates")}
                        disabled={
                          disabledFor("automaticServerUpdates") || !supportsAutomaticServerUpdates
                        }
                        onValueChange={(value) => write({ automaticServerUpdates: value })}
                      />
                    </View>
                    <View className="border-t border-border-subtle">
                      <SettingsSwitchRow
                        icon="arrow.uturn.forward"
                        label={gt("Continue after restart")}
                        subtitle={
                          supportsContinuation
                            ? gt("Resume interrupted threads after an update or restart.")
                            : gt("Update older servers to control restart continuation.")
                        }
                        value={uniform("continueThreadsAfterServerUpdate")}
                        disabled={
                          disabledFor("continueThreadsAfterServerUpdate") || !supportsContinuation
                        }
                        onValueChange={(value) =>
                          write({ continueThreadsAfterServerUpdate: value })
                        }
                      />
                    </View>
                  </SettingsSection>
                  <TelemetryConsentSection
                    consent={uniform("telemetryConsent")}
                    servers={targets.map((target) => target.environment.serverConfig)}
                    disabled={disabledFor("telemetryConsent")}
                    projectSelected={projectSelected}
                    write={write}
                  />
                </>
              ) : null}
            </>
          )}
        </ScrollView>
      </SettingsScreen>
    </>
  );
}

function MixedValuesLabel(props: { readonly projectSelected: boolean }) {
  const gt = useSafeGT();
  return (
    <Text
      accessibilityLabel={
        props.projectSelected
          ? gt("Selected project checkouts use different values")
          : gt("Selected environments use different values")
      }
      className="px-2 text-sm text-foreground-muted android:px-4"
    >
      {gt("Mixed")}
    </Text>
  );
}
