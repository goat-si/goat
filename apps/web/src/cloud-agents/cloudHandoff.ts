// Handing local work to a cloud agent: what leaves this machine, and the steps in order. The agent sees only what is on the remote,
// so the work goes to a branch of its own first. Only single files a person saw in the list are committed, never a folder: Git adds
// everything inside one.
import { isSensitiveLocalFilePath } from "@goat2/client";
import type { GitActionResult, GitStatusFile, GitStatusResult, WorkspaceEntry } from "@goat2/contracts-rs";

export const HANDOFF_PREFIX = "goat-handoff/";
/** More files than a person can look through. A bigger new folder has to be committed by hand. */
export const HANDOFF_MAX_FILES = 500;
const SLUG_MAX = 40;
const MAX_FOLDERS = 200;

/** goat-handoff/<words of the task>-<id>. The id keeps two handoffs of one task apart. */
export function handoffBranch(text: string, id: string): string {
  const slug = text.slice(0, 200).toLowerCase().normalize("NFKD").replace(/[^a-z0-9]+/g, "-").slice(0, SLUG_MAX).replace(/^-/, "").replace(/-$/, "");
  return HANDOFF_PREFIX + (slug || "work") + "-" + id;
}
export const handoffId = (): string => crypto.randomUUID().replaceAll("-", "").slice(0, 8);

const SECRET_NAMES = /^(?:\.envrc|\.htpasswd|\.pgpass|\.dockercfg|credentials?(?:\.[\w-]+)?|secrets?(?:\.[\w-]+)?|service[-_]?account[\w-]*\.json)$/;
const SECRET_ENDINGS = [".env", ".p8", ".tfvars", ".tfstate", ".ovpn", ".asc"];
const TEMPLATE = /\.(?:example|sample|template)$/;

/** Files that usually hold a password, a token or a key. It goes by the name, so it can miss one. */
export function looksSecret(path: string): boolean {
  if (isSensitiveLocalFilePath(path)) return true;
  const name = path.toLowerCase().split("/").at(-1) ?? "";
  return !TEMPLATE.test(name) && (SECRET_NAMES.test(name) || name.startsWith(".env") || SECRET_ENDINGS.some((ending) => name.endsWith(ending)));
}

export interface HandoffFile {
  readonly path: string;
  readonly secret: boolean;
  /** Line counts. null for a file from a new folder, which Git has not counted. */
  readonly lines: { readonly added: number; readonly removed: number } | null;
  /** A new folder that could not be listed in full. It cannot be selected. */
  readonly unlisted: boolean;
}

export interface HandoffPreview {
  /** The branch the folder is on now. null: on no branch, so there is none to go back to. */
  readonly from: string | null;
  readonly files: ReadonlyArray<HandoffFile>;
  /** Commits that are not on the remote. Their files are not in the list. null: Git cannot say, because the branch has no upstream. */
  readonly unpushed: number | null;
}

/** The entries of one folder below the repository's root. */
export type ListFolder = (folder: string) => Promise<ReadonlyArray<WorkspaceEntry>>;

async function filesIn(folder: string, list: ListFolder, room: number): Promise<string[] | null> {
  const files: string[] = [];
  const folders = [folder.replace(/\/$/, "")];
  for (let index = 0; index < folders.length; index += 1) {
    if (index >= MAX_FOLDERS) return null;
    for (const entry of await list(folders[index] ?? "")) {
      if (entry.ignored === true) continue;
      if (entry.kind === "directory") folders.push(entry.path.replace(/\/$/, ""));
      else files.push(entry.path);
      if (files.length > room) return null;
    }
  }
  return files;
}

const changed = (file: GitStatusFile): HandoffFile => ({ path: file.path, secret: looksSecret(file.path), lines: { added: file.insertions, removed: file.deletions }, unlisted: false });
const fresh = (path: string): HandoffFile => ({ path, secret: looksSecret(path), lines: null, unlisted: false });

export async function readHandoffPreview(status: GitStatusResult, list: ListFolder): Promise<HandoffPreview> {
  const files = status.workingTree.files.filter((file) => !file.path.endsWith("/")).map(changed);
  for (const folder of status.workingTree.files.filter((file) => file.path.endsWith("/"))) {
    const inside = await filesIn(folder.path, list, HANDOFF_MAX_FILES - files.length).catch(() => null);
    if (inside === null || inside.length === 0) files.push({ path: folder.path, secret: false, lines: null, unlisted: true });
    else files.push(...inside.map(fresh));
  }
  // What needs a look comes first: nobody has to scroll to a secret.
  const weight = (file: HandoffFile) => (file.secret ? 0 : file.unlisted ? 1 : 2);
  return {
    from: status.refName,
    files: files.sort((a, b) => weight(a) - weight(b) || a.path.localeCompare(b.path)),
    unpushed: status.hasUpstream ? status.aheadCount : status.aheadOfDefaultCount > 0 ? status.aheadOfDefaultCount : null,
  };
}

/** Local work the remote does not have, from the status alone. */
export const hasLocalWork = (status: GitStatusResult): boolean =>
  status.workingTree.files.length > 0 || status.aheadCount > 0 || (!status.hasUpstream && status.aheadOfDefaultCount > 0);

export const safeSelection = (preview: HandoffPreview): ReadonlySet<string> =>
  new Set(preview.files.filter((file) => !file.secret && !file.unlisted).map((file) => file.path));

export interface HandoffAccepted { readonly secrets: boolean; readonly commits: boolean }

/** Why the push may not start yet. */
export function handoffBlock(preview: HandoffPreview, selected: ReadonlySet<string>, accepted: HandoffAccepted): "secrets" | "commits" | null {
  if (preview.files.some((file) => file.secret && selected.has(file.path)) && !accepted.secrets) return "secrets";
  return preview.unpushed !== 0 && !accepted.commits ? "commits" : null;
}

export interface HandoffPort {
  readonly status: () => Promise<GitStatusResult>;
  readonly createBranch: (branch: string) => Promise<void>;
  /** The files named, and no others. newBranch: the folder moves to it first. */
  readonly commitAndPush: (input: { readonly branch: string; readonly newBranch: boolean; readonly paths: ReadonlyArray<string>; readonly message: string }) => Promise<GitActionResult>;
  readonly push: () => Promise<GitActionResult>;
  readonly checkout: (branch: string) => Promise<void>;
  readonly list: ListFolder;
}

/** The expected remote has this very branch. A push to another remote, or one skipped for another branch, does not count. */
export function branchIsOnRemote(result: Pick<GitActionResult, "push">, branch: string, remoteName: string): boolean {
  const { status, upstreamBranch } = result.push;
  return (status === "pushed" || status === "skipped_up_to_date") && result.push.branch === branch && upstreamBranch === remoteName + "/" + branch;
}

/** The push went through, and not to where the agent would look. */
export class HandoffRemoteError extends Error {}

export interface HandoffPlan { readonly branch: string; readonly paths: ReadonlySet<string>; readonly message: string; readonly remoteName: string }

/** Commits the chosen files on the handoff branch and pushes it. It reads where the folder is first, so trying again after a failed
 * hook, a failed push or a lost answer goes on from there and commits nothing twice. */
export async function pushHandoff(port: HandoffPort, plan: HandoffPlan): Promise<void> {
  const status = await port.status();
  const onBranch = status.refName === plan.branch;
  const open = status.workingTree.files.map((file) => file.path);
  // A file of a new folder counts while Git still lists that folder.
  const paths = [...plan.paths].filter((path) => open.some((entry) => entry === path || (entry.endsWith("/") && path.startsWith(entry))));
  let result: GitActionResult;
  if (paths.length > 0) result = await port.commitAndPush({ branch: plan.branch, newBranch: !onBranch, paths, message: plan.message });
  else {
    if (!onBranch) await port.createBranch(plan.branch);
    result = await port.push();
  }
  if (!branchIsOnRemote(result, plan.branch, plan.remoteName)) throw new HandoffRemoteError(result.push.upstreamBranch ?? result.push.status);
}
