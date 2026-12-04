import { useGT, useLocale } from "gt-react";
import {
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
  type AtomCommandResult,
} from "@goat/client-runtime/state/runtime";
import type { EnvironmentId, ProviderInstanceId } from "@goat/contracts";
import { useRef, useState } from "react";

import { useEnvironmentQuery } from "../../state/query";
import { serverEnvironment } from "../../state/server";
import { useAtomCommand } from "../../state/use-atom-command";
import { Button } from "../ui/button";
import { SettingsRow } from "./settingsLayout";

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
  const gt = useGT();
  const locale = useLocale();
  const target = { environmentId, input: { instanceId } };
  const query = useEnvironmentQuery(serverEnvironment.providerInstallState(target));
  const commandOptions = { reportFailure: false, reportDefect: false };
  const startInstall = useAtomCommand(serverEnvironment.startProviderInstall, commandOptions);
  const cancelInstall = useAtomCommand(serverEnvironment.cancelProviderInstall, commandOptions);
  const [pending, setPending] = useState(false);
  const pendingRef = useRef(false);
  const [error, setError] = useState<"failed" | { detail: string } | null>(null);
  const installation = query.data;
  const active =
    installation?.phase === "downloading" ||
    installation?.phase === "extracting" ||
    installation?.phase === "verifying";
  const megabytes = (bytes: number) =>
    (bytes / 1_000_000).toLocaleString(locale, {
      minimumFractionDigits: 1,
      maximumFractionDigits: 1,
    });
  const installedVersion = installation?.installedVersion ?? null;
  const status =
    pending && !active
      ? gt("Starting installation.")
      : installation === null
        ? query.error !== null && !query.isPending
          ? gt("Could not check installation status.")
          : gt("Checking installation status.")
        : installation.phase === "downloading"
          ? installation.totalBytes === null
            ? gt("Downloading {downloaded} MB.", {
                downloaded: megabytes(installation.downloadedBytes),
              })
            : gt("Downloading {downloaded} MB of {total} MB.", {
                downloaded: megabytes(installation.downloadedBytes),
                total: megabytes(installation.totalBytes),
              })
          : installation?.phase === "extracting"
            ? (installation.message ?? gt("Extracting {label}.", { label }))
            : installation?.phase === "verifying"
              ? (installation.message ?? gt("Checking the download."))
              : installation?.phase === "succeeded"
                ? gt("Installed. Checking the provider…")
                : installation?.phase === "failed"
                  ? (installation.message ?? gt("Installation failed."))
                  : installedVersion
                    ? installation.version && installation.version !== installedVersion
                      ? gt("Installed · v{installedVersion}. {version} is available.", {
                          installedVersion,
                          version: installation.version,
                        })
                      : gt("Installed · v{installedVersion}.", { installedVersion })
                    : installation?.totalBytes
                      ? gt("Not installed. {size} MB download.", {
                          size: Math.ceil(installation.totalBytes / 1_000_000),
                        })
                      : gt("{label} isn't installed on this environment.", { label });

  async function run(command: () => Promise<AtomCommandResult<unknown, unknown>>) {
    if (pendingRef.current) return;
    pendingRef.current = true;
    setPending(true);
    setError(null);
    try {
      const result = await command();
      if (result._tag === "Failure" && !isAtomCommandInterrupted(result)) {
        const failure = squashAtomCommandFailure(result);
        setError(failure instanceof Error ? { detail: failure.message } : "failed");
      }
    } catch {
      setError("failed");
    }
    pendingRef.current = false;
    setPending(false);
  }

  return (
    <SettingsRow
      title={gt("Install")}
      description={<span role="status">{status}</span>}
      status={
        error || query.error ? (
          <div className="flex flex-wrap items-center gap-2">
            <p role="alert" className="text-destructive [overflow-wrap:anywhere]">
              {error === "failed"
                ? gt("Installation failed. Try again.")
                : (error?.detail ?? query.error)}
            </p>
            {query.error !== null ? (
              <Button
                size="sm"
                variant="ghost-muted"
                disabled={query.isPending}
                onClick={query.refresh}
              >
                {gt("Retry status check")}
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
            {gt("Cancel")}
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
                ? gt("Update {label}", { label })
                : gt("Reinstall {label}", { label })
              : installation?.phase === "failed" || installation?.phase === "cancelled"
                ? gt("Retry install")
                : gt("Install {label}", { label })}
          </Button>
        )
      }
    >
      {installation?.phase === "downloading" &&
      installation.totalBytes !== null &&
      installation.totalBytes > 0 ? (
        <progress
          aria-label={gt("{label} download", { label })}
          // Preflight makes the native widget author-styled, so forced colors need a system fill.
          className="block h-1 w-full appearance-none overflow-hidden rounded-full bg-muted forced-colors:border [&::-moz-progress-bar]:rounded-full [&::-moz-progress-bar]:bg-primary forced-colors:[&::-moz-progress-bar]:bg-[Highlight] [&::-webkit-progress-bar]:rounded-full [&::-webkit-progress-bar]:bg-muted [&::-webkit-progress-value]:rounded-full [&::-webkit-progress-value]:bg-primary forced-colors:[&::-webkit-progress-value]:bg-[Highlight]"
          value={installation.downloadedBytes}
          max={installation.totalBytes}
        />
      ) : null}
    </SettingsRow>
  );
}
