import { canonical, str, type Fields, type KernelRules, type Transition } from "./types.ts";

/** What a part between slashes means, on the operating system that reads it most freely. */
function kindOf(part: string): string {
  if (part === "" || part === ".") return "skip";
  if (part === "..") return "parent";
  if (/^[a-z]:/i.test(part)) return "drive";
  const stem = (part.split(":")[0] ?? "").replace(/[. ]+$/, "").toLowerCase();
  if (stem === "") return "dots_only";
  return stem === ".git" || stem === "git~1" ? "git" : "name";
}

const REFUSALS: Readonly<Record<string, string>> = {
  parent: "traversal",
  dots_only: "dots_only",
  drive: "drive_prefix",
  git: "git_directory",
};

function relative(path: string): { readonly out: string; readonly names: number } {
  if (path.includes("\\")) return { out: "backslash", names: 0 };
  if (path.startsWith("~")) return { out: "home_relative", names: 0 };
  if (path.startsWith("/")) return { out: "absolute", names: 0 };
  const kinds = path.split("/").map(kindOf);
  const bad = kinds.find((kind) => kind !== "skip" && kind !== "name");
  if (bad !== undefined) return { out: REFUSALS[bad] ?? bad, names: 0 };
  const names = kinds.filter((kind) => kind === "name").length;
  return { out: names > 0 ? "accepted" : "empty", names };
}

const namesOf = (path: string): readonly string[] => path.split("/").filter((part) => part !== "" && part !== ".");

function managed(root: string, candidate: string): string {
  if (!root.startsWith("/") || !candidate.startsWith("/")) return "not_absolute";
  const [above, below] = [namesOf(root), namesOf(candidate)];
  if (above.includes("..") || below.includes("..")) return "traversal";
  if (above.length === 0) return "filesystem_root";
  if (above.some((name, i) => below[i] !== name)) return "outside_root";
  return below.length === above.length + 2 ? "managed" : "wrong_depth";
}

/** The parsed fields the model reads must be what the path text says. */
function derived(action: string, args: Fields): Fields {
  if (action === "relative") {
    const path = str(args, "path");
    return {
      path,
      lead: path.startsWith("/") ? "absolute" : path.startsWith("~") ? "home" : "none",
      backslash: path.includes("\\"),
      kinds: path.split("/").map(kindOf),
    };
  }
  const [root, candidate] = [str(args, "root"), str(args, "candidate")];
  return {
    root,
    candidate,
    absolute: root.startsWith("/") && candidate.startsWith("/"),
    rootNames: namesOf(root),
    candidateNames: namesOf(candidate),
  };
}

const accepted = ({ event }: Transition): boolean => event.action === "relative" && event.out === "accepted";

export const worktreePathGuard: KernelRules = {
  model: "WorktreePathGuard",
  initial: () => ({ names: 0 }),
  step({ event: { action, args } }) {
    if (action === "relative") {
      const { out, names } = relative(str(args, "path"));
      return { out, post: { names } };
    }
    if (action !== "managed") return undefined;
    const out = managed(str(args, "root"), str(args, "candidate"));
    return { out, post: { names: out === "managed" ? 2 : 0 } };
  },
  invariants: {
    NoTraversal: (t) => {
      if (!accepted(t)) return true;
      const path = str(t.event.args, "path");
      return !path.startsWith("/") && !path.split("/").some((part) => ["parent", "dots_only", "drive"].includes(kindOf(part)));
    },
    NoGitDirectory: (t) => !accepted(t) || !str(t.event.args, "path").split("/").some((part) => kindOf(part) === "git"),
    ManagedIsTwoLevels: ({ event }) =>
      event.out !== "managed" || managed(str(event.args, "root"), str(event.args, "candidate")) === "managed",
    ParsedFieldsMatch: ({ event }) => canonical(event.args) === canonical(derived(event.action, event.args)),
  },
};
