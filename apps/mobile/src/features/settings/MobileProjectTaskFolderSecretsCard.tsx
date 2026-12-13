// Mobile Task Folder & Secrets Settings card (P15-PR5).
// Uses Uniwind semantic tokens only (neutral ink primaries, 44pt touch targets, zero raw colors).
import { useState } from "react";
import { Pressable, Text, View } from "react-native";

import { useSafeGT } from "../../i18n/safeGT";

export interface MobileTaskFolderMember {
  readonly id: string;
  readonly path: string;
  readonly primary?: boolean;
}

export interface MobileTaskFolderProject {
  readonly id: string;
  readonly memberRoots?: readonly MobileTaskFolderMember[];
}

export interface MobileProjectSecretCheck {
  readonly key: string;
  readonly source: string;
  readonly status: string;
  readonly reason?: string | null;
}

export function MobileProjectTaskFolderSecretsCard(props: {
  readonly project: MobileTaskFolderProject;
  readonly onCheckSecrets?: (projectId: string) => Promise<readonly MobileProjectSecretCheck[]>;
}) {
  const gt = useSafeGT();
  const [checking, setChecking] = useState(false);
  const [checks, setChecks] = useState<readonly MobileProjectSecretCheck[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const members = props.project.memberRoots ?? [];

  // Promise chain instead of try/finally: the React Compiler cannot lower a finally clause yet.
  const handleCheck = () => {
    const check = props.onCheckSecrets;
    if (!check) return;
    setChecking(true);
    setError(null);
    return Promise.resolve()
      .then(() => check(props.project.id))
      .then(
        (result) => setChecks(result),
        (err: unknown) =>
          setError(err instanceof Error && err.message ? err.message : gt("Could not check project secrets.")),
      )
      .then(() => setChecking(false));
  };

  return (
    <View
      testID={"mobile-project-task-folder-" + props.project.id}
      className="gap-3 rounded-2xl border border-border bg-card px-4 py-4"
    >
      <View className="gap-0.5">
        <Text className="text-base font-semibold text-foreground">
          {gt("Task Folder & Secrets")}
        </Text>
        <Text className="text-xs text-foreground-muted">
          {gt("{count} attached folders", { count: members.length })}
        </Text>
      </View>

      {members.map((member) => (
        <View
          key={member.id}
          testID={"mobile-task-folder-member-" + member.id}
          className="rounded-xl border border-border bg-grouped-card px-3 py-2"
        >
          <Text className="text-xs font-medium text-foreground">{member.path}</Text>
        </View>
      ))}

      {props.onCheckSecrets ? (
        <View className="flex-row">
          <Pressable
            accessibilityRole="button"
            disabled={checking}
            testID={"mobile-project-secrets-check-" + props.project.id}
            onPress={() => void handleCheck()}
            className="min-h-11 items-center justify-center rounded-full bg-foreground px-4 py-2"
          >
            <Text className="text-sm font-medium text-screen">
              {checking ? gt("Checking...") : gt("Check secrets")}
            </Text>
          </Pressable>
        </View>
      ) : null}

      {error ? (
        <Text accessibilityRole="alert" className="text-xs text-danger-foreground">
          {error}
        </Text>
      ) : null}

      {checks !== null ? (
        checks.length === 0 ? (
          <Text className="text-xs text-foreground-muted">
            {gt("No secret bindings configured for this project.")}
          </Text>
        ) : (
          <View className="gap-1.5">
            {checks.map((item) => {
              const ok = item.status === "ok" || item.status === "ready";
              return (
                <View
                  key={item.key}
                  testID={"mobile-secret-check-" + item.key}
                  className="flex-row items-center justify-between gap-2 rounded-xl bg-grouped-card px-3 py-2"
                >
                  <Text className="text-xs font-medium text-foreground">{item.key}</Text>
                  <Text
                    className={
                      ok
                        ? "text-xs font-medium text-status-online"
                        : "text-xs font-medium text-danger-foreground"
                    }
                  >
                    {ok ? gt("Ready") : gt("Unavailable")}
                  </Text>
                </View>
              );
            })}
          </View>
        )
      ) : null}
    </View>
  );
}
