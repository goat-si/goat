import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
  type AtomCommandResult,
} from "~/lib/atomCommands.ts";
import type { EnvironmentId, ProviderInstanceId } from "@goat2/contracts";
import { useRef, useState } from "react";

import { useEnvironmentQuery } from "../../state/query";
import { serverEnvironment } from "../../state/server";
import { useAtomCommand } from "../../state/use-atom-command";
import { Button } from "../ui/button";
import { SettingsRow } from "./settingsLayout";
import "../../i18n/groups/providerSetup.ts";
import { useWebLocale, useWebT, webT } from "../../i18n/index.ts";
import { HostErrorText } from "../../i18n/HostErrorText.tsx";

/** Installs a provider CLI that the environment can download itself (setup.canInstall). */
export function ProviderInstallRow({
  environmentId,
  instanceId,
  label,
  disabled = false,
}: {
  readonly environmentId: EnvironmentId;
  readonly instanceId: ProviderInstanceId;
  readonly label: string;
  readonly disabled?: boolean;
}) {
  const tr = useWebT();
  const locale = useWebLocale();
  const target = { environmentId, input: { instanceId } };
  const query = useEnvironmentQuery(serverEnvironment.providerInstallState(target));
  const commandOptions = { reportFailure: false, reportDefect: false };
  const startInstall = useAtomCommand(serverEnvironment.startProviderInstall, commandOptions);
  const cancelInstall = useAtomCommand(serverEnvironment.cancelProviderInstall, commandOptions);
  const [pending, setPending] = useState(false);
  const pendingRef = useRef(false);
  const [error, setError] = useState<string | null>(null);
  const installation = query.data;
  const active =
    installation?.phase === "downloading" ||
    installation?.phase === "extracting" ||
    installation?.phase === "verifying";
  const megabytes = (bytes: number) =>
    new Intl.NumberFormat(locale, { minimumFractionDigits: 1, useGrouping: false }).format(Number((bytes / 1_000_000).toFixed(1)));
  const installedVersion = installation?.installedVersion ?? null;
  const availableVersion =
    installedVersion && installation?.version && installation.version !== installedVersion ? installation.version : null;
  const status =
    pending && !active
      ? tr("providerSetup.startingInstall")
      : installation === null
        ? query.error !== null && !query.isPending
          ? tr("providerSetup.installStatusFailed")
          : tr("providerSetup.installStatusChecking")
        : installation.phase === "downloading"
          ? (installation.totalBytes === null
              ? tr("providerSetup.downloaded", { done: megabytes(installation.downloadedBytes) })
              : tr("providerSetup.downloadedOf", { done: megabytes(installation.downloadedBytes), total: megabytes(installation.totalBytes) }))
          : installation?.phase === "extracting"
            ? (installation.message ?? tr("providerSetup.extracting", { provider: label }))
            : installation?.phase === "verifying"
              ? (installation.message ?? tr("providerSetup.checkingDownload"))
              : installation?.phase === "succeeded"
                ? tr("providerSetup.installedChecking")
                : installation?.phase === "failed"
                  ? (installation.message ?? tr("providerSetup.installFailed"))
                  : installedVersion
                    ? (availableVersion === null
                        ? tr("providerSetup.installedVersion", { version: installedVersion })
                        : tr("providerSetup.installedVersionUpdate", { version: installedVersion, latest: availableVersion }))
                    : installation?.totalBytes
                      ? tr("providerSetup.notInstalledSize", { size: Math.ceil(installation.totalBytes / 1_000_000) })
                      : tr("providerSetup.notInstalledHere", { provider: label });

  async function run(command: () => Promise<AtomCommandResult<unknown, unknown>>) {
    if (pendingRef.current) return;
    pendingRef.current = true;
    setPending(true);
    setError(null);
    try {
      const result = await command();
      if (result._tag === "Failure" && !isAtomCommandInterrupted(result)) {
        const failure = squashAtomCommandFailure(result);
        setError(failure instanceof Error ? failure.message : webT("providerSetup.installFailedRetry"));
      }
    } catch {
      setError(webT("providerSetup.installFailedRetry"));
    }
    pendingRef.current = false;
    setPending(false);
  }

  return (
    <SettingsRow
      title={tr("providers.action.install")}
      description={<span role="status">{status}</span>}
      status={
        error || query.error ? (
          <div className="flex flex-wrap items-center gap-2">
            <p role="alert" className="text-destructive [overflow-wrap:anywhere]">
              <HostErrorText message={error ?? query.error ?? ""} />
            </p>
            {query.error !== null ? (
              <Button
                size="sm"
                variant="ghost-muted"
                disabled={query.isPending}
                onClick={query.refresh}
              >
                {tr("providerSetup.retryStatus")}
              </Button>
            ) : null}
          </div>
        ) : undefined
      }
      control={
        active && installation.operationId ? (
          <Button
            size="sm"
            variant="ghost-muted"
            disabled={pending}
            onClick={() => {
              const operationId = installation.operationId;
              if (operationId)
                void run(() =>
                  cancelInstall({ environmentId, input: { instanceId, operationId } }),
                );
            }}
          >
            {tr("thread.cancel")}
          </Button>
        ) : (
          <Button
            size="sm"
            variant="outline"
            disabled={disabled || pending || active}
            onClick={() => void run(() => startInstall(target))}
          >
            {installedVersion
              ? installation?.version && installation.version !== installedVersion
                ? tr("providerSetup.updateProvider", { provider: label })
                : tr("providerSetup.reinstallProvider", { provider: label })
              : installation?.phase === "failed" || installation?.phase === "cancelled"
                ? tr("providerSetup.retryInstall")
                : tr("providerSetup.installProvider", { provider: label })}
          </Button>
        )
      }
    >
      {installation?.phase === "downloading" &&
      installation.totalBytes !== null &&
      installation.totalBytes > 0 ? (
        <progress
          aria-label={tr("providerSetup.downloadAria", { provider: label })}
          // Preflight makes the native widget author-styled, so forced colors need a system fill.
          className="block h-1 w-full appearance-none overflow-hidden rounded-full bg-muted forced-colors:border [&::-moz-progress-bar]:rounded-full [&::-moz-progress-bar]:bg-primary forced-colors:[&::-moz-progress-bar]:bg-[Highlight] [&::-webkit-progress-bar]:rounded-full [&::-webkit-progress-bar]:bg-muted [&::-webkit-progress-value]:rounded-full [&::-webkit-progress-value]:bg-primary forced-colors:[&::-webkit-progress-value]:bg-[Highlight]"
          value={installation.downloadedBytes}
          max={installation.totalBytes}
        />
      ) : null}
    </SettingsRow>
  );
}
