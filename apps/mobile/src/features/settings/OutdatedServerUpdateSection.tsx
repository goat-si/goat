import { useAtomValue } from "@effect/atom-react";
import { settlePromise, squashAtomCommandFailure } from "@goat2/client-runtime/state/runtime";
import type { EnvironmentId } from "@goat2/contracts";
import { AsyncResult } from "effect/reactivity";
import { useEffect, useRef, useState } from "react";
import { View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import * as Dialog from "../../components/ui/Dialog";
import { useSafeGT } from "../../i18n/safeGT";
import {
  describeOutdatedServer,
  serverEnvironment,
  updateOutdatedServer,
} from "../../state/server";
import { useAtomCommand } from "../../state/use-atom-command";
import { SettingsActionRow } from "./components/SettingsActionRow";
import { SettingsSection } from "./components/SettingsSection";
import { formatSettingsError } from "./components/settingsErrorCopy";
import { SERVER_UPDATE_UNKNOWN_MESSAGE } from "./environmentUpdateCheck";

export function OutdatedServerUpdateSection({
  environmentId,
  label,
}: {
  readonly environmentId: EnvironmentId;
  readonly label: string;
}) {
  const gt = useSafeGT();
  const describe = useAtomCommand(describeOutdatedServer, { reportFailure: false });
  const update = useAtomCommand(updateOutdatedServer, { reportFailure: false });
  const state = useAtomValue(serverEnvironment.updateStateAtom(environmentId));
  const [release, setRelease] = useState<{
    fromVersion: string;
    targetVersion: string | null;
  } | null>(null);
  const [checking, setChecking] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const controller = useRef<AbortController | null>(null);
  useEffect(() => () => controller.current?.abort(), []);
  const busy = checking || state.status === "running";

  async function check() {
    if (busy || controller.current !== null) return;
    const request = new AbortController();
    controller.current = request;
    setChecking(true);
    setError(null);
    const result = await settlePromise(async () => {
      const description = await describe(environmentId);
      if (AsyncResult.isFailure(description)) throw squashAtomCommandFailure(description);
      // A host this app cannot connect to has no authenticated way to say which release it needs, and public
      // release pages are not a trusted source (#4771): it is updated on the machine itself.
      throw new Error(SERVER_UPDATE_UNKNOWN_MESSAGE);
    });
    controller.current = null;
    if (request.signal.aborted) return;
    setChecking(false);
    if (AsyncResult.isFailure(result)) {
      const failure = squashAtomCommandFailure(result);
      const rawMessage = failure instanceof Error ? failure.message : "";
      setError(
        rawMessage === SERVER_UPDATE_UNKNOWN_MESSAGE
          ? gt("This machine cannot tell the app about its updates. Update GOAT on that machine.")
          : formatSettingsError(failure, gt("Could not check for updates.")),
      );
    }
  }

  function requestUpdate() {
    const targetVersion = release?.targetVersion;
    if (busy || !release || !targetVersion) return;
    Dialog.alert(
      gt("Update {label}?", { label }),
      gt(
        "Install GOAT {version}. GOAT restarts on that machine and reconnects. Running threads may be interrupted.",
        { version: targetVersion },
      ),
      [
        { text: gt("Cancel"), style: "cancel" },
        {
          text: gt("Update"),
          onPress: () => {
            setError(null);
            void update({
              environmentId,
              input: { targetVersion },
              fromVersion: release.fromVersion,
            });
          },
        },
      ],
    );
  }

  return (
    <SettingsSection title={gt("GOAT")}>
      <View className="gap-1 p-4">
        <Text className="text-base text-foreground">
          {release
            ? gt("Version {version}", { version: release.fromVersion })
            : gt("Update required")}
        </Text>
        <Text className="text-sm text-foreground-muted">
          {state.status === "running"
            ? state.stage === "resuming"
              ? gt("Restarting and reconnecting…")
              : state.stage === "installing"
                ? gt("Installing update…")
                : gt("Downloading update…")
            : release
              ? release.targetVersion
                ? gt("Version {version} is available.", { version: release.targetVersion })
                : gt("No newer version is available yet.")
              : gt("This app needs a newer version of GOAT on this machine.")}
        </Text>
        {error || state.status === "failed" ? (
          <Text selectable accessibilityRole="alert" className="text-sm text-danger-foreground">
            {error ??
              (state.status === "failed"
                ? formatSettingsError(state.message, gt("Could not install update."))
                : null)}
          </Text>
        ) : null}
      </View>
      <SettingsActionRow
        icon="arrow.clockwise"
        label={gt("Check for updates")}
        disabled={busy}
        loading={checking}
        onPress={() => void check()}
      />
      {release?.targetVersion ? (
        <SettingsActionRow
          icon="arrow.up.circle"
          label={
            state.status === "failed"
              ? gt("Retry update")
              : gt("Update to {version}", { version: release.targetVersion })
          }
          disabled={busy}
          loading={state.status === "running"}
          onPress={requestUpdate}
        />
      ) : null}
    </SettingsSection>
  );
}
