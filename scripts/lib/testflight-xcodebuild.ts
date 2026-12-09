/** How scripts/mobile-testflight.ts authenticates xcodebuild archive and export. */
import { resolveAscCredentials } from "./asc-testflight.ts";

/** The xcodebuild flags that authenticate with an App Store Connect API key, if one is configured. */
export function apiKeyArgs(
  environment: NodeJS.ProcessEnv,
  options?: { readonly homeDir?: string },
): ReadonlyArray<string> | null {
  const credentials = resolveAscCredentials(environment, options);
  if (credentials === null) return null;
  return [
    "-authenticationKeyPath",
    credentials.keyPath,
    "-authenticationKeyID",
    credentials.keyId,
    "-authenticationKeyIssuerID",
    credentials.issuerId,
  ];
}

/**
 * The App Store Connect API key flags for xcodebuild archive and export, or null to sign with the
 * Apple account signed in to Xcode. The key is opt-in (--xcodebuild-api-key or
 * GOAT2_XCODEBUILD_USE_ASC_API_KEY=1) because it overrides that account, and an App Manager key
 * cannot cloud sign the export. Having a key for TestFlight distribution alone does not opt in.
 */
export function xcodebuildAuthArgs(
  options: { readonly xcodebuildApiKey: boolean },
  environment: NodeJS.ProcessEnv,
  resolveOptions?: { readonly homeDir?: string },
): ReadonlyArray<string> | null {
  const raw = environment.GOAT2_XCODEBUILD_USE_ASC_API_KEY?.trim() ?? "";
  if (raw !== "" && raw !== "0" && raw !== "1") {
    throw new Error(`GOAT2_XCODEBUILD_USE_ASC_API_KEY must be 1 or 0 (got "${raw}").`);
  }
  if (!options.xcodebuildApiKey && raw !== "1") return null;
  const args = apiKeyArgs(environment, resolveOptions);
  if (args === null) {
    throw new Error(
      "--xcodebuild-api-key (or GOAT2_XCODEBUILD_USE_ASC_API_KEY=1) requires ASC_KEY_PATH, ASC_KEY_ID, and ASC_ISSUER_ID in env, .env.local, or ~/.appstoreconnect/goat2.env.",
    );
  }
  return args;
}

/** The xcodebuild archive signing arguments; authArgs is null to use Xcode's signed-in account. */
export function archiveSigningArgs(input: {
  readonly teamId: string;
  readonly buildNumber: string;
  readonly authArgs: ReadonlyArray<string> | null;
}): ReadonlyArray<string> {
  return [
    "-allowProvisioningUpdates",
    // Automatic signing archives with a development profile first, and Apple creates one only for
    // a team with a registered iPhone. This registers an iPhone connected to the Mac.
    "-allowProvisioningDeviceRegistration",
    ...(input.authArgs ?? []),
    `DEVELOPMENT_TEAM=${input.teamId}`,
    "CODE_SIGN_STYLE=Automatic",
    `CURRENT_PROJECT_VERSION=${input.buildNumber}`,
  ];
}

/** The xcodebuild -exportArchive arguments; authArgs is null to use Xcode's signed-in account. */
export function exportArchiveArgs(input: {
  readonly archivePath: string;
  readonly exportOptionsPlistPath: string;
  readonly exportPath: string;
  readonly authArgs: ReadonlyArray<string> | null;
}): ReadonlyArray<string> {
  return [
    "-exportArchive",
    "-archivePath",
    input.archivePath,
    "-exportOptionsPlist",
    input.exportOptionsPlistPath,
    "-exportPath",
    input.exportPath,
    "-allowProvisioningUpdates",
    ...(input.authArgs ?? []),
  ];
}

const REDACTED_XCODE_FLAGS = new Set([
  "-authenticationKeyPath",
  "-authenticationKeyID",
  "-authenticationKeyIssuerID",
]);

/** Formats a subprocess command line for logging while redacting App Store Connect key flags. */
export function formatLoggedCommand(command: string, args: ReadonlyArray<string>): string {
  const displayArgs: Array<string> = [];
  for (let index = 0; index < args.length; index += 1) {
    const arg = args[index] ?? "";
    displayArgs.push(arg);
    if (REDACTED_XCODE_FLAGS.has(arg) && index + 1 < args.length) {
      displayArgs.push("[REDACTED]");
      index += 1;
    }
  }
  return `${command} ${displayArgs.join(" ")}`;
}
