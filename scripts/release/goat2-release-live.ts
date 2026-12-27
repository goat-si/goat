/** Live GitHub and local-process ports for the release planner. */
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import * as NodeProcess from "node:process";

import { mapGitHubPromotedNightlyRelease, verifyPromotedNightly } from "./promoted-nightly.ts";
import {
  ReleaseGateError,
  type CiWorkflowJob,
  type CiWorkflowRun,
  type LocalGateSpec,
  type PublishedReleaseSummary,
  type ReleaseGatePorts,
} from "../goat2-release.ts";

/**
 * Node's spawnSync caps captured stdout/stderr at 1 MiB by default and fails with ENOBUFS past it. The slurped
 * goat2-releases list passed 2.39 MiB on 2026-12-18 and keeps growing, so every spawn here allows 64 MiB.
 */
const SPAWN_MAX_BUFFER_BYTES = 64 * 1024 * 1024;

function capturedSpawnOptions(cwd: string): NodeChildProcess.SpawnSyncOptionsWithStringEncoding {
  return { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], maxBuffer: SPAWN_MAX_BUFFER_BYTES };
}

function execChecked(command: string, args: readonly string[], cwd: string): string {
  const result = NodeChildProcess.spawnSync(command, args, capturedSpawnOptions(cwd));
  if (result.error) throw new ReleaseGateError(`Failed to run ${command}: ${result.error.message}`);
  if (result.status !== 0) {
    const stderr = (result.stderr ?? "").trim();
    throw new ReleaseGateError(`${command} ${args.join(" ")} exited with status ${result.status}${stderr ? `: ${stderr}` : ""}`);
  }
  return result.stdout ?? "";
}

function ghApiJson(endpoint: string, cwd: string, options: { allowNotFound?: boolean; paginate?: boolean } = {}): unknown {
  const args = options.paginate ? ["api", "--paginate", "--slurp", endpoint] : ["api", endpoint];
  const result = NodeChildProcess.spawnSync("gh", args, capturedSpawnOptions(cwd));
  if (result.error) throw new ReleaseGateError(`Failed to run gh api: ${result.error.message}`);
  if (result.status !== 0) {
    const stderr = (result.stderr ?? "").trim();
    if (options.allowNotFound && /\b404\b|Not Found/i.test(stderr)) return null;
    throw new ReleaseGateError(`gh api ${endpoint} failed (exit ${result.status})${stderr ? `: ${stderr}` : ""}`);
  }
  try {
    return JSON.parse(result.stdout ?? (options.paginate ? "[]" : "null")) as unknown;
  } catch {
    throw new ReleaseGateError(`Invalid JSON returned by gh api ${endpoint}.`);
  }
}

function ghApiPaginatedArray(endpoint: string, cwd: string): unknown[] {
  const parsed = ghApiJson(endpoint, cwd, { paginate: true });
  if (!Array.isArray(parsed)) throw new ReleaseGateError(`Expected array response from gh api ${endpoint}.`);
  return parsed.flatMap((page) => (Array.isArray(page) ? page : [page]));
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function createLiveReleaseGatePorts(input: {
  readonly repo: string;
  readonly releasesRepo: string;
  readonly cwd?: string;
  readonly trustedPublicKeyFile?: string;
  readonly trustedMldsa65PublicKeyFile?: string;
}): ReleaseGatePorts {
  const cwd = input.cwd ?? NodeProcess.cwd();
  const trustedPublicKeyFile = input.trustedPublicKeyFile ?? NodePath.join(cwd, "apps/desktop/resources/release-public-key.pem");
  let trustedPublicKeyPem: string | undefined = NodeProcess.env.GOAT2_RELEASE_PUBLIC_KEY?.trim() || undefined;
  const loadTrustedPublicKey = (): string => {
    trustedPublicKeyPem ??= NodeFS.readFileSync(trustedPublicKeyFile, "utf8");
    return trustedPublicKeyPem;
  };
  const trustedMldsa65PublicKeyFile = input.trustedMldsa65PublicKeyFile ?? NodePath.join(cwd, "crates/goat2-host-service/src/update/release-mldsa65-public-key.pem");
  let trustedMldsa65PublicKeyPem: string | undefined;
  const loadTrustedMldsa65PublicKey = (): string | undefined => {
    if (trustedMldsa65PublicKeyPem !== undefined) return trustedMldsa65PublicKeyPem;
    if (!NodeFS.existsSync(trustedMldsa65PublicKeyFile)) return undefined;
    trustedMldsa65PublicKeyPem = NodeFS.readFileSync(trustedMldsa65PublicKeyFile, "utf8");
    return trustedMldsa65PublicKeyPem;
  };
  return {
    resolveCommit: async (ref: string) => {
      if (!/^[0-9a-fA-F]{7,40}$/.test(ref) && !/^[A-Za-z0-9._/-]+$/.test(ref)) {
        throw new ReleaseGateError(`Invalid commit reference: "${ref}".`);
      }
      const raw = ghApiJson(`repos/${input.repo}/commits/${encodeURIComponent(ref)}`, cwd);
      if (!isRecord(raw) || typeof raw.sha !== "string") {
        throw new ReleaseGateError(`Could not resolve commit "${ref}" on ${input.repo}.`);
      }
      return raw.sha;
    },
    compareWithGoat2: async (sha: string) => {
      const raw = ghApiJson(`repos/${input.repo}/compare/goat2...${sha}`, cwd);
      if (!isRecord(raw) || typeof raw.status !== "string" || typeof raw.ahead_by !== "number" || typeof raw.behind_by !== "number") {
        throw new ReleaseGateError(`Unexpected GitHub compare response for ${sha}.`);
      }
      return { status: raw.status, aheadBy: raw.ahead_by, behindBy: raw.behind_by };
    },
    isLocalAncestorOfOriginGoat2: async (sha: string) =>
      NodeChildProcess.spawnSync("git", ["merge-base", "--is-ancestor", sha, "origin/goat2"], capturedSpawnOptions(cwd)).status === 0,
    listCiRunsForSha: async (sha: string) => {
      const raw = ghApiJson(`repos/${input.repo}/actions/workflows/ci.yml/runs?head_sha=${sha}&per_page=100`, cwd);
      if (!isRecord(raw) || !Array.isArray(raw.workflow_runs)) throw new ReleaseGateError("Unexpected GitHub Actions workflow runs response.");
      const runs: CiWorkflowRun[] = [];
      for (const e of raw.workflow_runs) {
        if (isRecord(e) && typeof e.id === "number" && typeof e.head_sha === "string" && typeof e.status === "string") {
          runs.push({ id: e.id, headSha: e.head_sha, status: e.status, conclusion: typeof e.conclusion === "string" ? e.conclusion : null });
        }
      }
      return runs;
    },
    listJobsForRun: async (runId: number) => {
      const raw = ghApiJson(`repos/${input.repo}/actions/runs/${runId}/jobs?per_page=100`, cwd);
      if (!isRecord(raw) || !Array.isArray(raw.jobs)) throw new ReleaseGateError("Unexpected GitHub Actions jobs response.");
      const jobs: CiWorkflowJob[] = [];
      for (const e of raw.jobs) {
        if (isRecord(e) && typeof e.name === "string" && typeof e.status === "string") {
          jobs.push({ name: e.name, status: e.status, conclusion: typeof e.conclusion === "string" ? e.conclusion : null });
        }
      }
      return jobs;
    },
    getLocalCheckoutState: async () => ({
      headSha: execChecked("git", ["rev-parse", "HEAD"], cwd).trim(),
      dirty: execChecked("git", ["status", "--porcelain"], cwd).trim().length > 0,
    }),
    runLocalGate: async (gate: LocalGateSpec) => {
      const result = NodeChildProcess.spawnSync(gate.command, gate.args, capturedSpawnOptions(cwd));
      if (result.error) return { ok: false, detail: result.error.message };
      if (result.status !== 0) {
        const stderr = (result.stderr ?? "").trim();
        return { ok: false, detail: stderr ? stderr.split("\n").slice(-5).join(" | ") : `exit ${result.status}` };
      }
      return { ok: true };
    },
    listPublishedReleases: async () => {
      const raw = ghApiPaginatedArray(`repos/${input.releasesRepo}/releases?per_page=100`, cwd);
      const releases: PublishedReleaseSummary[] = [];
      for (const e of raw) {
        if (isRecord(e) && typeof e.tag_name === "string" && typeof e.draft === "boolean" && typeof e.prerelease === "boolean") {
          releases.push({ tagName: e.tag_name, name: typeof e.name === "string" ? e.name : "", draft: e.draft, prerelease: e.prerelease });
        }
      }
      return releases;
    },
    verifyPromotedNightly: async (tag: string) => {
      const raw = ghApiJson(`repos/${input.releasesRepo}/releases/tags/${encodeURIComponent(tag)}`, cwd);
      const release = mapGitHubPromotedNightlyRelease(raw, input.releasesRepo);
      return verifyPromotedNightly({
        release,
        trustedPublicKeyPem: loadTrustedPublicKey(),
        trustedMldsa65PublicKeyPem: loadTrustedMldsa65PublicKey(),
        requireMldsa65: loadTrustedMldsa65PublicKey() !== undefined,
        downloadAsset: async (asset) => {
          const response = await fetch(asset.browserDownloadUrl, {
            headers: { Accept: "application/octet-stream", "User-Agent": "goat2-release-nightly-verifier" },
            redirect: "follow",
          });
          if (!response.ok) throw new ReleaseGateError(`Failed to download Nightly asset ${asset.name} (HTTP ${response.status}).`);
          return new Uint8Array(await response.arrayBuffer());
        },
      });
    },
    listExistingTags: async () => {
      const local = execChecked("git", ["tag", "--list", "goat2-*"], cwd).split(/\r?\n/).map((l) => l.trim()).filter(Boolean);
      const remote = execChecked("git", ["ls-remote", "--tags", "origin", "refs/tags/goat2-*"], cwd)
        .split(/\r?\n/).map((line) => /refs\/tags\/(goat2-[^\s^]+)$/.exec(line.trim())?.[1])
        .filter((tag): tag is string => tag !== undefined);
      return [...new Set([...local, ...remote])];
    },
    getRepoVariable: async (name: string) => {
      const raw = ghApiJson(`repos/${input.repo}/actions/variables/${encodeURIComponent(name)}`, cwd, { allowNotFound: true });
      if (raw === null) return null;
      if (!isRecord(raw) || typeof raw.value !== "string") throw new ReleaseGateError(`Unexpected GitHub Actions variable payload for ${name}.`);
      return raw.value;
    },
    countOpenReleaseBlockers: async () =>
      ghApiPaginatedArray(`repos/${input.repo}/issues?labels=release-blocker&state=open&per_page=100`, cwd)
        .filter((e) => isRecord(e) && e.pull_request === undefined).length,
    tagExistsLocally: async (tag: string) =>
      NodeChildProcess.spawnSync("git", ["rev-parse", "-q", "--verify", `refs/tags/${tag}`], capturedSpawnOptions(cwd)).status === 0,
    tagExistsOnOrigin: async (tag: string) => execChecked("git", ["ls-remote", "--tags", "origin", `refs/tags/${tag}`], cwd).trim().length > 0,
    createAnnotatedTag: async (tag: string, sha: string, message: string) => { execChecked("git", ["tag", "-a", tag, sha, "-m", message], cwd); },
    pushTag: async (tag: string) => { execChecked("git", ["push", "origin", `refs/tags/${tag}`], cwd); },
  };
}
