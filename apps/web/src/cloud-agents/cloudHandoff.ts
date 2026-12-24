// Handing local work to a cloud agent: what leaves this machine, and the steps in order. The agent sees only what is on the remote,
// so the work goes to a branch of its own first. Only single files a person saw in the list are committed, never a folder: Git adds
// everything inside one.
import { isSensitiveLocalFilePath } from "@goat2/client";
import type { GitActionResult, GitStatusResult, WorkspaceEntry } from "@goat2/contracts-rs";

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
  /** A new folder that could not be listed in full, or a file that is a folder now. It cannot be selected. */
  readonly unlisted: boolean;
}

export interface HandoffPreview {
  /** The branch the folder is on now. null: on no branch, so there is none to go back to. */
  readonly from: string | null;
  readonly files: ReadonlyArray<HandoffFile>;
  /** Commits that are not on the remote. Their files are not in the list. null: Git cannot say, because the branch follows no branch there. */
  readonly unpushed: number | null;
  readonly aheadOfDefault: number;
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

const fold = (name: string) => name.normalize("NFC").toLowerCase();
const LISTED_AT_ONCE = 8;

/** Which changed files are folders on disk now, or may be. Git still names a file that a folder has replaced, and committing that name
 * adds everything inside the folder. A disk can ignore case, so a name counts in any case. Each folder of a changed file is listed once. */
async function foldersAmong(paths: ReadonlyArray<string>, list: ListFolder): Promise<ReadonlySet<string>> {
  const listings = new Map<string, Promise<ReadonlyArray<WorkspaceEntry> | null>>();
  const entriesOf = (folder: string) => {
    const known = listings.get(folder);
    if (known) return known;
    const read = list(folder).catch(() => null);
    listings.set(folder, read);
    return read;
  };
  const mayBeFolder = async (path: string): Promise<boolean> => {
    const names = path.split("/");
    let folder = "";
    for (const [depth, name] of names.entries()) {
      const entries = await entriesOf(folder);
      if (!entries) return true;
      const named = entries.filter((entry) => entry.kind === "directory" && fold(entry.path.split("/").at(-1) ?? "") === fold(name));
      const next = named.find((entry) => entry.path.endsWith(name)) ?? named[0];
      // Nothing there, or a file: Git finds no folder under this name.
      if (!next) return false;
      if (depth === names.length - 1) return true;
      folder = next.path;
    }
    return true;
  };
  const found = new Set<string>();
  const waiting = [...paths];
  await Promise.all(Array.from({ length: LISTED_AT_ONCE }, async () => {
    for (let path = waiting.shift(); path !== undefined; path = waiting.shift()) if (await mayBeFolder(path)) found.add(path);
  }));
  return found;
}

const fresh = (path: string): HandoffFile => ({ path, secret: looksSecret(path), lines: null, unlisted: false });

/** Commits the expected remote does not have. null: not known, because the branch follows no branch of that remote. */
function unpushedCommits(status: GitStatusResult, remoteName: string): number | null {
  if (status.hasUpstream) return status.upstreamRef?.startsWith(remoteName + "/") ? status.aheadCount : null;
  return status.aheadOfDefaultCount > 0 ? status.aheadOfDefaultCount : null;
}

export async function readHandoffPreview(status: GitStatusResult, list: ListFolder, remoteName: string): Promise<HandoffPreview> {
  const named = status.workingTree.files.filter((file) => !file.path.endsWith("/"));
  const folders = await foldersAmong(named.map((file) => file.path), list);
  const files = named.map((file): HandoffFile => ({
    path: file.path, secret: looksSecret(file.path), lines: { added: file.insertions, removed: file.deletions }, unlisted: folders.has(file.path),
  }));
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
    unpushed: unpushedCommits(status, remoteName),
    aheadOfDefault: status.aheadOfDefaultCount,
  };
}

/** Local work the expected remote does not have, or may not have, from the status alone. */
export const hasLocalWork = (status: GitStatusResult, remoteName: string): boolean =>
  status.workingTree.files.length > 0 || unpushedCommits(status, remoteName) !== 0;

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
  /** Makes the branch where the folder is and moves the folder to it. The id of its commit. */
  readonly createBranch: (branch: string) => Promise<string>;
  /** The files named, and no others, on a branch that does not exist yet. The host makes the branch, commits and pushes under one lock, so
   * the commit never lands on a branch the folder was moved to meanwhile. Throws HandoffStepError. */
  readonly commitAndPush: (input: { readonly branch: string; readonly paths: ReadonlyArray<string>; readonly message: string }) => Promise<GitActionResult>;
  readonly push: () => Promise<GitActionResult>;
  /** The id of the commit the branch is at. */
  readonly checkout: (branch: string) => Promise<string>;
  readonly list: ListFolder;
}

/** The expected remote has this very branch. A push to another remote, or one skipped for another branch, does not count. */
export function branchIsOnRemote(result: Pick<GitActionResult, "push">, branch: string, remoteName: string): boolean {
  const { status, upstreamBranch } = result.push;
  return (status === "pushed" || status === "skipped_up_to_date") && result.push.branch === branch && upstreamBranch === remoteName + "/" + branch;
}

/** Git or the host refused a step. commit: the handoff's own commit, when it was made and only the push is missing. */
export class HandoffStepError extends Error {
  readonly commit: string | null;
  constructor(message: string, commit: string | null) {
    super(message);
    this.commit = commit;
  }
}
/** The branch is not where the agent would look. landed: it is on another remote. */
export class HandoffRemoteError extends Error {
  readonly landed: boolean;
  readonly commit: string | null;
  constructor(push: GitActionResult["push"], commit: string | null) {
    super(push.upstreamBranch ?? push.status);
    this.commit = commit;
    this.landed = push.status === "pushed" || push.status === "skipped_up_to_date";
  }
}
/** The folder is not as the person saw it. Nothing was written. */
export class HandoffChangedError extends Error {}
/** The branch is on the remote without some of the chosen files. */
export class HandoffMissedError extends Error {
  readonly paths: ReadonlyArray<string>;
  constructor(paths: ReadonlyArray<string>) {
    super();
    this.paths = paths;
  }
}

export interface HandoffPlan {
  readonly branch: string;
  readonly paths: ReadonlySet<string>;
  readonly message: string;
  readonly remoteName: string;
  /** What the person saw when they chose. */
  readonly seen: HandoffPreview;
}

/** Throws when the folder is not as the person saw it: another branch, other commits, or a listed file that is gone or a folder now. A file
 * that was left out and is gone counts too, because it may be in a commit. */
async function checkUnchanged(port: HandoffPort, plan: HandoffPlan, status: GitStatusResult): Promise<void> {
  const { seen, paths } = plan;
  const now = await readHandoffPreview(status, port.list, plan.remoteName);
  const rows = new Map(now.files.map((file) => [file.path, file]));
  const same = now.from === seen.from && now.unpushed === seen.unpushed && now.aheadOfDefault === seen.aheadOfDefault
    && seen.files.every((file) => rows.has(file.path)) && [...paths].every((path) => rows.get(path)?.unlisted === false);
  if (!same) throw new HandoffChangedError();
}

const withCommit = (error: unknown, commit: string): Error => new HandoffStepError(error instanceof Error ? error.message : String(error), commit);

/** Commits the chosen files on a new branch and pushes it. plan.branch must not exist yet, so every try has a name of its own. */
export async function pushHandoff(port: HandoffPort, plan: HandoffPlan): Promise<void> {
  await checkUnchanged(port, plan, await port.status());
  // Where a file or a link took the place of a folder, its name covers the files that were in there. Git refuses names beyond a link.
  const paths = [...plan.paths].filter((path) => !path.split("/").some((_, depth, names) => depth > 0 && plan.paths.has(names.slice(0, depth).join("/"))));
  if (paths.length === 0) {
    const commit = await port.createBranch(plan.branch);
    const result = await port.push().catch((error: unknown) => { throw withCommit(error, commit); });
    if (!branchIsOnRemote(result, plan.branch, plan.remoteName)) throw new HandoffRemoteError(result.push, commit);
    return;
  }
  const result = await port.commitAndPush({ branch: plan.branch, paths, message: plan.message });
  if (!branchIsOnRemote(result, plan.branch, plan.remoteName)) throw new HandoffRemoteError(result.push, result.commit.commitSha ?? null);
  // Git skips the files of a repository inside the folder without a word, and still lists that folder.
  const left = (await port.status()).workingTree.files.filter((file) => file.path.endsWith("/"));
  const missed = result.commit.status === "created" ? paths.filter((path) => left.some((folder) => path.startsWith(folder.path))) : paths;
  if (missed.length > 0) throw new HandoffMissedError(missed);
}

/** A handoff whose commit is made and whose push is missing. */
export interface HandoffResume { readonly branch: string; readonly commit: string }

/** Only a push can be tried again without another look, because then the very commit is known. After any other failure nobody can say what
 * else is in the folder by now. */
export const resumeAfter = (error: unknown, branch: string): HandoffResume | null =>
  (error instanceof HandoffStepError || error instanceof HandoffRemoteError) && error.commit !== null ? { branch, commit: error.commit } : null;

/** Pushes the handoff's own commit. Throws when the branch is at any other: someone committed or amended there. */
export async function pushAgain(port: HandoffPort, resume: HandoffResume, remoteName: string): Promise<void> {
  if ((await port.status()).refName !== resume.branch || (await port.checkout(resume.branch)) !== resume.commit) throw new HandoffChangedError();
  const result = await port.push().catch((error: unknown) => { throw withCommit(error, resume.commit); });
  if (!branchIsOnRemote(result, resume.branch, remoteName)) throw new HandoffRemoteError(result.push, resume.commit);
}
