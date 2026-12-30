import { describe, expect, it } from "vitest";
import type { Project, ProjectScript } from "@goat2/contracts-rs";
import { projectRemovalQuestion } from "./ProjectsSettingsPage.tsx";
import {
  buildCreateProjectCommand,
  buildProjectScriptFromDraft,
  deriveProjectMonogram,
  draftFromProjectScript,
  emptyScriptDraft,
  findRoleOwner,
  inferProjectTitleFromPath,
  isValidProjectScriptId,
  MAX_SCRIPT_ID_LENGTH,
  nextProjectScriptId,
  normalizeProjectIcon,
  projectOptionLabel,
  scriptBadgeLabels,
  sortProjectsForPicker,
  toClosedModelSelection,
  upsertProjectScript,
  validateProjectIcon,
  validateScriptDraft,
  type ScriptDraft,
} from "./projects/projectHelpers.ts";

function makeProject(overrides: Partial<Project> & { readonly id: string; readonly title: string }): Project {
  return {
    workspaceRoot: `/workspace/${overrides.id}`,
    defaultModelSelection: null,
    scripts: [],
    createdAt: "2026-01-01T00:00:00Z",
    updatedAt: "2026-01-01T00:00:00Z",
    deletedAt: null,
    ...overrides,
  };
}

function makeScript(overrides: Partial<ProjectScript> & { readonly id: string; readonly name: string }): ProjectScript {
  return {
    command: "pnpm test",
    icon: "play",
    runOnWorktreeCreate: false,
    ...overrides,
  };
}

function makeDraft(overrides: Partial<ScriptDraft> = {}): ScriptDraft {
  return {
    ...emptyScriptDraft(),
    name: "Run tests",
    command: "pnpm test",
    ...overrides,
  };
}

describe("project removal confirmation", () => {
  it("identifies the project and explains the irreversible removal", () => {
    const question = projectRemovalQuestion("Dashboard");
    expect(question).toContain('Remove project "Dashboard" and delete its threads?');
    expect(question).toContain("archived threads are deleted");
    expect(question).toContain("not the files on disk");
    expect(question).toContain("cannot be undone");
  });
});

describe("sortProjectsForPicker and projectOptionLabel", () => {
  it("sorts pinned active before non-pinned active, active before archived, and alphabetically within groups", () => {
    const input: ReadonlyArray<Project> = [
      makeProject({ id: "arch-z", title: "Zeta", archivedAt: "2026-02-01T00:00:00Z" }),
      makeProject({ id: "act-b", title: "Beta" }),
      makeProject({
        id: "arch-pin-b",
        title: "Beacon",
        pinnedAt: "2026-01-10T00:00:00Z",
        archivedAt: "2026-02-02T00:00:00Z",
      }),
      makeProject({ id: "pin-c", title: "Cobalt", pinnedAt: "2026-01-05T00:00:00Z" }),
      makeProject({ id: "act-a", title: "Alpha" }),
      makeProject({ id: "pin-a", title: "Atlas", pinnedAt: "2026-01-06T00:00:00Z" }),
      makeProject({
        id: "arch-pin-a",
        title: "Anchor",
        pinnedAt: "2026-01-11T00:00:00Z",
        archivedAt: "2026-02-03T00:00:00Z",
      }),
      makeProject({ id: "arch-a", title: "Delta", archivedAt: "2026-02-04T00:00:00Z" }),
    ];
    const originalIds = input.map((p) => p.id);

    const sorted = sortProjectsForPicker(input);

    expect(sorted.map((p) => p.id)).toEqual([
      "pin-a",
      "pin-c",
      "act-a",
      "act-b",
      "arch-pin-a",
      "arch-pin-b",
      "arch-a",
      "arch-z",
    ]);
    // Does not mutate the original array
    expect(input.map((p) => p.id)).toEqual(originalIds);
  });

  const pinnedAt = "2026-01-01T00:00:00Z";
  const archivedAt = "2026-02-01T00:00:00Z";
  it.each([
    ["explicit nulls", { pinnedAt: null, archivedAt: null }, "Core"],
    ["missing fields", {}, "Core"],
    ["pinned", { pinnedAt, archivedAt: null }, "Core (Pinned)"],
    ["archived", { pinnedAt: null, archivedAt }, "Core (Archived)"],
    ["both", { pinnedAt, archivedAt }, "Core (Pinned, Archived)"],
  ] as const)("labels projects with %s", (_, flags, expected) => {
    expect(projectOptionLabel({ title: "Core", ...flags })).toBe(expected);
  });
});

describe("inferProjectTitleFromPath", () => {
  it.each([
    ["POSIX", "/Users/alex/Developer/goat", "goat"],
    ["trailing slash", "/Users/alex/Developer/goat/", "goat"],
    ["padded path", "  /Users/alex/Developer/my-app///  ", "my-app"],
    ["single folder", "single-folder", "single-folder"],
    ["Windows", "C:\\Users\\alex\\Projects\\dashboard", "dashboard"],
    ["Windows trailing separators", "C:\\Users\\alex\\Projects\\dashboard\\\\", "dashboard"],
    ["UNC", "\\\\server\\share\\repo-name\\", "repo-name"],
    ["empty", "", ""],
    ["spaces", "   ", ""],
    ["root", "/", ""],
    ["only slashes", "///", ""],
    ["only backslashes", "\\\\", ""],
  ] as const)("%s (%j)", (_, path, expected) => {
    expect(inferProjectTitleFromPath(path)).toBe(expected);
  });
});

describe("buildCreateProjectCommand", () => {
  const api = "/Users/alex/code/api";
  const service = "/Users/alex/code/new-service/";
  it.each([
    ["title only", "title", "/ignored/in/title/mode", "  Scratchpad  ", true,
      { type: "create_project", title: "Scratchpad" }],
    ["open existing folder", "folder", "  /Users/alex/code/api  ", "   ", false,
      { type: "open_project_folder", workspaceRoot: api }],
    ["custom folder title", "folder", " /Users/alex/code/api ", "  Backend API  ", false,
      { type: "create_project", title: "Backend API", workspaceRoot: api }],
    ["infer missing folder title", "folder", service, "", true,
      { type: "create_project", title: "new-service", workspaceRoot: service, createWorkspaceRootIfMissing: true }],
  ] as const)("builds a strict command for %s", (_, mode, workspaceRoot, title, createWorkspaceRootIfMissing, command) => {
    const result = buildCreateProjectCommand({ mode, workspaceRoot, title, createWorkspaceRootIfMissing });
    expect(result).toStrictEqual({ ok: true, command });
    if (!result.ok) throw new Error(result.error);
    expect(Object.keys(result.command).sort()).toEqual(Object.keys(command).sort());
    for (const key of ["workspaceRoot", "scripts", "createWorkspaceRootIfMissing", "defaultModelSelection"]) {
      expect(key in result.command).toBe(key in command);
    }
  });

  it.each([
    ["blank title", "title", "", "   ", false, "Enter a project title."],
    ["blank folder", "folder", "   ", "Ignored", false, "Enter or browse to a folder path."],
    ["no final segment", "folder", "///", "", true, "Enter a project title for this folder."],
  ] as const)("rejects %s", (_, mode, workspaceRoot, title, createWorkspaceRootIfMissing, error) => {
    expect(buildCreateProjectCommand({ mode, workspaceRoot, title, createWorkspaceRootIfMissing }))
      .toEqual({ ok: false, error });
  });
});

describe("toClosedModelSelection", () => {
  it.each([
    ["missing", {}], ["null", { options: null }], ["empty", { options: [] }],
  ] as const)("omits %s options", (_, fields) => {
    const selection = toClosedModelSelection({ instanceId: "codex", model: "gpt-5", ...fields });
    expect(selection).toEqual({ instanceId: "codex", model: "gpt-5" });
    expect("options" in selection).toBe(false);
  });

  it("preserves non-empty options", () => {
    const selection = toClosedModelSelection({
      instanceId: "claude",
      model: "claude-sonnet",
      options: [
        { id: "effort", value: "high" },
        { id: "thinking", value: true },
      ],
    });

    expect(selection).toEqual({
      instanceId: "claude",
      model: "claude-sonnet",
      options: [
        { id: "effort", value: "high" },
        { id: "thinking", value: true },
      ],
    });
  });
});

describe("project icons: deriveProjectMonogram, validateProjectIcon, normalizeProjectIcon", () => {
  it.each([
    ["Goat Desktop", "GD"], ["web-app", "WA"], ["core_engine/v2", "CE"],
    ["dashboard", "DA"], ["x", "X"], ["   ", "P"], ["", "P"],
  ] as const)("derives a monogram for %j", (title, expected) => {
    expect(deriveProjectMonogram(title)).toBe(expected);
  });

  it("validates monogram icons", () => {
    const validate = (text: string) => validateProjectIcon({ kind: "monogram", text, color: "blue" });
    for (const text of ["A", "G2", "  ab  ", "e\u0301a"]) expect(validate(text), text).toBeNull();
    for (const text of ["", "   "]) expect(validate(text), text).toBe("Enter 1 or 2 characters for the monogram.");
    expect(validate("ABC")).toBe("Monogram must be at most 2 characters.");
    for (const text of ["-A", "!", "A!"]) expect(validate(text), text).toBe("Monogram must start with a letter or number.");
  });

  it("validates emoji icons", () => {
    const validate = (emoji: string) => validateProjectIcon({ kind: "emoji", emoji });
    for (const emoji of ["🚀", "  🧪  ", "👨‍👩‍👧‍👦"]) expect(validate(emoji), emoji).toBeNull();
    for (const emoji of ["", "   "]) expect(validate(emoji), emoji).toBe("Enter an emoji.");
    expect(validate("🚀".repeat(17))).toBe("Emoji is too long.");
  });

  it("validates lucide icons", () => {
    const validate = (name: string) => validateProjectIcon({ kind: "lucide", name, color: "green" });
    for (const name of ["folder", "folder-git-2", "  code  ", "a".repeat(64)]) expect(validate(name), name).toBeNull();
    for (const name of ["", "   "]) expect(validate(name), name).toBe("Choose or enter an icon name.");
    for (const name of ["Folder", "folder git", "-folder", "folder-", "folder--git", "a".repeat(65)]) {
      expect(validate(name), name).not.toBeNull();
    }
  });

  it("normalizes icon values by trimming text fields", () => {
    expect(normalizeProjectIcon({ kind: "monogram", text: "  GD  ", color: "indigo" })).toEqual({
      kind: "monogram",
      text: "GD",
      color: "indigo",
    });
    expect(normalizeProjectIcon({ kind: "emoji", emoji: "  🔥  " })).toEqual({
      kind: "emoji",
      emoji: "🔥",
    });
    expect(normalizeProjectIcon({ kind: "lucide", name: "  folder-git-2  ", color: "teal" })).toEqual({
      kind: "lucide",
      name: "folder-git-2",
      color: "teal",
    });
  });
});

describe("nextProjectScriptId and isValidProjectScriptId", () => {
  it("validates host script ID constraints", () => {
    for (const id of ["test", "dev-server-2", "a".repeat(MAX_SCRIPT_ID_LENGTH)]) {
      expect(isValidProjectScriptId(id), id).toBe(true);
    }
    for (const id of ["", "-dev", "Dev", "dev_server", "dev server", "a".repeat(MAX_SCRIPT_ID_LENGTH + 1)]) {
      expect(isValidProjectScriptId(id), id).toBe(false);
    }
  });

  it("slugifies names, caps at 24 chars, resolves collisions, and falls back to script", () => {
    expect(nextProjectScriptId("  Run Unit Tests!  ", [])).toBe("run-unit-tests");
    expect(nextProjectScriptId("!!! --- ???", [])).toBe("script");
    expect(nextProjectScriptId("", [])).toBe("script");
    expect(nextProjectScriptId("", ["script"])).toBe("script-2");

    const longName = "Very Long Script Name That Exceeds Twenty Four Characters";
    const capped = nextProjectScriptId(longName, []);
    expect(capped.length).toBeLessThanOrEqual(MAX_SCRIPT_ID_LENGTH);
    expect(capped.endsWith("-")).toBe(false);
    expect(isValidProjectScriptId(capped)).toBe(true);

    const collide2 = nextProjectScriptId("Build", ["build"]);
    const collide3 = nextProjectScriptId("Build", ["build", "build-2"]);
    expect(collide2).toBe("build-2");
    expect(collide3).toBe("build-3");

    // Collision when base is already at max length still respects 24-char cap
    const maxLenBase = "a".repeat(MAX_SCRIPT_ID_LENGTH);
    const maxCollide = nextProjectScriptId(maxLenBase, [maxLenBase]);
    expect(maxCollide.length).toBeLessThanOrEqual(MAX_SCRIPT_ID_LENGTH);
    expect(maxCollide).toBe(`${"a".repeat(MAX_SCRIPT_ID_LENGTH - 2)}-2`);

    for (const candidate of [
      nextProjectScriptId("  Run Unit Tests!  ", []),
      nextProjectScriptId("!!!", []),
      capped,
      collide2,
      collide3,
      maxCollide,
    ]) {
      expect(isValidProjectScriptId(candidate)).toBe(true);
    }
  });
});

describe("draftFromProjectScript, buildProjectScriptFromDraft, validateScriptDraft", () => {
  it("validates required name and command fields", () => {
    expect(validateScriptDraft(makeDraft({ name: "   " }))).toBe("Enter a script name.");
    expect(validateScriptDraft(makeDraft({ command: "   " }))).toBe("Enter a shell command to run.");
    expect(validateScriptDraft(makeDraft())).toBeNull();
  });

  it("round-trips minimal and fully configured scripts faithfully", () => {
    const minimal: ProjectScript = {
      id: "lint",
      name: "Lint",
      command: "pnpm lint",
      icon: "lint",
      runOnWorktreeCreate: false,
    };
    expect(buildProjectScriptFromDraft(minimal.id, draftFromProjectScript(minimal))).toEqual(minimal);

    const full: ProjectScript = {
      id: "full-flow",
      name: "Full Flow",
      command: "pnpm dev",
      icon: "configure",
      runOnWorktreeCreate: true,
      async: false,
      runOnSettle: true,
      stopOnSettle: true,
      runAsCheck: true,
      checkInSharedCheckout: true,
      previewUrl: "http://localhost:3000",
      autoOpenPreview: true,
    };
    expect(buildProjectScriptFromDraft(full.id, draftFromProjectScript(full))).toEqual(full);
  });

  it("never emits null, empty string, or unset optional fields", () => {
    const built = buildProjectScriptFromDraft(
      "dev",
      makeDraft({
        name: "  Dev Server  ",
        command: "  pnpm dev  ",
        runOnWorktreeCreate: false,
        waitForSetup: false,
        runOnSettle: false,
        stopOnSettle: false,
        runAsCheck: false,
        checkInSharedCheckout: false,
        previewUrl: "   ",
        autoOpenPreview: false,
      }),
    );

    expect(built).toEqual({
      id: "dev",
      name: "Dev Server",
      command: "pnpm dev",
      icon: "play",
      runOnWorktreeCreate: false,
    });
    for (const optionalKey of [
      "async",
      "runOnSettle",
      "stopOnSettle",
      "runAsCheck",
      "checkInSharedCheckout",
      "previewUrl",
      "autoOpenPreview",
    ] as const) {
      expect(optionalKey in built).toBe(false);
    }
    for (const value of Object.values(built)) {
      expect(value).not.toBeNull();
      expect(value).not.toBe("");
    }
  });

  it("enforces dependent field gating for waitForSetup, checkInSharedCheckout, and autoOpenPreview", () => {
    const gatedOff = buildProjectScriptFromDraft(
      "gated",
      makeDraft({
        runOnWorktreeCreate: false,
        waitForSetup: true,
        runAsCheck: false,
        checkInSharedCheckout: true,
        previewUrl: "   ",
        autoOpenPreview: true,
      }),
    );
    expect("async" in gatedOff).toBe(false);
    expect("checkInSharedCheckout" in gatedOff).toBe(false);
    expect("previewUrl" in gatedOff).toBe(false);
    expect("autoOpenPreview" in gatedOff).toBe(false);

    const setupAsync = buildProjectScriptFromDraft(
      "setup-async",
      makeDraft({
        runOnWorktreeCreate: true,
        waitForSetup: false,
      }),
    );
    expect(setupAsync.runOnWorktreeCreate).toBe(true);
    expect("async" in setupAsync).toBe(false);

    const setupWaits = buildProjectScriptFromDraft(
      "setup-wait",
      makeDraft({
        runOnWorktreeCreate: true,
        waitForSetup: true,
      }),
    );
    expect(setupWaits.async).toBe(false);

    const checkShared = buildProjectScriptFromDraft(
      "check-shared",
      makeDraft({
        runAsCheck: true,
        checkInSharedCheckout: true,
      }),
    );
    expect(checkShared.runAsCheck).toBe(true);
    expect(checkShared.checkInSharedCheckout).toBe(true);

    const previewAuto = buildProjectScriptFromDraft(
      "preview",
      makeDraft({
        previewUrl: "  http://127.0.0.1:5173  ",
        autoOpenPreview: true,
      }),
    );
    expect(previewAuto.previewUrl).toBe("http://127.0.0.1:5173");
    expect(previewAuto.autoOpenPreview).toBe(true);

    // draftFromProjectScript also clears orphaned dependent flags
    const cleanedDraft = draftFromProjectScript({
      id: "stale",
      name: "Stale",
      command: "echo hi",
      icon: "play",
      runOnWorktreeCreate: false,
      async: false,
      checkInSharedCheckout: true,
      autoOpenPreview: true,
    });
    expect(cleanedDraft.waitForSetup).toBe(false);
    expect(cleanedDraft.checkInSharedCheckout).toBe(false);
    expect(cleanedDraft.autoOpenPreview).toBe(false);
  });
});

describe("upsertProjectScript and findRoleOwner", () => {
  it("finds current role owners and respects excludeId", () => {
    const scripts: ReadonlyArray<ProjectScript> = [
      makeScript({ id: "setup", name: "Setup", runOnWorktreeCreate: true }),
      makeScript({ id: "settle", name: "Settle", runOnSettle: true }),
      makeScript({ id: "check", name: "Check", runAsCheck: true }),
    ];

    expect(findRoleOwner(scripts, "runOnWorktreeCreate")?.id).toBe("setup");
    expect(findRoleOwner(scripts, "runOnWorktreeCreate", "setup")).toBeNull();
    expect(findRoleOwner(scripts, "runOnSettle")?.id).toBe("settle");
    expect(findRoleOwner(scripts, "runAsCheck")?.id).toBe("check");
    expect(findRoleOwner([], "runAsCheck")).toBeNull();
  });

  it("appends new scripts with unique valid IDs and avoids IDs used by other projects", () => {
    const existing = [makeScript({ id: "build", name: "Build" })];
    const { nextScripts, saved } = upsertProjectScript(
      existing,
      makeDraft({ name: "Build", command: "pnpm build:prod", icon: "build" }),
      null,
      ["build", "build-2"],
    );

    expect(saved.id).toBe("build-3");
    expect(isValidProjectScriptId(saved.id)).toBe(true);
    expect(nextScripts).toHaveLength(2);
    expect(nextScripts[0]).toEqual(existing[0]);
    expect(nextScripts[1]).toEqual(saved);
  });

  it("preserves existing script IDs when editing, including legacy IDs", () => {
    const legacy = makeScript({ id: "Legacy_ID_With_Caps", name: "Old Name", command: "echo 1" });
    const { nextScripts, saved } = upsertProjectScript(
      [legacy],
      makeDraft({ name: "Renamed Script", command: "echo 2" }),
      "Legacy_ID_With_Caps",
    );

    expect(saved.id).toBe("Legacy_ID_With_Caps");
    expect(saved.name).toBe("Renamed Script");
    expect(nextScripts).toEqual([saved]);
  });

  it("enforces single-role exclusivity across setup, settle, and check while keeping other fields intact", () => {
    const existing: ReadonlyArray<ProjectScript> = [
      makeScript({
        id: "old-setup",
        name: "Old Setup",
        command: "pnpm install",
        runOnWorktreeCreate: true,
        async: false,
        stopOnSettle: true,
        previewUrl: "http://localhost:4000",
        autoOpenPreview: true,
      }),
      makeScript({
        id: "old-settle",
        name: "Old Settle",
        command: "pnpm format",
        runOnSettle: true,
        stopOnSettle: true,
      }),
      makeScript({
        id: "old-check",
        name: "Old Check",
        command: "pnpm typecheck",
        runAsCheck: true,
        checkInSharedCheckout: true,
        previewUrl: "http://localhost:4001",
      }),
      makeScript({
        id: "untouched",
        name: "Untouched",
        command: "pnpm dev",
        stopOnSettle: true,
      }),
    ];

    const { nextScripts, saved } = upsertProjectScript(
      existing,
      makeDraft({
        name: "All Roles",
        command: "pnpm verify",
        runOnWorktreeCreate: true,
        waitForSetup: true,
        runOnSettle: true,
        runAsCheck: true,
        checkInSharedCheckout: true,
      }),
      null,
    );

    expect(saved.id).toBe("all-roles");
    expect(nextScripts).toHaveLength(5);

    const updatedSetup = nextScripts.find((s) => s.id === "old-setup");
    expect(updatedSetup).toEqual({
      id: "old-setup",
      name: "Old Setup",
      command: "pnpm install",
      icon: "play",
      runOnWorktreeCreate: false,
      stopOnSettle: true,
      previewUrl: "http://localhost:4000",
      autoOpenPreview: true,
    });
    expect(updatedSetup && "async" in updatedSetup).toBe(false);

    const updatedSettle = nextScripts.find((s) => s.id === "old-settle");
    expect(updatedSettle).toEqual({
      id: "old-settle",
      name: "Old Settle",
      command: "pnpm format",
      icon: "play",
      runOnWorktreeCreate: false,
      stopOnSettle: true,
    });
    expect(updatedSettle && "runOnSettle" in updatedSettle).toBe(false);

    const updatedCheck = nextScripts.find((s) => s.id === "old-check");
    expect(updatedCheck).toEqual({
      id: "old-check",
      name: "Old Check",
      command: "pnpm typecheck",
      icon: "play",
      runOnWorktreeCreate: false,
      previewUrl: "http://localhost:4001",
    });
    expect(updatedCheck && "runAsCheck" in updatedCheck).toBe(false);
    expect(updatedCheck && "checkInSharedCheckout" in updatedCheck).toBe(false);

    // Unrelated script reference and fields stay intact
    expect(nextScripts.find((s) => s.id === "untouched")).toBe(existing[3]);
  });

  it("releases a claimed role on another script when editing an existing script to take that role", () => {
    const existing: ReadonlyArray<ProjectScript> = [
      makeScript({
        id: "check-a",
        name: "Check A",
        runAsCheck: true,
        checkInSharedCheckout: true,
        runOnSettle: true,
      }),
      makeScript({
        id: "check-b",
        name: "Check B",
      }),
    ];

    const { nextScripts } = upsertProjectScript(
      existing,
      makeDraft({
        name: "Check B",
        command: "pnpm test",
        runAsCheck: true,
      }),
      "check-b",
    );

    expect(nextScripts[0]).toEqual({
      id: "check-a",
      name: "Check A",
      command: "pnpm test",
      icon: "play",
      runOnWorktreeCreate: false,
      runOnSettle: true,
    });
    expect(nextScripts[1]?.runAsCheck).toBe(true);
  });
});

describe("scriptBadgeLabels", () => {
  const previewUrl = "http://localhost:3000";
  it.each([
    [{ id: "plain", name: "Plain" }, []],
    [{ id: "async-setup", name: "Setup", runOnWorktreeCreate: true }, ["Worktree setup"]],
    [{
      id: "sync-setup", name: "Setup", runOnWorktreeCreate: true, async: false,
      runOnSettle: true, stopOnSettle: true, runAsCheck: true, previewUrl,
    }, ["Worktree setup (waits)", "On settle", "Stop on settle", "Check", "Preview"]],
    [{
      id: "shared-preview", name: "Check + Preview", runAsCheck: true, checkInSharedCheckout: true,
      previewUrl, autoOpenPreview: true,
    }, ["Check (shared + worktree)", "Preview (auto-open)"]],
  ] as const)("labels %j", (script, labels) => {
    expect(scriptBadgeLabels(makeScript(script))).toEqual(labels);
  });
});
