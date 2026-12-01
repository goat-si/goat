import fs from "node:fs";
import path from "node:path";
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

  it("formats picker labels with Pinned, Archived, and combined tags", () => {
    expect(projectOptionLabel({ title: "Core", pinnedAt: null, archivedAt: null })).toBe("Core");
    expect(projectOptionLabel({ title: "Core" })).toBe("Core");
    expect(projectOptionLabel({ title: "Core", pinnedAt: "2026-01-01T00:00:00Z", archivedAt: null })).toBe(
      "Core (Pinned)",
    );
    expect(projectOptionLabel({ title: "Core", pinnedAt: null, archivedAt: "2026-02-01T00:00:00Z" })).toBe(
      "Core (Archived)",
    );
    expect(
      projectOptionLabel({
        title: "Core",
        pinnedAt: "2026-01-01T00:00:00Z",
        archivedAt: "2026-02-01T00:00:00Z",
      }),
    ).toBe("Core (Pinned, Archived)");
  });
});

describe("inferProjectTitleFromPath", () => {
  it("extracts the final segment from POSIX paths and strips trailing slashes", () => {
    expect(inferProjectTitleFromPath("/Users/alex/Developer/goat")).toBe("goat");
    expect(inferProjectTitleFromPath("/Users/alex/Developer/goat/")).toBe("goat");
    expect(inferProjectTitleFromPath("  /Users/alex/Developer/my-app///  ")).toBe("my-app");
    expect(inferProjectTitleFromPath("single-folder")).toBe("single-folder");
  });

  it("extracts the final segment from Windows backslash paths", () => {
    expect(inferProjectTitleFromPath("C:\\Users\\alex\\Projects\\dashboard")).toBe("dashboard");
    expect(inferProjectTitleFromPath("C:\\Users\\alex\\Projects\\dashboard\\\\")).toBe("dashboard");
    expect(inferProjectTitleFromPath("\\\\server\\share\\repo-name\\")).toBe("repo-name");
  });

  it("returns empty string for blank or slash-only paths", () => {
    expect(inferProjectTitleFromPath("")).toBe("");
    expect(inferProjectTitleFromPath("   ")).toBe("");
    expect(inferProjectTitleFromPath("/")).toBe("");
    expect(inferProjectTitleFromPath("///")).toBe("");
    expect(inferProjectTitleFromPath("\\\\")).toBe("");
  });
});

describe("buildCreateProjectCommand", () => {
  it("builds a strict title-only create_project command with trimmed title and no extra keys", () => {
    const result = buildCreateProjectCommand({
      mode: "title",
      workspaceRoot: "/ignored/in/title/mode",
      title: "  Scratchpad  ",
      createWorkspaceRootIfMissing: true,
    });

    expect(result).toEqual({
      ok: true,
      command: { type: "create_project", title: "Scratchpad" },
    });
    if (result.ok) {
      expect(Object.keys(result.command).sort()).toEqual(["title", "type"]);
      expect("workspaceRoot" in result.command).toBe(false);
      expect("scripts" in result.command).toBe(false);
      expect("createWorkspaceRootIfMissing" in result.command).toBe(false);
      expect("defaultModelSelection" in result.command).toBe(false);
    }
  });

  it("rejects blank titles in title-only mode", () => {
    expect(
      buildCreateProjectCommand({
        mode: "title",
        workspaceRoot: "",
        title: "   ",
        createWorkspaceRootIfMissing: false,
      }),
    ).toEqual({ ok: false, error: "Enter a project title." });
  });

  it("sends open_project_folder in folder mode when title is blank and createWorkspaceRootIfMissing is false", () => {
    const result = buildCreateProjectCommand({
      mode: "folder",
      workspaceRoot: "  /Users/alex/code/api  ",
      title: "   ",
      createWorkspaceRootIfMissing: false,
    });

    expect(result).toEqual({
      ok: true,
      command: { type: "open_project_folder", workspaceRoot: "/Users/alex/code/api" },
    });
    if (result.ok) {
      expect(Object.keys(result.command).sort()).toEqual(["type", "workspaceRoot"]);
    }
  });

  it("sends create_project with custom title and workspaceRoot in folder mode", () => {
    const result = buildCreateProjectCommand({
      mode: "folder",
      workspaceRoot: " /Users/alex/code/api ",
      title: "  Backend API  ",
      createWorkspaceRootIfMissing: false,
    });

    expect(result).toEqual({
      ok: true,
      command: {
        type: "create_project",
        title: "Backend API",
        workspaceRoot: "/Users/alex/code/api",
      },
    });
    if (result.ok) {
      expect(Object.keys(result.command).sort()).toEqual(["title", "type", "workspaceRoot"]);
      expect("createWorkspaceRootIfMissing" in result.command).toBe(false);
      expect("defaultModelSelection" in result.command).toBe(false);
    }
  });

  it("infers title and sets createWorkspaceRootIfMissing when creating a missing folder without a custom title", () => {
    const result = buildCreateProjectCommand({
      mode: "folder",
      workspaceRoot: "/Users/alex/code/new-service/",
      title: "",
      createWorkspaceRootIfMissing: true,
    });

    expect(result).toEqual({
      ok: true,
      command: {
        type: "create_project",
        title: "new-service",
        workspaceRoot: "/Users/alex/code/new-service/",
        createWorkspaceRootIfMissing: true,
      },
    });
    if (result.ok) {
      expect(Object.keys(result.command).sort()).toEqual([
        "createWorkspaceRootIfMissing",
        "title",
        "type",
        "workspaceRoot",
      ]);
    }
  });

  it("rejects blank workspaceRoot or un-inferrable folder title in folder mode", () => {
    expect(
      buildCreateProjectCommand({
        mode: "folder",
        workspaceRoot: "   ",
        title: "Ignored",
        createWorkspaceRootIfMissing: false,
      }),
    ).toEqual({ ok: false, error: "Enter or browse to a folder path." });

    expect(
      buildCreateProjectCommand({
        mode: "folder",
        workspaceRoot: "///",
        title: "",
        createWorkspaceRootIfMissing: true,
      }),
    ).toEqual({ ok: false, error: "Enter a project title for this folder." });
  });
});

describe("toClosedModelSelection", () => {
  it("omits options when undefined, null, or empty", () => {
    const omitted = toClosedModelSelection({ instanceId: "codex", model: "gpt-5" });
    expect(omitted).toEqual({ instanceId: "codex", model: "gpt-5" });
    expect("options" in omitted).toBe(false);

    const fromNull = toClosedModelSelection({ instanceId: "codex", model: "gpt-5", options: null });
    expect(fromNull).toEqual({ instanceId: "codex", model: "gpt-5" });
    expect("options" in fromNull).toBe(false);

    const fromEmpty = toClosedModelSelection({ instanceId: "codex", model: "gpt-5", options: [] });
    expect(fromEmpty).toEqual({ instanceId: "codex", model: "gpt-5" });
    expect("options" in fromEmpty).toBe(false);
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
  it("derives monograms from multi-word, single-word, and blank titles", () => {
    expect(deriveProjectMonogram("Goat Desktop")).toBe("GD");
    expect(deriveProjectMonogram("web-app")).toBe("WA");
    expect(deriveProjectMonogram("core_engine/v2")).toBe("CE");
    expect(deriveProjectMonogram("dashboard")).toBe("DA");
    expect(deriveProjectMonogram("x")).toBe("X");
    expect(deriveProjectMonogram("   ")).toBe("P");
    expect(deriveProjectMonogram("")).toBe("P");
  });

  it("validates monogram icons", () => {
    expect(validateProjectIcon({ kind: "monogram", text: "A", color: "blue" })).toBeNull();
    expect(validateProjectIcon({ kind: "monogram", text: "G2", color: "blue" })).toBeNull();
    expect(validateProjectIcon({ kind: "monogram", text: "  ab  ", color: "blue" })).toBeNull();
    expect(validateProjectIcon({ kind: "monogram", text: "e\u0301a", color: "blue" })).toBeNull();

    expect(validateProjectIcon({ kind: "monogram", text: "", color: "blue" })).toBe(
      "Enter 1 or 2 characters for the monogram.",
    );
    expect(validateProjectIcon({ kind: "monogram", text: "   ", color: "blue" })).toBe(
      "Enter 1 or 2 characters for the monogram.",
    );
    expect(validateProjectIcon({ kind: "monogram", text: "ABC", color: "blue" })).toBe(
      "Monogram must be at most 2 characters.",
    );
    expect(validateProjectIcon({ kind: "monogram", text: "-A", color: "blue" })).toBe(
      "Monogram must start with a letter or number.",
    );
    expect(validateProjectIcon({ kind: "monogram", text: "!", color: "blue" })).toBe(
      "Monogram must start with a letter or number.",
    );
    expect(validateProjectIcon({ kind: "monogram", text: "A!", color: "blue" })).toBe(
      "Monogram must start with a letter or number.",
    );
  });

  it("validates emoji icons", () => {
    expect(validateProjectIcon({ kind: "emoji", emoji: "🚀" })).toBeNull();
    expect(validateProjectIcon({ kind: "emoji", emoji: "  🧪  " })).toBeNull();
    expect(validateProjectIcon({ kind: "emoji", emoji: "👨‍👩‍👧‍👦" })).toBeNull();

    expect(validateProjectIcon({ kind: "emoji", emoji: "" })).toBe("Enter an emoji.");
    expect(validateProjectIcon({ kind: "emoji", emoji: "   " })).toBe("Enter an emoji.");
    expect(validateProjectIcon({ kind: "emoji", emoji: "🚀".repeat(17) })).toBe("Emoji is too long.");
  });

  it("validates lucide icons", () => {
    expect(validateProjectIcon({ kind: "lucide", name: "folder", color: "green" })).toBeNull();
    expect(validateProjectIcon({ kind: "lucide", name: "folder-git-2", color: "green" })).toBeNull();
    expect(validateProjectIcon({ kind: "lucide", name: "  code  ", color: "green" })).toBeNull();
    expect(validateProjectIcon({ kind: "lucide", name: "a".repeat(64), color: "green" })).toBeNull();

    expect(validateProjectIcon({ kind: "lucide", name: "", color: "green" })).toBe("Choose or enter an icon name.");
    expect(validateProjectIcon({ kind: "lucide", name: "   ", color: "green" })).toBe("Choose or enter an icon name.");
    expect(validateProjectIcon({ kind: "lucide", name: "Folder", color: "green" })).not.toBeNull();
    expect(validateProjectIcon({ kind: "lucide", name: "folder git", color: "green" })).not.toBeNull();
    expect(validateProjectIcon({ kind: "lucide", name: "-folder", color: "green" })).not.toBeNull();
    expect(validateProjectIcon({ kind: "lucide", name: "folder-", color: "green" })).not.toBeNull();
    expect(validateProjectIcon({ kind: "lucide", name: "folder--git", color: "green" })).not.toBeNull();
    expect(validateProjectIcon({ kind: "lucide", name: "a".repeat(65), color: "green" })).not.toBeNull();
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
    expect(isValidProjectScriptId("test")).toBe(true);
    expect(isValidProjectScriptId("dev-server-2")).toBe(true);
    expect(isValidProjectScriptId("a".repeat(MAX_SCRIPT_ID_LENGTH))).toBe(true);

    expect(isValidProjectScriptId("")).toBe(false);
    expect(isValidProjectScriptId("-dev")).toBe(false);
    expect(isValidProjectScriptId("Dev")).toBe(false);
    expect(isValidProjectScriptId("dev_server")).toBe(false);
    expect(isValidProjectScriptId("dev server")).toBe(false);
    expect(isValidProjectScriptId("a".repeat(MAX_SCRIPT_ID_LENGTH + 1))).toBe(false);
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
  it("returns an empty array when no flags or preview are enabled", () => {
    expect(scriptBadgeLabels(makeScript({ id: "plain", name: "Plain" }))).toEqual([]);
  });

  it("reflects each active flag and variant accurately", () => {
    expect(
      scriptBadgeLabels(
        makeScript({
          id: "async-setup",
          name: "Setup",
          runOnWorktreeCreate: true,
        }),
      ),
    ).toEqual(["Worktree setup"]);

    expect(
      scriptBadgeLabels(
        makeScript({
          id: "sync-setup",
          name: "Setup",
          runOnWorktreeCreate: true,
          async: false,
          runOnSettle: true,
          stopOnSettle: true,
          runAsCheck: true,
          previewUrl: "http://localhost:3000",
        }),
      ),
    ).toEqual(["Worktree setup (waits)", "On settle", "Stop on settle", "Check", "Preview"]);

    expect(
      scriptBadgeLabels(
        makeScript({
          id: "shared-preview",
          name: "Check + Preview",
          runAsCheck: true,
          checkInSharedCheckout: true,
          previewUrl: "http://localhost:3000",
          autoOpenPreview: true,
        }),
      ),
    ).toEqual(["Check (shared + worktree)", "Preview (auto-open)"]);
  });
});

describe("Projects settings static token hygiene", () => {
  function stripCommentsAndVarFallbacks(source: string): string {
    return source
      .replace(/\/\*[\s\S]*?\*\//g, "")
      .split("\n")
      .filter((line) => !line.trim().startsWith("//"))
      .join("\n")
      .replace(/var\(--goat2-[^)]+\)/g, "");
  }

  it("leaves zero raw #hex literals across all files in settings/projects/", () => {
    const projectsDir = path.join(import.meta.dirname, "projects");
    const files = fs
      .readdirSync(projectsDir)
      .filter((entry) => entry.endsWith(".ts") || entry.endsWith(".tsx"))
      .sort();

    expect(files.length).toBeGreaterThan(0);

    for (const fileName of files) {
      const source = fs.readFileSync(path.join(projectsDir, fileName), "utf8");
      const cleaned = stripCommentsAndVarFallbacks(source);
      const rawHexes = cleaned.match(/#[0-9a-fA-F]{3,8}\b/g);
      expect(rawHexes, `settings/projects/${fileName} contains raw hex literals: ${rawHexes?.join(", ")}`).toBeNull();
    }
  });
});
