import { describe, expect, it } from "vite-plus/test";
import { clientRpcRequiredScopes, CLIENT_GUARDED_RPC_SCOPES } from "./clientRpcPermissions.ts";
import { WS_METHODS } from "./rpc.ts";
import { ORCHESTRATION_V2_WS_METHODS } from "./orchestrationV2.ts";

it("requires operate permission for every speech stream operation", () => {
  for (const method of [
    "speech.stream.start",
    "speech.stream.feed",
    "speech.stream.finish",
    "speech.stream.cancel",
    "speech.stream.events",
  ]) {
    expect(clientRpcRequiredScopes(method, {})).toEqual(["orchestration:operate"]);
  }
});

it("guards bot task lookup and search with read while preserving existing task permissions", () => {
  for (const method of ["channel.getBotTask", "channel.searchBotTasks"] as const)
    expect(clientRpcRequiredScopes(method, {})).toEqual(["orchestration:read"]);
  expect(clientRpcRequiredScopes("channel.getTask", {})).toEqual([]);
  expect(clientRpcRequiredScopes("channel.updateTaskView", {})).toEqual(["orchestration:operate"]);
  expect(clientRpcRequiredScopes("channel.retryTask", {})).toEqual(["orchestration:operate"]);
});

it("requires orchestration operate to snooze or unsnooze a bot task", () => {
  for (const method of ["channel.bot_task_snooze", "channel.bot_task_unsnooze"] as const) {
    expect(clientRpcRequiredScopes(method, {})).toEqual(["orchestration:operate"]);
  }
});

it("requires orchestration read for native child work", () => {
  expect(clientRpcRequiredScopes(ORCHESTRATION_V2_WS_METHODS.getNativeChildWork, {})).toEqual([
    "orchestration:read",
  ]);
});

it("requires environment maintenance authority for storage item deletion", () => {
  expect(clientRpcRequiredScopes(WS_METHODS.serverGetStorageUsage, {})).not.toContain(
    "environment:maintain",
  );
  expect(clientRpcRequiredScopes(WS_METHODS.serverCleanUpStorageItems, {})).toEqual([
    "environment:maintain",
  ]);
});

it("lets readers follow computer use status without granting control", () => {
  expect(clientRpcRequiredScopes(WS_METHODS.computerUseStatusChanges, {})).toEqual([
    "orchestration:read",
  ]);
  for (const method of [
    WS_METHODS.computerUseStop,
    WS_METHODS.computerUseStopAll,
    WS_METHODS.computerUseResume,
  ])
    expect(clientRpcRequiredScopes(method, {})).toEqual(["orchestration:operate"]);
});

it("requires settings authority to remove a computer-use allowed app", () => {
  expect(
    clientRpcRequiredScopes(WS_METHODS.computerUseRemoveAllowedApp, { app: "com.example.Editor" }),
  ).toEqual(["settings:write"]);
});
it("a desktop window's live picture needs the same read grant as a browser tab's stream", () => {
  expect(clientRpcRequiredScopes(WS_METHODS.previewSessionsFrames, {})).toEqual([
    "orchestration:read",
  ]);
});
describe("memory client guards", () => {
  it("GOAT Bot's open asks need the orchestration read grant the server checks", () => {
    expect(clientRpcRequiredScopes("channel.listBotAttention", {})).toEqual(["orchestration:read"]);
    expect(clientRpcRequiredScopes("channel.listOpenAsks", {})).toEqual(["orchestration:read"]);
    expect(clientRpcRequiredScopes("channel.subscribeTaskChanges", {})).toEqual([
      "orchestration:read",
    ]);
  });

  it("GOAT Bot's notes need the memory read grant before the client asks", () => {
    expect(clientRpcRequiredScopes("channel.importBotPackage", {})).toEqual(["settings:write"]);
    expect(clientRpcRequiredScopes("channel.listBotNotes", {})).toEqual(["memory:read"]);
  });

  it("GOAT Bot's Library needs the filesystem read grant before the client asks", () => {
    expect(clientRpcRequiredScopes("channel.listBotArtifacts", {})).toEqual(["filesystem:read"]);
    expect(clientRpcRequiredScopes("channel.readBotArtifact", { relativePath: "a" })).toEqual([
      "filesystem:read",
    ]);
  });

  it("requires memory grants for site note reads and changes", () => {
    expect(clientRpcRequiredScopes("siteNotes.list", {})).toEqual(["memory:read"]);
    for (const method of ["siteNotes.write", "siteNotes.delete", "siteNotes.restoreSeed"] as const)
      expect(clientRpcRequiredScopes(method, {})).toEqual(["memory:write"]);
  });
  it("guards memory mutations and suggestion reads", () => {
    expect(clientRpcRequiredScopes(WS_METHODS.memorySuggestionsList, {})).toEqual(["memory:read"]);
    for (const method of [
      WS_METHODS.memoryUpsert,
      WS_METHODS.memoryForget,
      WS_METHODS.memoryRevertResolution,
      WS_METHODS.memorySuggestionsAccept,
      WS_METHODS.memorySuggestionsDismiss,
    ])
      expect(clientRpcRequiredScopes(method, {})).toEqual(["memory:write"]);
  });
  it("requires memory write and filesystem read for provider import", () =>
    expect(clientRpcRequiredScopes(WS_METHODS.memoryImportProvider, {})).toEqual([
      "memory:write",
      "filesystem:read",
    ]));
  it.each(["codexBaseline", "compareCodex"])(
    "requires memory read for the %s import action",
    (action) => {
      expect(clientRpcRequiredScopes(WS_METHODS.memoryImportProvider, { action })).toEqual([
        "memory:read",
        "memory:write",
        "filesystem:read",
      ]);
    },
  );
  it("disables cloud machine changes without settings write and leaves listing to the server", () => {
    expect(clientRpcRequiredScopes(WS_METHODS.cloudMachinesList, {})).toEqual([]);
    for (const method of [
      WS_METHODS.cloudMachinesConfigure,
      WS_METHODS.cloudMachinesCreate,
      WS_METHODS.cloudMachinesResume,
      WS_METHODS.cloudMachinesDelete,
      WS_METHODS.cloudMachinesEnsureReady,
    ])
      expect(clientRpcRequiredScopes(method, {}), method).toEqual(["settings:write"]);
  });
  it("guards hub settings update with settings write", () => {
    for (const method of [WS_METHODS.memoryHubSettingsGet, WS_METHODS.memoryHubSettingsUpdate])
      expect(clientRpcRequiredScopes(method, {})).toEqual(["settings:write"]);
  });
  it("keeps reading a secret reference from clients that cannot write settings", () => {
    expect(clientRpcRequiredScopes(WS_METHODS.serverCheckSecretSource, {})).toEqual([
      "settings:write",
    ]);
  });
  it("lets readers list and check hub nodes but needs settings write to change them", () => {
    for (const method of [
      WS_METHODS.hubNodesList,
      WS_METHODS.hubNodesSubscribe,
      WS_METHODS.hubNodesCheck,
    ])
      expect(clientRpcRequiredScopes(method, {}), method).toEqual(["orchestration:read"]);
    for (const method of [
      WS_METHODS.hubNodesAdd,
      WS_METHODS.hubNodesRemove,
      WS_METHODS.hubNodesImport,
      WS_METHODS.hubNodesDismissNotice,
    ])
      expect(clientRpcRequiredScopes(method, {}), method).toEqual(["settings:write"]);
  });
  it("leaves existing compound guards unchanged", () => {
    expect(clientRpcRequiredScopes(WS_METHODS.sshWorkspaceLaunch, {})).toEqual([
      "source-control:write",
      "orchestration:operate",
    ]);
    expect(
      clientRpcRequiredScopes(WS_METHODS.gitPreparePullRequestThread, {
        mode: "worktree",
        cwd: "scratch",
        reference: "1",
        threadId: "t",
      }),
    ).toEqual(["source-control:write", "orchestration:operate"]);
  });
  it("requires explicit transcript permission for readSource and guards bindings", () => {
    expect(clientRpcRequiredScopes(WS_METHODS.memoryThreadPreference, {})).toEqual([
      "memory:read",
      "orchestration:read",
    ]);
    expect(Object.hasOwn(CLIENT_GUARDED_RPC_SCOPES, WS_METHODS.memoryReadSource)).toBe(true);
    expect(clientRpcRequiredScopes(WS_METHODS.memoryReadSource, {})).toEqual([
      "memory:read",
      "orchestration:read",
    ]);
    for (const method of [
      WS_METHODS.memoryProjectBindingGet,
      WS_METHODS.memoryProjectBindingUpdate,
    ])
      expect(clientRpcRequiredScopes(method, {})).toEqual(["memory:write"]);
  });
});
it("binding get and update require memory write", () => {
  for (const method of [WS_METHODS.memoryProjectBindingGet, WS_METHODS.memoryProjectBindingUpdate])
    expect(clientRpcRequiredScopes(method, {})).toEqual(["memory:write"]);
});
it("source read needs explicit thread read", () =>
  expect(clientRpcRequiredScopes(WS_METHODS.memoryReadSource, {})).toEqual([
    "memory:read",
    "orchestration:read",
  ]));
it("memory write never implies source read", () => {
  expect(clientRpcRequiredScopes(WS_METHODS.memoryUpsert, {})).not.toContain("orchestration:read");
  expect(clientRpcRequiredScopes(WS_METHODS.memoryReadSource, {})).not.toContain("memory:write");
});

it("registers every core read and owner policy administration guard", () => {
  for (const method of [
    WS_METHODS.memorySearch,
    WS_METHODS.memoryList,
    WS_METHODS.memoryRead,
    WS_METHODS.memoryHistory,
    WS_METHODS.memoryChanges,
    WS_METHODS.memorySyncStatus,
    WS_METHODS.memoryHubDiagnostics,
  ]) {
    expect(CLIENT_GUARDED_RPC_SCOPES[method]).toBe("memory:read");
    expect(clientRpcRequiredScopes(method, {})).toEqual(["memory:read"]);
  }
  for (const method of [
    WS_METHODS.memoryOwnerSourceReadPolicyGet,
    WS_METHODS.memoryOwnerSourceReadPolicyUpdate,
  ])
    expect(clientRpcRequiredScopes(method, {})).toEqual(["settings:write"]);
});

it("human handoff and secret answers require orchestration operation permission", () => {
  for (const method of [
    WS_METHODS.handoffsOpen,
    WS_METHODS.handoffsRespond,
    WS_METHODS.secretsAnswerRequest,
  ]) {
    expect(clientRpcRequiredScopes(method, {})).toEqual(["orchestration:operate"]);
  }
});

it("report retry reset is Settings-only", () =>
  expect(clientRpcRequiredScopes(WS_METHODS.memoryResetReportAttempts, {})).toEqual([
    "settings:write",
  ]));

it("hub reconcile requires Settings authority", () => {
  expect(clientRpcRequiredScopes(WS_METHODS.memoryHubReconcile, {})).toEqual(["settings:write"]);
});

it("SSH setup separates read, settings and runtime-maintenance authority", () => {
  for (const method of [
    WS_METHODS.sshHostProbe,
    WS_METHODS.sshHostPreflight,
    WS_METHODS.sshHostTrust,
    WS_METHODS.sshHostForget,
  ])
    expect(clientRpcRequiredScopes(method, {})).toEqual(["settings:write"]);
  expect(clientRpcRequiredScopes(WS_METHODS.sshHostPrepare, {})).toEqual(["environment:maintain"]);
  for (const method of [WS_METHODS.sshHostStatus, WS_METHODS.sshHostHandoffProgress])
    expect(clientRpcRequiredScopes(method, {})).toEqual(["orchestration:read"]);
  expect(clientRpcRequiredScopes(WS_METHODS.handoffsRespond, {})).toEqual([
    "orchestration:operate",
  ]);
});

it("decision reads and mutations carry environment scopes", () => {
  for (const method of [WS_METHODS.decisionList, WS_METHODS.decisionGet])
    expect(clientRpcRequiredScopes(method, {})).toEqual(["orchestration:read"]);
  for (const method of [
    WS_METHODS.decisionRequest,
    WS_METHODS.decisionAnswer,
    WS_METHODS.decisionWithdraw,
  ])
    expect(clientRpcRequiredScopes(method, {})).toEqual(["orchestration:operate"]);
});

it("hub device verify, membership changes and Child setup need orchestration:operate", () => {
  for (const method of [
    WS_METHODS.hubDeviceVerify,
    WS_METHODS.hubDeviceJoin,
    WS_METHODS.hubDeviceLeave,
    WS_METHODS.hubDeviceRepair,
    WS_METHODS.hubDeviceSetup,
  ])
    expect(clientRpcRequiredScopes(method, {})).toEqual(["orchestration:operate"]);
});

it("OpenCodex sync needs the same environment:maintain grant as its update check", () => {
  for (const method of [
    WS_METHODS.serverCheckOpenCodexUpdate,
    WS_METHODS.serverPlanOpenCodexSync,
    WS_METHODS.serverSyncOpenCodex,
    WS_METHODS.serverSubscribeOpenCodexSync,
  ])
    expect(clientRpcRequiredScopes(method, {})).toEqual(["environment:maintain"]);
});

it("note mutations require orchestration operation permission", () => {
  for (const method of [
    WS_METHODS.notesWrite,
    WS_METHODS.notesUpdate,
    WS_METHODS.notesMove,
    WS_METHODS.notesDelete,
    WS_METHODS.notesStartWork,
  ])
    expect(clientRpcRequiredScopes(method, {})).toEqual(["orchestration:operate"]);
});

it("guards standing consent without changing provider-only permissions", () => {
  expect(clientRpcRequiredScopes(WS_METHODS.serverUpdateSettings, undefined)).toEqual([
    "settings:write",
  ]);
  expect(
    clientRpcRequiredScopes(WS_METHODS.serverUpdateSettings, {
      patch: { hub: { connectDevicesHubProxy: true } },
    }),
  ).toEqual(["settings:write"]);
  expect(
    clientRpcRequiredScopes(WS_METHODS.serverUpdateSettings, { patch: { providerInstances: {} } }),
  ).toEqual(["providers:manage"]);
  expect(
    clientRpcRequiredScopes(WS_METHODS.serverUpdateSettings, {
      patch: { providerInstances: {}, hub: { enabled: false } },
    }),
  ).toEqual(["settings:write", "providers:manage"]);
  const providerInstanceMutation = { operation: "remove", instanceId: "codex_work" };
  expect(
    clientRpcRequiredScopes(WS_METHODS.serverUpdateSettings, {
      patch: {},
      providerInstanceMutation,
    }),
  ).toEqual(["providers:manage"]);
  expect(
    clientRpcRequiredScopes(WS_METHODS.serverUpdateSettings, {
      patch: { hub: { connectDevicesHubProxy: true } },
      providerInstanceMutation,
    }),
  ).toEqual(["settings:write", "providers:manage"]);
});

it("guards computer use history with thread read authority", () => {
  expect(clientRpcRequiredScopes(WS_METHODS.computerUseHistory, {})).toEqual([
    "orchestration:read",
  ]);
});

it("requires settings authority only when a person widens browser access", () => {
  expect(clientRpcRequiredScopes(WS_METHODS.browserClaimsClaim, {})).toEqual([
    "orchestration:operate",
    "settings:write",
  ]);
  expect(
    clientRpcRequiredScopes(WS_METHODS.browserClaimsAnswer, { claimId: "claim:1", approved: true }),
  ).toEqual(["orchestration:operate", "settings:write"]);
  expect(
    clientRpcRequiredScopes(WS_METHODS.browserClaimsAnswer, {
      claimId: "claim:1",
      approved: false,
    }),
  ).toEqual(["orchestration:operate"]);
  for (const method of [WS_METHODS.browserClaimsRevoke, WS_METHODS.browserClaimsEnd])
    expect(clientRpcRequiredScopes(method, {})).toEqual(["orchestration:operate"]);
  expect(clientRpcRequiredScopes(WS_METHODS.browserClaimsWindows, {})).toEqual([
    "orchestration:operate",
  ]);
  expect(clientRpcRequiredScopes(WS_METHODS.browserClaimsList, {})).toEqual(["orchestration:read"]);
  expect(clientRpcRequiredScopes(WS_METHODS.browserClaimsSubscribe, {})).toEqual([
    "orchestration:read",
  ]);
});
it("forking a thread needs the operate grant the server checks", () => {
  expect(clientRpcRequiredScopes(ORCHESTRATION_V2_WS_METHODS.forkThread, {})).toEqual([
    "orchestration:operate",
  ]);
});

it("requires environment maintenance authority to stage a server update", () => {
  for (const method of [WS_METHODS.serverUpdateServer, WS_METHODS.serverUpdateServerWithProgress]) {
    expect(clientRpcRequiredScopes(method, { stageOnly: true })).toEqual(["environment:maintain"]);
  }
});

it("guards webhook test, replay and rotation, and leaves delivery reads open like listing routines", () => {
  for (const method of [
    WS_METHODS.scheduledTasksList,
    WS_METHODS.scheduledTasksListWebhookDeliveries,
    WS_METHODS.scheduledTasksGetWebhookDelivery,
  ]) {
    expect(clientRpcRequiredScopes(method, {}), method).toEqual([]);
  }
  for (const method of [
    WS_METHODS.scheduledTasksRotateWebhookToken,
    WS_METHODS.scheduledTasksTestWebhook,
    WS_METHODS.scheduledTasksReplayWebhookDelivery,
  ]) {
    expect(clientRpcRequiredScopes(method, {}), method).toEqual(["orchestration:operate"]);
  }
});

it("requires operate permission only for app event tests", () => {
  expect(clientRpcRequiredScopes(WS_METHODS.scheduledTasksTestAppEvent, {})).toEqual([
    "orchestration:operate",
  ]);
  expect(clientRpcRequiredScopes(WS_METHODS.scheduledTasksListAppEventCatalog, {})).toEqual([]);
  expect(clientRpcRequiredScopes(WS_METHODS.scheduledTasksListAppEventAttempts, {})).toEqual([]);
});
