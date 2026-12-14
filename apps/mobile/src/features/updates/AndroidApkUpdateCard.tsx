import { useSyncExternalStore } from "react";
import { Pressable, View } from "react-native";

import { SymbolView, type AppSymbolName } from "../../components/ui/AppSymbol";
import { AppText } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import { Progress } from "../../components/ui/Progress";
import { useSafeGT, type SafeGTFn } from "../../i18n/I18nProvider";
import { cn } from "../../lib/cn";
import {
  androidApkUpdater,
  useAndroidApkUpdate,
  type AndroidApkUpdateError,
  type AndroidApkUpdateState,
  type AndroidApkUpdaterController,
} from "./androidApkUpdater";

function formatMegabytes(bytes: number): string | null {
  if (!Number.isFinite(bytes) || bytes <= 0) return null;
  const mb = bytes / (1024 * 1024);
  return `${mb >= 10 ? Math.round(mb) : mb.toFixed(1)} MB`;
}

function describeUpdateError(gt: SafeGTFn, error: AndroidApkUpdateError | null): string {
  switch (error?.code) {
    case "sha256-mismatch":
      return gt("SHA-256 verification failed. The corrupted file was deleted.");
    case "signature-mismatch":
    case "package-mismatch":
    case "version-downgrade":
      return gt("Package signature did not match this app. The file was deleted.");
    case "offline":
      return gt("You are offline. Connect to the internet and try again.");
    case "rate-limited":
      return gt("Update server is busy. Please try again in a few minutes.");
    default:
      return gt("Could not complete the update. Please try again.");
  }
}

function formatVersionSummary(gt: SafeGTFn, state: AndroidApkUpdateState): string | null {
  const latest = state.availableRelease?.versionName;
  if (!latest) return null;
  const current = state.installedVersionName.trim();
  const versionLine =
    current.length > 0 && current !== latest
      ? gt("Version {current} to {latest}", { current, latest })
      : gt("Version {latest}", { latest });
  const sizeLabel = formatMegabytes(state.availableRelease.asset.apkSizeBytes);
  return sizeLabel ? `${versionLine} · ${sizeLabel}` : versionLine;
}

function bannerHeading(gt: SafeGTFn, state: AndroidApkUpdateState): {
  readonly icon: AppSymbolName;
  readonly title: string;
  readonly isError: boolean;
} {
  switch (state.status) {
    case "downloading":
      return { icon: "arrow.down.circle", title: gt("Downloading update"), isError: false };
    case "verifying":
      return { icon: "checkmark.shield", title: gt("Verifying update"), isError: false };
    case "permission-required":
      return { icon: "gearshape", title: gt("Allow app installs"), isError: false };
    case "ready-to-install":
    case "installing":
      return { icon: "checkmark.shield", title: gt("Update ready to install"), isError: false };
    case "error":
      return { icon: "exclamationmark.triangle", title: gt("Update failed"), isError: true };
    default:
      return { icon: "arrow.down.circle", title: gt("Update available"), isError: false };
  }
}

export interface AndroidApkUpdateViewProps {
  readonly controller?: AndroidApkUpdaterController;
  readonly className?: string;
}

// A check may publish several snapshots without producing a notice. Return the same
// null snapshot throughout so hidden banners never commit those changes.
function bannerSnapshot(update: AndroidApkUpdateState): AndroidApkUpdateState | null {
  if (!update.enabled) return null;
  if (
    update.status === "unavailable" ||
    update.status === "idle" ||
    update.status === "checking" ||
    update.status === "up-to-date"
  ) {
    return null;
  }
  if (
    update.status === "available" &&
    update.availableRelease !== null &&
    update.dismissedTag === update.availableRelease.tagName
  ) {
    return null;
  }
  return update;
}

/**
 * Subtle, non-intrusive sideload APK update banner following GOAT 2's neutral layered card system.
 * Hidden automatically on iOS, Google Play AAB builds, and whenever no action is needed.
 */
export function AndroidApkUpdateBanner(props: AndroidApkUpdateViewProps) {
  const gt = useSafeGT();
  const controller = props.controller ?? androidApkUpdater;
  const getSnapshot = () => bannerSnapshot(controller.getSnapshot());
  const update = useSyncExternalStore(controller.subscribe, getSnapshot, getSnapshot);
  if (update === null) return null;

  const { icon, title, isError } = bannerHeading(gt, update);
  const versionSummary = formatVersionSummary(gt, update);
  const isDownloading = update.status === "downloading";
  const isVerifying = update.status === "verifying";
  const isBusy = isDownloading || isVerifying || update.status === "installing";
  const percent =
    update.downloadProgress !== null ? Math.round(update.downloadProgress * 100) : null;

  const detailText = isError
    ? describeUpdateError(gt, update.error)
    : update.status === "permission-required"
      ? gt("Enable install from this source in Android settings, then return here to install.")
      : isVerifying
        ? gt("Checking SHA-256 checksum…")
        : isDownloading && percent !== null
          ? gt("{percent}% downloaded", { percent })
          : update.status === "ready-to-install" || update.status === "installing"
            ? gt("Verified with SHA-256")
            : versionSummary;

  return (
    <View
      accessibilityRole="summary"
      className={cn(
        "rounded-2xl border px-4 py-3.5",
        isError ? "border-danger-border bg-danger" : "border-border bg-card",
        props.className,
      )}
    >
      <View className="flex-row items-start gap-3">
        <View className="pt-0.5">
          <SymbolView
            name={icon}
            size={18}
            tintColorClassName={isError ? "accent-danger-foreground" : "accent-icon"}
          />
        </View>
        <View className="min-w-0 flex-1 gap-1">
          <AppText
            textRole="body"
            className={cn(
              "font-goat-semibold",
              isError ? "text-danger-foreground" : "text-foreground",
            )}
          >
            {title}
          </AppText>
          {detailText ? (
            <AppText
              textRole="footnote"
              className={cn(
                isError ? "text-danger-foreground" : "text-foreground-muted",
              )}
            >
              {detailText}
            </AppText>
          ) : null}
          {versionSummary && detailText !== versionSummary && !isError ? (
            <AppText textRole="caption" className="text-foreground-muted">
              {versionSummary}
            </AppText>
          ) : null}
        </View>
        {update.status === "available" ? (
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={gt("Dismiss update notice")}
            hitSlop={10}
            onPress={controller.dismissBanner}
            className="min-h-6 min-w-6 items-center justify-center active:opacity-60"
          >
            <SymbolView name="xmark" size={14} tintColorClassName="accent-icon-muted" />
          </Pressable>
        ) : null}
      </View>

      {isDownloading || isVerifying ? (
        <View className="mt-3 gap-2">
          <Progress
            label={gt("Download progress")}
            value={isDownloading && update.downloadProgress !== null ? update.downloadProgress : undefined}
          />
          <View className="flex-row justify-end">
            <Button
              label={gt("Cancel")}
              tone="secondary"
              compact
              onPress={controller.cancelDownload}
            />
          </View>
        </View>
      ) : null}

      {update.status === "available" ? (
        <View className="mt-3 flex-row items-center justify-end gap-2">
          <Button
            label={gt("Update")}
            tone="contrast"
            compact
            icon="arrow.down.circle"
            onPress={() => void controller.downloadAndInstall()}
          />
        </View>
      ) : null}

      {update.status === "permission-required" ? (
        <View className="mt-3 flex-row items-center justify-end gap-2">
          <Button
            label={gt("Open settings")}
            tone="contrast"
            compact
            icon="gearshape"
            onPress={() => void controller.openInstallPermissionSettings()}
          />
        </View>
      ) : null}

      {update.status === "ready-to-install" || update.status === "installing" ? (
        <View className="mt-3 flex-row items-center justify-end gap-2">
          <Button
            label={gt("Install")}
            tone="contrast"
            compact
            loading={isBusy}
            icon="checkmark.shield"
            onPress={() => void controller.installVerifiedDownload()}
          />
        </View>
      ) : null}

      {isError ? (
        <View className="mt-3 flex-row items-center justify-end gap-2">
          <Button
            label={gt("Try again")}
            tone="secondary"
            compact
            icon="arrow.clockwise"
            onPress={() => void controller.retry()}
          />
        </View>
      ) : null}
    </View>
  );
}

/**
 * Clean Settings row for manual checking, downloading, verifying, and installing Android Beta APKs.
 * Hidden automatically on iOS and on Google Play AAB builds where self-updating is compiled out.
 */
export function AndroidApkUpdateRow(props: AndroidApkUpdateViewProps) {
  const gt = useSafeGT();
  const update = useAndroidApkUpdate(props.controller ?? androidApkUpdater);

  if (!update.enabled || update.status === "unavailable") return null;

  const isDownloading = update.status === "downloading";
  const isVerifying = update.status === "verifying";
  const isChecking = update.status === "checking";
  const isInstalling = update.status === "installing";
  const isError = update.status === "error";
  const percent =
    update.downloadProgress !== null ? Math.round(update.downloadProgress * 100) : null;

  const subtitle = isError
    ? describeUpdateError(gt, update.error)
    : isChecking
      ? gt("Checking for updates…")
      : isVerifying
        ? gt("Checking SHA-256 checksum…")
        : isDownloading && percent !== null
          ? gt("{percent}% downloaded", { percent })
          : update.status === "permission-required"
            ? gt("Enable install from this source in Android settings, then return here to install.")
            : update.status === "ready-to-install" || isInstalling
              ? gt("Verified with SHA-256")
              : update.status === "up-to-date"
                ? gt("Up to date")
                : formatVersionSummary(gt, update) ?? gt("Check for Android APK updates");

  const icon: AppSymbolName = isError
    ? "exclamationmark.triangle"
    : update.status === "up-to-date"
      ? "checkmark.circle"
      : update.status === "ready-to-install" || isVerifying
        ? "checkmark.shield"
        : update.status === "permission-required"
          ? "gearshape"
          : "arrow.down.circle";

  return (
    <View
      className={cn(
        "gap-3 bg-grouped-card px-4 py-3.5",
        props.className,
      )}
    >
      <View className="flex-row items-center gap-3">
        <SymbolView
          name={icon}
          size={20}
          tintColorClassName={isError ? "accent-danger-foreground" : "accent-icon"}
        />
        <View className="min-w-0 flex-1 gap-0.5">
          <AppText textRole="body" className="font-goat-medium text-foreground">
            {gt("Android Beta update")}
          </AppText>
          <AppText
            textRole="footnote"
            className={isError ? "text-danger-foreground" : "text-foreground-muted"}
          >
            {subtitle}
          </AppText>
        </View>
        {isDownloading || isVerifying ? (
          <Button label={gt("Cancel")} tone="secondary" compact onPress={update.cancelDownload} />
        ) : update.status === "available" ? (
          <Button
            label={gt("Update")}
            tone="contrast"
            compact
            onPress={() => void update.downloadAndInstall()}
          />
        ) : update.status === "permission-required" ? (
          <Button
            label={gt("Open settings")}
            tone="contrast"
            compact
            onPress={() => void update.openInstallPermissionSettings()}
          />
        ) : update.status === "ready-to-install" || isInstalling ? (
          <Button
            label={gt("Install")}
            tone="contrast"
            compact
            loading={isInstalling}
            onPress={() => void update.installVerifiedDownload()}
          />
        ) : isError ? (
          <Button
            label={gt("Try again")}
            tone="secondary"
            compact
            onPress={() => void update.retry()}
          />
        ) : (
          <Button
            label={gt("Check")}
            tone="secondary"
            compact
            loading={isChecking}
            onPress={() => void update.checkForUpdate({ manual: true })}
          />
        )}
      </View>

      {isDownloading || isVerifying ? (
        <Progress
          label={gt("Download progress")}
          value={isDownloading && update.downloadProgress !== null ? update.downloadProgress : undefined}
        />
      ) : null}
    </View>
  );
}
