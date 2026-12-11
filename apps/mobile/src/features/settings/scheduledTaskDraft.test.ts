import { describe, expect, it } from "vite-plus/test";
import {
  DEFAULT_SERVER_SETTINGS,
  type ServerConfig,
  ProviderDriverKind,
  ProviderInstanceId,
  ProjectId,
  type ScheduledTask,
  ScheduledTaskId,
  ThreadId,
} from "@goat2/contracts";
import {
  scheduledTaskDefaultModel,
  DEFAULT_SCHEDULE,
  scheduleDraftForTask,
  scheduleFromDraft,
  editDraft,
  createDraft,
  hasScheduledTaskDraftChanges,
  scheduledTaskContextFields,
  offersImportantUpdates,
  withProject,
  withThreadMode,
} from "./scheduledTaskDraft";

describe("scheduleDraftForTask", () => {
  it("opens legacy sub-minute schedules at the writable minimum", () => {
    const draft = scheduleDraftForTask({ schedule: { type: "interval", everyMs: 30_000 } });
    expect(draft.intervalMinutes).toBe("1");
    expect(scheduleFromDraft(draft)).toEqual({ type: "interval", everyMs: 60_000 });
  });

  it("round-trips dedupe settings and rejects invalid windows", () => {
    const dedupe = {
      replayKey: "{{headers.delivery-id}}",
      coalesceKey: "{{body.id}}",
      coalesceWindowSeconds: 3600,
    };
    const draft = scheduleDraftForTask({ schedule: { type: "webhook", signature: null, dedupe } });
    expect(scheduleFromDraft(draft)).toMatchObject({ dedupe });
    expect(
      scheduleFromDraft({
        ...draft,
        replayKey: " \n ",
        coalesceKey: " \t ",
        coalesceWindowSeconds: "",
      }),
    ).toMatchObject({ dedupe: {} });
    expect(
      scheduleFromDraft({
        ...draft,
        replayKey: `  ${dedupe.replayKey}  `,
        coalesceKey: `\t${dedupe.coalesceKey}\n`,
      }),
    ).toMatchObject({ dedupe });
    expect(
      scheduleFromDraft({ ...draft, replayKey: "", coalesceKey: "", coalesceWindowSeconds: "" }),
    ).toMatchObject({ dedupe: {} });
    for (const coalesceWindowSeconds of ["9", "3601", "1.5", "abc"]) {
      expect(scheduleFromDraft({ ...draft, coalesceWindowSeconds })).toBeNull();
    }
  });

  it("keeps a webhook signature on save without sending a secret", () => {
    const signature = {
      header: "x-hub-signature-256",
      encoding: "hex" as const,
      prefix: "sha256=",
    };
    const saved = scheduleFromDraft(
      scheduleDraftForTask({ schedule: { type: "webhook", signature } }),
    );
    expect(saved).toEqual({ type: "webhook", signature, maxDeliveryAgeMinutes: null, dedupe: {} });
    expect(saved?.type === "webhook" && saved.signature && "secret" in saved.signature).toBe(false);
  });

  it("round-trips webhook filters and refuses an invalid one", () => {
    const filters = [
      { path: "headers.x-github-event", op: "equals", value: "pull_request" },
      { path: "body.label.name", op: "in", value: ["needs review", "agent:fix"] },
    ] as const;
    const draft = scheduleDraftForTask({ schedule: { type: "webhook", signature: null, filters } });
    // Untouched rows are left out, so the server keeps whatever is stored now.
    expect(scheduleFromDraft(draft)).not.toHaveProperty("filters");
    expect(scheduleFromDraft({ ...draft, filters: [] })).toMatchObject({ filters: [] });
    expect(scheduleFromDraft({ ...draft, filters: draft.filters.slice(1) })).toMatchObject({
      filters: filters.slice(1),
    });
    expect(
      scheduleFromDraft({ ...draft, filters: [{ id: "f1", path: "", op: "exists", value: "" }] }),
    ).toBeNull();
  });
});

describe("scheduleFromDraft", () => {
  it("rejects an empty day selection rather than silently scheduling every day", () => {
    expect(scheduleFromDraft({ ...DEFAULT_SCHEDULE, weekdays: [] })).toBeNull();
  });

  it.each([
    ["1.5", 90_000],
    ["2,5", 150_000],
    [" 2,5 ", 150_000],
    [String(60_001 / 60_000), 60_001],
  ])("preserves a valid %s minute interval when saving", (intervalMinutes, everyMs) => {
    expect(scheduleFromDraft({ ...DEFAULT_SCHEDULE, mode: "interval", intervalMinutes })).toEqual({
      type: "interval",
      everyMs,
    });
  });

  it.each(["0,5", "2,5,0", "Infinity", "150119987580", ""])(
    "rejects invalid interval minutes: %s",
    (intervalMinutes) => {
      expect(
        scheduleFromDraft({ ...DEFAULT_SCHEDULE, mode: "interval", intervalMinutes }),
      ).toBeNull();
    },
  );
});

describe("scheduled task model defaults", () => {
  const instanceId = ProviderInstanceId.make("codex");
  const projectId = ProjectId.make("project");
  const environmentSelection = {
    instanceId,
    model: "environment-model",
    options: [{ id: "reasoning", value: "high" }],
  };
  const projectSelection = { instanceId, model: "project-model" };
  const config = {
    settings: { ...DEFAULT_SERVER_SETTINGS, defaultModelSelection: environmentSelection },
    providers: [
      {
        instanceId,
        driver: "codex",
        displayName: "Codex",
        enabled: true,
        installed: true,
        status: "ready",
        auth: { status: "authenticated" },
        models: [
          { slug: "first-model", name: "First", isCustom: false, capabilities: null },
          {
            slug: "catalog-default",
            name: "Default",
            isDefault: true,
            isCustom: false,
            capabilities: null,
          },
          { slug: "environment-model", name: "Environment", isCustom: false, capabilities: null },
          { slug: "project-model", name: "Project", isCustom: false, capabilities: null },
        ],
      },
    ],
  } as unknown as ServerConfig;
  const resolve = scheduledTaskDefaultModel;
  it("prefers the project's configured model", () => {
    expect(resolve(config, { id: projectId, defaultModelSelection: projectSelection })).toEqual(
      projectSelection,
    );
    expect(
      resolve(
        {
          ...config,
          settings: {
            ...config.settings,
            projectSettingsOverrides: {
              [projectId]: { defaultModelSelection: projectSelection },
            },
          },
        },
        { id: projectId },
      ),
    ).toEqual(projectSelection);
  });
  it("uses the advertised default instead of catalog order when no default is configured", () => {
    expect(
      resolve({ ...config, settings: { ...config.settings, defaultModelSelection: null } }, null),
    ).toEqual({ instanceId, model: "catalog-default" });
  });
  it("falls back to the environment default when the project provider is unavailable", () => {
    expect(
      resolve(config, {
        id: projectId,
        defaultModelSelection: {
          instanceId: ProviderInstanceId.make("unavailable"),
          model: "missing",
        },
      }),
    ).toEqual(environmentSelection);
  });
  it("does not choose an implicit model on a disabled provider", () => {
    expect(
      resolve(
        {
          ...config,
          settings: {
            ...config.settings,
            providerInstances: {
              [instanceId]: { driver: ProviderDriverKind.make("codex"), enabled: false },
            },
          },
          providers: config.providers.map((provider) => ({ ...provider, enabled: false })),
        },
        null,
      ),
    ).toBeNull();
  });
});

it("rejects dedupe keys without valid request placeholders", () => {
  expect(
    scheduleFromDraft({ ...DEFAULT_SCHEDULE, mode: "webhook", replayKey: "literal" }),
  ).toBeNull();
  expect(
    scheduleFromDraft({ ...DEFAULT_SCHEDULE, mode: "webhook", coalesceKey: "{{body.bad" }),
  ).toBeNull();
});

it("arms discard confirmation for a notification-only edit", () => {
  const initial = createDraft(null, null);
  expect(
    hasScheduledTaskDraftChanges(initial, { ...initial, notificationPolicy: "failed_runs_only" }),
  ).toBe(true);
});

it("reopens notification policy without losing future values or old-host defaults", () => {
  const task: ScheduledTask = {
    id: ScheduledTaskId.make("task"),
    title: "Synthetic",
    prompt: "Synthetic",
    enabled: false,
    schedule: { type: "interval", everyMs: 60000 },
    projectId: ProjectId.make("project"),
    threadId: null,
    workspaceStrategy: { type: "root" },
    modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "model" },
    runtimeMode: "full-access",
    interactionMode: "default",
    createdBy: "user",
    creationSource: "web",
    createdAt: "2026-10-15T00:00:00.000Z",
    updatedAt: "2026-10-15T00:00:00.000Z",
    nextRunAt: null,
    lastRunAt: null,
    lastRunStatus: "never",
    lastRunError: null,
    runCount: 0,
  };
  expect(editDraft(task).notificationPolicy).toBe("all_runs");
  expect(editDraft({ ...task, notificationPolicy: "future" }).notificationPolicy).toBe("future");
});
const routine = (overrides: Partial<ScheduledTask> = {}): ScheduledTask => ({
  id: ScheduledTaskId.make("goat-bot-check-in:bot"),
  title: "Check in",
  prompt: "Look over my GOAT Bot tasks.",
  enabled: true,
  schedule: { type: "interval", everyMs: 3_600_000 },
  projectId: ProjectId.make("removed-project"),
  threadId: null,
  workspaceStrategy: { type: "existing_worktree", worktreePath: "/checkouts/bot" },
  modelSelection: { instanceId: ProviderInstanceId.make("replay"), model: "write-approval" },
  runtimeMode: "approval-required",
  interactionMode: "default",
  createdBy: "user",
  creationSource: "web",
  createdAt: "2026-11-07T00:00:00.000Z",
  updatedAt: "2026-11-07T00:00:00.000Z",
  nextRunAt: null,
  lastRunAt: null,
  lastRunStatus: "never",
  lastRunError: null,
  runCount: 0,
  ...overrides,
});

describe("scheduledTaskContextFields", () => {
  it("saves a GOAT Bot routine's stored project, model and workspace without asking for them", () => {
    const task = routine({ goatBotRoutine: true });
    const draft = { ...editDraft(task), projectId: null, modelSelection: null, checkoutPath: "" };
    expect(scheduledTaskContextFields(draft, [])).toEqual({
      kind: "fields",
      projectId: task.projectId,
      modelSelection: task.modelSelection,
      workspaceStrategy: task.workspaceStrategy,
    });
  });

  it("still asks an ordinary task for a project, model and checkout it can use", () => {
    const task = routine();
    const available = [ProjectId.make("project")];
    expect(scheduledTaskContextFields(editDraft(task), available)).toEqual({
      kind: "project_unavailable",
    });
    expect(scheduledTaskContextFields({ ...editDraft(task), projectId: null }, available)).toEqual({
      kind: "incomplete",
    });
    expect(
      scheduledTaskContextFields(
        { ...editDraft(task), projectId: available[0] ?? null, checkoutPath: " " },
        available,
      ),
    ).toEqual({ kind: "incomplete" });
    expect(
      scheduledTaskContextFields(
        { ...editDraft(task), projectId: available[0] ?? null, workspace: "root" },
        available,
      ),
    ).toEqual({
      kind: "fields",
      projectId: available[0],
      modelSelection: task.modelSelection,
      workspaceStrategy: { type: "root" },
    });
  });
});

it("leaving the thread drops Important updates, which needs one, and says so", () => {
  const bound = editDraft(
    routine({
      threadId: ThreadId.make("bound"),
      threadMode: "continue",
      notificationPolicy: "important_updates",
    }),
  );
  expect(offersImportantUpdates(bound)).toBe(true);
  const unbound = withThreadMode(bound, "new_thread");
  expect(unbound).toMatchObject({
    threadMode: "new_thread",
    notificationPolicy: "all_runs",
    notificationPolicyReset: true,
  });
  expect(offersImportantUpdates(unbound)).toBe(false);
  expect(withThreadMode(bound, "fresh_session")).toMatchObject({
    threadMode: "fresh_session",
    notificationPolicy: "important_updates",
  });
  expect(offersImportantUpdates(editDraft(routine()))).toBe(false);
});

it("clears the old project's base branch and checkout when the project changes", () => {
  const other = ProjectId.make("other");
  const worktree = editDraft(
    routine({
      workspaceStrategy: { type: "worktree", baseRef: "release", startFromOrigin: false },
    }),
  );
  expect(withProject(worktree, ProjectId.make("removed-project"))).toBe(worktree);
  expect(withProject(worktree, other)).toMatchObject({
    projectId: other,
    workspace: "worktree",
    baseRef: "",
    startFromOrigin: false,
  });
  const checkout = editDraft(
    routine({
      workspaceStrategy: { type: "existing_worktree", worktreePath: "/work/project-a" },
    }),
  );
  expect(withProject(checkout, other)).toMatchObject({
    workspace: "existing_worktree",
    checkoutPath: "",
  });
});
