// The requests of a window about the releases of apps on GitHub.
import {
  callAppsRpc, githubRepoUrl, invalidRepoUrl, previewDetails, readApp, requestChange, type AppsApiResult, type AppsHttpTransport,
  type LocalImportPreview,
} from "./appsApi.ts";
import type { GoatAppRelease, InstalledGoatApp } from "./types.ts";

const STATES = ["current", "available", "digest_changed_warning", "skipped_custom_pin", "skipped_remix", "unknown"] as const;

export interface AppUpdateCheck {
  readonly appId: string;
  readonly state: typeof STATES[number];
  /** The file that is offered, or the one that took the place of the installed one. */
  readonly release?: GoatAppRelease | undefined;
  /** Why the host cannot tell. */
  readonly error?: string | undefined;
}

export interface ReleasePreview extends Omit<LocalImportPreview, "path" | "isNew">, GoatAppRelease {
  readonly repoUrl: string;
}

function readRelease(from: unknown, tagField: "tag" | "releaseTag"): GoatAppRelease | undefined {
  if (!from || typeof from !== "object") return undefined;
  const { assetName, assetSha256, commitSha, publishedAt, [tagField]: tag } = from as Record<string, unknown>;
  if (typeof tag !== "string" || typeof assetName !== "string" || typeof assetSha256 !== "string" || !/^[0-9a-f]{64}$/.test(assetSha256)) return undefined;
  return {
    tag, assetName, assetSha256,
    ...(typeof commitSha === "string" && { commitSha }), ...(typeof publishedAt === "string" && { publishedAt }),
  };
}

function readCheck(from: unknown): AppUpdateCheck[] {
  const { appId, state, release, error } = (from ?? {}) as Record<string, unknown>;
  const known = STATES.find((each) => each === state);
  if (typeof appId !== "string" || !known) return [];
  const file = readRelease(release, "tag");
  // Nothing is offered, and nobody is warned, without the file that it is about.
  if (!file && (known === "available" || known === "digest_changed_warning")) return [];
  return [{ appId, state: known, ...(file && { release: file }), ...(typeof error === "string" && { error }) }];
}

export function checkAppUpdates(input: { readonly appIds?: readonly string[] | undefined; readonly force: boolean }, transport?: AppsHttpTransport | null) {
  const body = { force: input.force, ...(input.appIds && { appIds: input.appIds }) };
  return callAppsRpc("check_updates", body, ({ checkedAtMs, updates }) =>
    typeof checkedAtMs === "number" && Array.isArray(updates) ? { checkedAtMs, updates: updates.flatMap(readCheck) } : undefined,
    { transport });
}

/** Without a tag: the latest stable release. */
export async function previewReleaseApp(
  input: { readonly repoUrl: string; readonly tag?: string | undefined; readonly assetName?: string | undefined },
  options?: Parameters<typeof callAppsRpc>[3],
): Promise<AppsApiResult<ReleasePreview>> {
  const repoUrl = githubRepoUrl(input.repoUrl);
  if (!repoUrl) return invalidRepoUrl;
  const tag = input.tag?.trim(), { assetName } = input;
  return callAppsRpc("preview_release", { repoUrl, ...(tag && { tag }), ...(assetName && { assetName }) }, (json) => {
    const preview = previewDetails(json);
    const release = preview && readRelease(preview.candidate, "releaseTag");
    if (!release || !preview.details.bundleId || (tag && release.tag !== tag) || (assetName && release.assetName !== assetName)) return undefined;
    return { ...preview.details, ...release, repoUrl, bundleId: preview.details.bundleId };
  }, options);
}

/** The file as the person was shown it. The host takes no other one. */
const shown = ({ tag, assetName, assetSha256, bundleId }: GoatAppRelease & { readonly bundleId: string }) => ({ tag, assetName, assetSha256, bundleId });

export function installReleaseApp(input: GoatAppRelease & { readonly repoUrl: string; readonly bundleId: string }, transport?: AppsHttpTransport | null): Promise<AppsApiResult<InstalledGoatApp>> {
  return callAppsRpc("install_release", { repoUrl: input.repoUrl, ...shown(input) }, json => readApp(json), { transport });
}

/** Takes the previewed release, also an older one when the preview said so. */
export function updateReleaseApp(appId: string, preview: ReleasePreview, transport?: AppsHttpTransport | null): Promise<AppsApiResult<InstalledGoatApp>> {
  const { updateDiff: diff } = preview;
  const body = { appId, ...shown(preview), ...(diff?.id && { updateDiffId: diff.id }), ...(diff?.isDowngrade && { allowDowngrade: true }) };
  return requestChange("update_release", body, json => readApp(json, appId), transport);
}
