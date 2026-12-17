import {
  AuthFilesystemReadScope,
  AuthSettingsWriteScope,
  GOAT_PROJECT_FILE_NAME,
  type GoatProjectFile,
  type ProjectReadFileResult,
} from "@goat2/contracts";
import { LEGACY_PROJECT_FILE_NAME } from "@goat2/contracts/legacyT3Names";
import { goatProjectFileReadPath } from "@goat2/client-runtime/goat-project-file";
import type { EnvironmentProject } from "@goat2/client-runtime/state/shell";
import { parseGoatProjectFile } from "@goat2/shared/goatProjectFile";
import {
  projectScriptMenuLabel,
  projectScriptsInheritDefaults,
  resolveProjectScriptConfiguration,
  resolveProjectSetupScriptConfiguration,
} from "@goat2/shared/projectScripts";
import { useRef, useState } from "react";
import { View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import { useSafeGT } from "../../i18n/safeGT";
import { projectEnvironment } from "../../state/projects";
import { useEnvironmentQuery } from "../../state/query";
import { readEnvironmentScope, useEnvironmentScope } from "../../state/session";
import { SettingsActionRow } from "./components/SettingsActionRow";
import { SettingsDisclosure } from "./components/SettingsMotion";
import { SettingsSection } from "./components/SettingsSection";
import {
  MobileProjectTaskFolderSecretsCard,
  type MobileProjectSecretCheck,
  type MobileTaskFolderProject,
} from "./MobileProjectTaskFolderSecretsCard";
import type { SettingsTarget } from "./settings-environment-filter";
import {
  planMobileScopedSettingsClear,
  planMobileScopedSettingsPatch,
  resolveMobileSettingsTargets,
} from "./settings-scoped-server";
import { useSettingsWriter } from "./useSettingsWriter";

type ProjectFileStatus = "unread" | "unreadable" | "loading" | "missing" | "invalid" | "valid";

/**
 * Reads the checkout's goat.json the way the server's GoatProjectFileLoader does: a present
 * goat.json wins even when invalid, and t3.json is read only when goat.json is absent.
 */
function useGoatProjectFile(member: EnvironmentProject, enabled: boolean) {
  const canRead = useEnvironmentScope(member.environmentId, AuthFilesystemReadScope);
  const read = enabled && canRead && member.workspaceRoot !== "";
  const readFile = (relativePath: string) =>
    projectEnvironment.readFile({
      environmentId: member.environmentId,
      input: { cwd: member.workspaceRoot, relativePath, allowMissing: true },
    });
  const primary = useEnvironmentQuery(read ? readFile(GOAT_PROJECT_FILE_NAME) : null);
  const primaryData = primary.data as ProjectReadFileResult | null;
  // Older servers ignore allowMissing and report absence through the read error instead.
  const relativePath =
    primaryData?.exists === false
      ? LEGACY_PROJECT_FILE_NAME
      : goatProjectFileReadPath(primaryData, primary.cause, primary.isPending);
  const legacy = useEnvironmentQuery(
    read && relativePath !== GOAT_PROJECT_FILE_NAME ? readFile(relativePath) : null,
  );
  const query = relativePath === GOAT_PROJECT_FILE_NAME ? primary : legacy;
  const data = query.data as ProjectReadFileResult | null;
  const state = (status: ProjectFileStatus, file: GoatProjectFile | null = null) => ({
    status,
    file,
    relativePath,
  });
  if (!enabled) return state("unread");
  if (!read) return state("unreadable");
  if (data === null) {
    if (query.cause === null || query.isPending) return state("loading");
    return goatProjectFileReadPath(null, query.cause) === LEGACY_PROJECT_FILE_NAME
      ? state("missing")
      : state("unreadable");
  }
  if (data.exists === false) return state("missing");
  const file = data.truncated ? null : parseGoatProjectFile(data.contents);
  return file === null ? state("invalid") : state("valid", file);
}

export function ProjectActionsSettings(props: {
  readonly members: readonly EnvironmentProject[];
  readonly environments: readonly SettingsTarget[];
  readonly taskFolderProject?: MobileTaskFolderProject;
  readonly onCheckProjectSecrets?: (projectId: string) => Promise<readonly MobileProjectSecretCheck[]>;
}) {
  const gt = useSafeGT();
  return (
    <SettingsSection title={gt("Actions")}>
      {props.members.flatMap((member, index) => {
        const environment = props.environments.find(
          (entry) => entry.environmentId === member.environmentId,
        );
        return environment
          ? [
              <CheckoutActions
                key={`${member.environmentId}:${member.id}`}
                member={member}
                environment={environment}
                showCheckout={props.members.length > 1}
                divided={index > 0}
                {...(props.taskFolderProject ? { taskFolderProject: props.taskFolderProject } : {})}
                {...(props.onCheckProjectSecrets
                  ? { onCheckProjectSecrets: props.onCheckProjectSecrets }
                  : {})}
              />,
            ]
          : [];
      })}
    </SettingsSection>
  );
}

function CheckoutActions(props: {
  readonly member: EnvironmentProject;
  readonly environment: SettingsTarget;
  readonly showCheckout: boolean;
  readonly divided: boolean;
  readonly taskFolderProject?: MobileTaskFolderProject;
  readonly onCheckProjectSecrets?: (projectId: string) => Promise<readonly MobileProjectSecretCheck[]>;
}) {
  const gt = useSafeGT();
  const { member, environment } = props;
  const settings = environment.serverConfig.settings;
  const configuration = resolveProjectScriptConfiguration(settings, member);
  const file = useGoatProjectFile(member, configuration.source === "unconfigured");
  const effective = resolveProjectSetupScriptConfiguration(configuration, file.file);
  const optedOut =
    configuration.source === "project-override" && configuration.scripts.length === 0;
  const inherited = projectScriptsInheritDefaults(settings, member);
  const sourceLabel =
    effective.source === "project-file"
      ? gt("Repository setup from {path}", { path: file.relativePath })
      : inherited
        ? gt("Inherited from environment defaults")
        : gt("Project");
  const canTurnOff =
    !optedOut && effective.scripts.length > 0 && (effective.source === "project-file" || inherited);

  const canWrite = useEnvironmentScope(member.environmentId, AuthSettingsWriteScope);
  // Older servers drop the override record, so a write there would report success and vanish.
  const supportsOverrides =
    environment.serverConfig.environment.capabilities.projectSettingsOverrides === true;
  const refusal = !supportsOverrides
    ? gt("Update this environment's server to change project actions.")
    : !canWrite
      ? gt("This connection cannot change environment settings.")
      : null;
  const [saving, setSaving] = useState(false);
  const [expandedScripts, setExpandedScripts] = useState<ReadonlySet<string>>(() => new Set());
  const toggleScript = (id: string) => {
    setExpandedScripts((current) => {
      const next = new Set(current);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };
  const savingRef = useRef(false);
  const writeSettings = useSettingsWriter();
  const write = (change: "turn-off" | "inherit") => {
    if (
      savingRef.current ||
      !supportsOverrides ||
      !readEnvironmentScope(member.environmentId, AuthSettingsWriteScope)
    )
      return;
    const targets = resolveMobileSettingsTargets([environment], [member]);
    const writes =
      change === "turn-off"
        ? planMobileScopedSettingsPatch(targets, true, { defaultProjectScripts: [] })
        : planMobileScopedSettingsClear(targets, ["defaultProjectScripts"]);
    if (writes.length === 0) return;
    savingRef.current = true;
    setSaving(true);
    void writeSettings(targets, writes).finally(() => {
      savingRef.current = false;
      setSaving(false);
    });
  };

  const notice =
    configuration.source !== "unconfigured" || effective.scripts.length > 0
      ? null
      : file.status === "unread"
        ? null
        : file.status === "unreadable"
          ? gt("This connection cannot read this checkout's repository actions.")
          : file.status === "loading"
            ? gt("Loading repository actions…")
            : file.status === "missing"
              ? gt("No actions. This checkout has no goat.json or t3.json.")
              : file.status === "invalid"
                ? gt(
                    "{path} is invalid, so its actions are ignored. Check the JSON syntax and icon values.",
                    { path: file.relativePath },
                  )
                : gt("No actions. {path} declares no worktree setup action.", {
                    path: file.relativePath,
                  });

  return (
    <View className={props.divided ? "border-t border-border-subtle" : undefined}>
      {props.showCheckout ? (
        <View className="gap-0.5 px-4 pt-4">
          <Text className="font-goat-medium text-sm text-foreground">{environment.label}</Text>
          <Text className="text-xs text-foreground-muted" numberOfLines={2}>
            {member.workspaceRoot}
          </Text>
        </View>
      ) : null}
      {optedOut ? (
        <Text className="px-4 pt-4 text-sm leading-normal text-foreground-muted">
          {gt(
            "Actions are turned off for this project. Repository setup and inherited actions do not run here.",
          )}
        </Text>
      ) : effective.scripts.length === 0 ? (
        <Text className="px-4 pt-4 text-sm leading-normal text-foreground-muted">
          {notice ?? gt("No actions.")}
        </Text>
      ) : (
        effective.scripts.map((script, index) => (
          <SettingsDisclosure
            key={script.id}
            icon="terminal"
            label={projectScriptMenuLabel(script)}
            description={sourceLabel}
            expanded={expandedScripts.has(script.id)}
            separated={index > 0}
            onToggle={() => toggleScript(script.id)}
          >
            <View className="bg-subtle px-4 py-3">
              <Text className="font-mono text-xs text-foreground-muted" selectable>
                {script.command}
              </Text>
            </View>
          </SettingsDisclosure>
        ))
      )}
      <View className="pt-2">
        {optedOut ? (
          <SettingsActionRow
            label={gt("Use inherited actions")}
            description={
              refusal ??
              gt("Removes this project's empty action list so inherited actions run again.")
            }
            disabled={refusal !== null}
            loading={saving}
            onPress={() => write("inherit")}
          />
        ) : canTurnOff ? (
          <SettingsActionRow
            label={gt("Turn off actions for this project")}
            description={
              refusal ??
              gt(
                "Saves an empty action list for this project, so repository setup and inherited actions stop running here.",
              )
            }
            disabled={refusal !== null}
            loading={saving}
            onPress={() => write("turn-off")}
          />
        ) : null}
      </View>
      {props.taskFolderProject ? (
        <View className="px-4 pt-3">
          <MobileProjectTaskFolderSecretsCard
            project={props.taskFolderProject}
            {...(props.onCheckProjectSecrets
              ? { onCheckSecrets: props.onCheckProjectSecrets }
              : {})}
          />
        </View>
      ) : null}
    </View>
  );
}
