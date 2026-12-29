import { describe, expect, it } from "vite-plus/test";
import * as Schema from "effect/Schema";
import * as M from "./index.ts";
const id = (n = 1) => `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`;
const now = "2026-10-14T00:00:00.000Z";
const thread = { environmentId: "env", threadId: "thread" };
const watermark = { fromEventId: "e1", toEventId: "e2", throughSequence: 2 };
const selection = {
  instanceId: "codex",
  model: "alias",
  options: [
    { id: "effort", value: "high" },
    { id: "flag", value: false },
  ],
};
const payload = {
  text: "Synthetic memory",
  evidence: [{ origin: "user", messageIds: [] }],
  derivedFromMemoryRevisions: [],
};
const revision = {
  memorySpaceId: id(),
  memoryId: id(2),
  revisionId: id(3),
  operationId: id(4),
  parents: [],
  scope: { kind: "user" },
  payloadRef: id(3),
  assertionKind: "fact",
  provenance: { environmentId: "env" },
  createdAtUtc: now,
};
const tombstone = {
  memorySpaceId: id(),
  memoryId: id(2),
  deleteOperationId: id(4),
  deletingEnvironmentId: "env",
  deletedAtUtc: now,
  suppressedSourceKeys: [],
  suppressedContent: [],
  sourceExclusions: [],
};
const operation = {
  protocolVersion: 1,
  operationId: id(4),
  memorySpaceId: id(),
  originEnvironmentId: "env",
  memoryId: id(2),
  expectedHeads: [],
  kind: "upsert",
  revision,
  payload,
};
function decode<S extends Schema.Top>(schema: S, value: unknown): S["Type"] {
  return Schema.decodeUnknownSync(schema as S & Schema.ConstraintDecoder<unknown>)(value);
}
function round<S extends Schema.Top>(schema: S, value: unknown) {
  const typed = decode(schema, value);
  const json = Schema.encodeSync(
    Schema.fromJsonString(schema as S & Schema.ConstraintEncoder<unknown>),
  )(typed);
  expect(decode(Schema.fromJsonString(schema), json)).toEqual(typed);
  return typed;
}
function rejects<S extends Schema.Top>(schema: S, value: unknown) {
  expect(() => decode(schema, value)).toThrow();
}
describe("memory canonical contracts", () => {
  it("binds closed lineage in both canonical encodings without changing field-absent bytes", () => {
    const plain = decode(M.MemoryOperation, operation);
    const closed = decode(M.MemoryOperation, { ...operation, closedLineage: true });
    const legacyBytes =
      '{"protocolVersion":1,"operationId":"' +
      id(4) +
      '","memorySpaceId":"' +
      id() +
      '","originEnvironmentId":"env","memoryId":"' +
      id(2) +
      '","expectedHeads":[],"kind":"upsert","revision":' +
      JSON.stringify(revision);
    expect(M.encodeMemoryOperation(plain)).toBe(
      legacyBytes + ',"payload":' + JSON.stringify(payload) + "}",
    );
    expect(M.encodeMemoryEventMetadata(plain)).toBe(legacyBytes + "}");
    expect(M.encodeMemoryOperation(closed)).not.toBe(M.encodeMemoryOperation(plain));
    expect(M.decodeMemoryOperation(M.encodeMemoryOperation(closed))).toEqual(closed);
    expect(JSON.parse(M.encodeMemoryEventMetadata(closed))).toEqual({
      ...JSON.parse(M.encodeMemoryEventMetadata(plain)),
      closedLineage: true,
    });
  });
  it("rejects fact without non-model evidence", () => {
    rejects(M.MemoryOperation, {
      ...operation,
      payload: { ...payload, evidence: [{ origin: "model", messageIds: [] }] },
    });
    round(M.MemoryOperation, {
      ...operation,
      revision: { ...revision, assertionKind: "inference" },
      payload: { ...payload, evidence: [{ origin: "model", messageIds: [] }] },
    });
  });
  it("rejects mismatched ids self parents and duplicate heads", () => {
    rejects(M.MemoryOperation, { ...operation, memoryId: id(9) });
    rejects(M.MemoryRevision, { ...revision, parents: [id(3)] });
    rejects(M.MemoryOperation, { ...operation, expectedHeads: [id(5), id(5)] });
  });
  it("rejects unsupported protocol and unknown fields", () => {
    rejects(M.MemoryOperation, { ...operation, protocolVersion: 2 });
    rejects(M.MemoryOperation, { ...operation, credential: "synthetic" });
    rejects(M.MemoryOperation, { ...operation, payload: { ...payload, credential: "synthetic" } });
  });
  it("rejects excess fields on default decode encode and make paths", () => {
    for (const [schema, raw] of [
      [M.MemoryModelSelection, { ...selection, extra: true }],
      [M.MemoryModelSelection, { ...selection, options: [{ id: "x", value: false, extra: true }] }],
      [
        M.MemoryImportProviderInput,
        { memorySpaceId: id(), action: "discover", format: "codex", path: "/private" },
      ],
      [M.MemoryHubSettings, { mode: "disabled", endpoint: "https://old.invalid" }],
      [
        M.MemoryChangeSignal,
        { kind: "reset", memorySpaceId: id(), projectionWatermark: 1, text: "private" },
      ],
    ] as const) {
      rejects(schema, raw);
      expect(() => Schema.encodeUnknownSync(schema)(raw)).toThrow();
      expect(() => Schema.decodeSync(Schema.toCodecJson(schema))(raw)).toThrow();
      expect(() => Schema.encodeUnknownSync(Schema.toCodecJson(schema))(raw)).toThrow();
      expect(() => schema.make(raw as never)).toThrow();
      expect(() => Schema.decodeUnknownSync(schema, { onExcessProperty: "ignore" })(raw)).toThrow();
    }
  });
  it("requires empty objects at every empty memory input boundary", () => {
    for (const [schema, rpc] of [
      [M.MemorySyncStatusInput, M.WsMemorySyncStatusRpc],
      [M.MemoryHubSettingsGetInput, M.WsMemoryHubSettingsGetRpc],
      [M.MemoryOwnerSourceReadPolicyGetInput, M.WsMemoryOwnerSourceReadPolicyGetRpc],
    ] as const) {
      const encode = Schema.encodeUnknownSync(schema);
      const rpcDecode = Schema.decodeUnknownSync(Schema.toCodecJson(rpc.payloadSchema));
      const rpcEncode = Schema.encodeUnknownSync(Schema.toCodecJson(rpc.payloadSchema));
      round(schema, {});
      expect(schema.make({})).toEqual({});
      expect(rpcDecode({})).toEqual({});
      expect(rpcEncode({})).toEqual({});
      for (const raw of [
        { endpoint: "x" },
        [],
        ["x"],
        "x",
        1,
        false,
        null,
        undefined,
        { [Symbol("extra")]: true },
        Object.defineProperty({}, "extra", { value: true }),
      ]) {
        rejects(schema, raw);
        expect(() => encode(raw)).toThrow();
        expect(() => schema.make(raw as never)).toThrow();
        expect(() => rpcDecode(raw)).toThrow();
        expect(() => rpcEncode(raw)).toThrow();
      }
    }
  });
  it("encodes events without memory or judgment bodies", () => {
    const value = decode(M.MemoryOperation, operation);
    const json = M.encodeMemoryEventMetadata(value);
    expect(json).not.toContain("Synthetic memory");
    expect(json).not.toContain("evidence");
    expect(M.decodeMemoryOperation(M.encodeMemoryOperation(value))).toEqual(value);
    expect(() =>
      M.encodeMemoryEventMetadata({
        ...value,
        revision: { ...revision, credential: "synthetic" },
      } as never),
    ).toThrow();
  });
  it("decodes provenance from a newer import format and keeps known formats byte-identical", () => {
    const importSource = (format: string) => ({
      sourceId: id(9),
      format,
      parserVersion: "aside-semantic-v1",
      sourceLocator: "aside/default/slot:agent",
      sourceItemKey: "agent/git.md#current",
      sourceFingerprint: "a".repeat(64),
      contentFingerprint: "b".repeat(64),
      sourceAliases: [],
      acceptedContentFingerprints: [],
    });
    const withFormat = (format: string) => ({
      ...operation,
      revision: {
        ...revision,
        provenance: { environmentId: "env", importSource: importSource(format) },
      },
    });
    const known = decode(M.MemoryOperation, withFormat("omo"));
    expect(M.encodeMemoryOperation(known)).toBe(
      M.encodeMemoryOperation(decode(M.MemoryOperation, withFormat("omo"))),
    );
    const newer = decode(M.MemoryOperation, withFormat("aside"));
    expect(M.decodeMemoryOperation(M.encodeMemoryOperation(newer))).toEqual(newer);
    for (const format of ["", "Aside", "a".repeat(33), "aside/v2"])
      rejects(M.MemoryOperation, withFormat(format));
    rejects(M.MemoryImportFormat, "aside");
  });
  it("encodes tombstones without recoverable content", () => {
    const value = decode(M.MemoryOperation, {
      protocolVersion: 1,
      operationId: id(4),
      memorySpaceId: id(),
      originEnvironmentId: "env",
      memoryId: id(2),
      expectedHeads: [],
      kind: "forget",
      tombstone,
    });
    expect(M.encodeMemoryEventMetadata(value)).not.toContain("Synthetic memory");
    rejects(M.MemoryTombstone, { ...tombstone, text: "body" });
  });
  it("enforces payload limits at equality and overflow", () => {
    round(M.MemoryPayload, { ...payload, text: "x".repeat(M.MEMORY_BODY_MAX_UTF8_BYTES) });
    rejects(M.MemoryPayload, { ...payload, text: "x".repeat(M.MEMORY_BODY_MAX_UTF8_BYTES + 1) });
    round(M.MemoryPayload, {
      ...payload,
      text: "한".repeat(Math.floor(M.MEMORY_BODY_MAX_UTF8_BYTES / 3)),
    });
  });
});
const visible = { exposure: "visible", reasons: [], deferred: [], cleanupPending: false };
const held = {
  exposure: "held",
  reasons: ["scanner_pending"],
  deferred: [],
  cleanupPending: false,
};
const receipt = {
  operationId: id(4),
  memoryId: id(2),
  operationDigest: "a".repeat(64),
  outcome: "accepted",
  hubSequence: 1,
};
const compact = {
  memorySpaceId: id(),
  originEnvironmentId: "env",
  operationKind: "upsert",
  receipt,
  revisionId: id(3),
  resolutionId: null,
  revertsResolutionId: null,
  attemptId: null,
  fencingToken: null,
  reportGuard: null,
};
const identity = {
  memorySpaceId: id(),
  memoryId: id(2),
  scope: { kind: "user" },
  creatingEnvironmentId: "env",
  createOperationId: id(4),
  createdAtUtc: now,
};
const fence = { memorySpaceId: id(), memoryId: id(2), highestFencingToken: 7, activeLease: null };
const checkpoint = {
  memorySpaceId: id(),
  checkpointSequence: 1,
  retentionFloor: 0,
  causalBoundary: { checkpointSequence: 1, boundaryId: "boundary" },
  pageOrdinal: 0,
  items: [],
  revisions: [],
  tombstones: [],
  conflicts: [],
  resolutions: [],
  compactReceipts: [compact],
  identities: [identity],
  fences: [fence],
  suppressions: [],
  importLineage: [],
  nextCursor: null,
  bootstrapComplete: true,
};
const resolution = {
  resolutionId: id(7),
  memorySpaceId: id(),
  memoryId: id(2),
  inputRevisionIds: [id(5), id(6)],
  inputPayloadRefs: [id(5), id(6)],
  judgmentRef: id(7),
  requestedModelSelection: selection,
  effectiveProvider: "codex",
  effectiveModel: "effective",
  resolvingEnvironmentId: "env",
  fencingToken: 7,
  resultRevisionId: id(3),
  appliedAtUtc: now,
  revertDeadlineUtc: "2026-11-13T00:00:00.000Z",
};
const history = {
  memoryId: id(2),
  revisions: [{ revision, payload: null }],
  resolutions: [{ resolution, payload: null }],
  tombstone: null,
  reports: [],
  revertResults: [],
  localAvailability: visible,
  nextCursor: null,
};
const resolveReceipt = {
  ...compact,
  operationKind: "resolve",
  receipt: {
    ...receipt,
    operationId: id(12),
    hubSequence: 2,
    resolutionApproval: {
      resolutionId: id(7),
      appliedAtUtc: now,
      revertDeadlineUtc: "2026-11-13T00:00:00.000Z",
    },
  },
  revisionId: id(3),
  resolutionId: id(7),
  attemptId: id(13),
  fencingToken: 7,
  reportGuard: {
    reportId: "1de81be9ef4203181b25b4fc4996a81492602dc4b6e61205546257fbb04e8e90",
    resolvingEnvironmentId: "env",
    resolutionId: id(7),
    outcome: "resolved",
  },
};

describe("memory sync and views", () => {
  it("rejects resolve authority and forged admission mode in client upsert", () => {
    const base = {
      memorySpaceId: id(),
      operationId: id(4),
      memoryId: id(2),
      expectedHeads: [],
      scope: { kind: "user" },
      assertionKind: "fact",
      payload,
      baseBoundary: null,
    };
    rejects(M.MemoryUpsertInput, { ...base, kind: "resolve", fencingToken: 7 });
    rejects(M.MemoryUpsertInput, { ...base, mode: "approvedReplica" });
  });
  it("enforces snapshot Unicode and outer-frame limits", () => {
    const base = { protocolVersion: 1, memorySpaceId: id(), projectionWatermark: 1, items: [] };
    const length = M.MEMORY_CONTEXT_MAX_CHARS - Array.from(M.MEMORY_CONTEXT_OUTER_FRAME).length;
    round(M.MemoryContextSnapshot, { ...base, renderedText: "😀".repeat(length) });
    rejects(M.MemoryContextSnapshot, { ...base, renderedText: "😀".repeat(length + 1) });
    rejects(M.MemoryContextSnapshot, { ...base, renderedText: "x".repeat(6000) });
  });
  it("validates checkpoint ledger identities, ordinals, boundaries, and linked resolutions", () => {
    const input = (revisionId: string, operationId: string, memoryId = id(2)) => ({
      revision: { ...revision, memoryId, revisionId, payloadRef: revisionId, operationId },
      payload: null,
    });
    const bIdentity = { ...identity, memoryId: id(20), createOperationId: id(21) };
    const bReceipt = {
      ...compact,
      receipt: { ...receipt, memoryId: id(20), operationId: id(21) },
      revisionId: id(22),
    };
    const result = {
      revision: { ...revision, operationId: id(12), parents: [id(5), id(6)] },
      payload: null,
    };
    const page = {
      ...checkpoint,
      checkpointSequence: 2,
      causalBoundary: { checkpointSequence: 2, boundaryId: "boundary" },
      identities: [identity, bIdentity],
      fences: [fence, { ...fence, memoryId: id(20) }],
      compactReceipts: [
        { ...compact, revisionId: id(5) },
        { ...compact, receipt: { ...receipt, operationId: id(14) }, revisionId: id(6) },
        resolveReceipt,
        bReceipt,
      ],
      revisions: [input(id(5), id(4)), input(id(6), id(14)), result, input(id(22), id(21), id(20))],
      resolutions: [{ resolution, payload: null }],
    };
    expect(M.validateMemoryCheckpointRecords([decode(M.MemoryHubCheckpointPage, page)])).toBe(true);
    const valid = (changes: object) =>
      M.validateMemoryCheckpointRecords([decode(M.MemoryHubCheckpointPage, { ...page, ...changes })]);
    const resolutions = (changes: object) => [
      { resolution: { ...resolution, ...changes }, payload: null },
    ];
    const revisions = (changes: object) =>
      page.revisions.map((entry) =>
        entry === result ? { ...result, revision: { ...result.revision, ...changes } } : entry,
      );
    for (const bad of [
      { ...checkpoint, identities: [] },
      { ...checkpoint, fences: [] },
      { ...checkpoint, identities: [identity, identity] },
      { ...checkpoint, pageOrdinal: 1 },
    ])
      expect(M.validateMemoryCheckpointRecords([decode(M.MemoryHubCheckpointPage, bad)])).toBe(
        false,
      );
    rejects(M.MemoryHubCheckpointPage, {
      ...checkpoint,
      causalBoundary: { checkpointSequence: 2, boundaryId: "boundary" },
    });
    for (const change of [
      { resolutions: resolutions({ memoryId: id(20) }) },
      { resolutions: resolutions({ resolvingEnvironmentId: "other" }) },
      { revisions: page.revisions.filter((v) => v.revision.revisionId !== id(3)) },
      { revisions: page.revisions.filter((v) => v.revision.revisionId !== id(6)) },
      {
        resolutions: resolutions({
          inputRevisionIds: [id(5), id(22)],
          inputPayloadRefs: [id(5), id(22)],
        }),
        revisions: revisions({ parents: [id(5), id(22)] }),
      },
      { revisions: revisions({ parents: [id(5)] }) },
      { revisions: revisions({ provenance: { environmentId: "other" } }) },
    ]) expect(valid(change)).toBe(false);
  });
  it("enforces checkpoint serialized UTF8 bytes and record count bounds at equality and overflow", () => {
    const rows = Array.from({ length: 98 }, (_, i) => ({ ...identity, memoryId: id(i + 20) }));
    round(M.MemoryHubCheckpointPage, { ...checkpoint, identities: rows });
    rejects(M.MemoryHubCheckpointPage, { ...checkpoint, identities: [...rows, identity] });
    const revisions = Array.from({ length: 16 }, (_, i) => ({
      revision: { ...revision, revisionId: id(i + 20), payloadRef: id(i + 20) },
      payload: { ...payload, text: i === 15 ? "x" : "x".repeat(16384) },
    }));
    const page = { ...checkpoint, revisions };
    const remaining = 262144 - new TextEncoder().encode(JSON.stringify(page)).length;
    const last = revisions[15]!;
    const equal = {
      ...page,
      revisions: [
        ...revisions.slice(0, 15),
        { ...last, payload: { ...payload, text: "x".repeat(1 + remaining) } },
      ],
    };
    round(M.MemoryHubCheckpointPage, equal);
    rejects(M.MemoryHubCheckpointPage, {
      ...equal,
      revisions: [
        ...equal.revisions.slice(0, 15),
        { ...last, payload: { ...payload, text: "x".repeat(2 + remaining) } },
      ],
    });
  });
  it("rejects body-bearing quarantined forgotten and blocked items", () => {
    for (const item of [
      {
        status: "blocked",
        scope: { kind: "user" },
        failureCode: "scanner_pending",
        localAvailability: held,
      },
      {
        status: "quarantined",
        scope: { kind: "user" },
        conflict: {
          conflictId: id(8),
          memorySpaceId: id(),
          memoryId: id(2),
          heads: [id(3), id(5)],
          status: "quarantined",
        },
        localAvailability: held,
      },
      {
        status: "forgotten",
        tombstone,
        localAvailability: { ...visible, exposure: "forgotten", cleanupPending: true },
      },
    ]) {
      const v = { memorySpaceId: id(), memoryId: id(2), pendingSync: false, ...item };
      round(M.MemoryItem, v);
      rejects(M.MemoryItem, { ...v, payload });
    }
    rejects(M.MemoryHistoryPage, {
      ...history,
      localAvailability: held,
      revisions: [{ revision, payload }],
    });
  });
  it("validates model evidence against input without letting output choose ids", () => {
    const input = decode(M.GenerateMemorySummaryInput, {
      cwd: "scratch",
      sourceThread: thread,
      sourceWatermark: watermark,
      messages: [{ messageId: "m1", text: "Synthetic", completed: true }],
      modelSelection: selection,
    });
    const result = decode(M.GenerateMemorySummaryResult, {
      text: "Synthetic",
      assertionKind: "fact",
      evidence: [{ origin: "thread", sourceThread: thread, watermark, messageIds: ["m1"] }],
    });
    expect(M.validateMemoryGenerationResult(input, result)).toBe(true);
    expect(
      M.validateMemoryGenerationResult(input, {
        ...result,
        evidence: [{ ...result.evidence[0]!, messageIds: [M.MessageId.make("unknown")] }],
      }),
    ).toBe(false);
    rejects(M.GenerateMemorySummaryResult, { ...result, revisionId: id(3) });
  });
});

describe("memory security and transport boundaries", () => {
  const hub = { protocolVersion: 1, memorySpaceId: id() };
  it("enforces page batch and source page UTF8 equality and overflow", () => {
    const batch = (length: number) => ({
      ...hub,
      environmentId: "env",
      operations: Array.from({ length }, () => ({ ...operation })),
    });
    round(M.MemoryHubPushInput, batch(100));
    rejects(M.MemoryHubPushInput, batch(101));
    const page = {
      sourceThread: thread,
      watermark,
      messages: [{ messageId: "m1", text: "" }],
      nextCursor: null,
    };
    const overhead = new TextEncoder().encode(JSON.stringify(page)).length;
    round(M.MemorySourcePage, {
      ...page,
      messages: [{ messageId: "m1", text: "x".repeat(65536 - overhead) }],
    });
    rejects(M.MemorySourcePage, {
      ...page,
      messages: [{ messageId: "m1", text: "x".repeat(65537 - overhead) }],
    });
  });
  it("rejects unsupported imports, arbitrary paths and unscoped project selectors", () => {
    for (const action of ["start", "cancel"])
      rejects(M.MemoryImportProviderInput, { memorySpaceId: id(), action });
    rejects(M.MemoryImportProviderInput, {
      memorySpaceId: id(),
      action: "preview",
      sourceId: id(10),
      path: "/private",
    });
    const apply = {
      memorySpaceId: id(),
      action: "apply",
      sourceId: id(10),
      sessionId: "session",
      operationId: id(4),
    };
    const item = { sourceItemKey: "item", sourceFingerprint: "a".repeat(64) };
    const scope = { kind: "project", projectKey: { kind: "explicit", sharedProjectId: "shared" } };
    round(M.MemoryImportProviderInput, { ...apply, items: [{ ...item, scope: { kind: "user" } }] });
    rejects(M.MemoryImportProviderInput, { ...apply, items: [{ ...item, scope }] });
  });
  it("rejects excess error fields on make and constructor paths", () => {
    for (const [ErrorClass, props] of [
      [M.MemoryRpcError, { code: "invalid_output" }],
      [M.MemoryHubError, { code: "invalid_output" }],
      [M.MemoryImportRpcError, { issue: "storage_failed" }],
    ] as const) {
      for (const options of [
        undefined,
        { parseOptions: { onExcessProperty: "ignore" as const } },
        { disableChecks: true, parseOptions: { disableChecks: true } },
      ]) {
        const raw = { ...props, cause: "private" };
        expect(() => ErrorClass.make(raw as never, options)).toThrow();
        expect(() => new ErrorClass(raw as never, options)).toThrow();
      }
    }
  });
  it("rejects wrong source-read page thread, message ids, oversized outcome and noncanonical deadline", () => {
    const request = {
      requestId: id(11),
      memorySpaceId: id(),
      requesterEnvironmentId: "env",
      memoryId: id(2),
      sourceThread: thread,
      sourceWatermark: watermark,
      messageIds: ["m1"],
      limit: 20,
      authorizedScopes: ["memory:read", "orchestration:read"],
      expiresAtHubTime: now,
    };
    const page = {
      sourceThread: thread,
      watermark,
      messages: [{ messageId: "m1", text: "Synthetic source" }],
      nextCursor: null,
    };
    const req = decode(M.MemorySourceReadRequest, request);
    expect(
      M.validateMemorySourceReadOutcome(
        req,
        decode(M.MemorySourceReadOutcome, { kind: "available", page }),
      ),
    ).toBe(true);
    for (const bad of [
      { ...page, sourceThread: { ...thread, threadId: "wrong" } },
      { ...page, messages: [{ messageId: "unknown", text: "Synthetic" }] },
    ])
      expect(
        M.validateMemorySourceReadOutcome(
          req,
          decode(M.MemorySourceReadOutcome, { kind: "available", page: bad }),
        ),
      ).toBe(false);
    rejects(M.MemorySourceReadOutcome, {
      kind: "available",
      page: { ...page, messages: [{ messageId: "m1", text: "x".repeat(65536) }] },
    });
    rejects(M.MemorySourceReadRequest, { ...request, expiresAtHubTime: "2026-10-14T00:00:00Z" });
  });
});

describe("WP4 cursor, owner policy and relay contracts", () => {
  const binding = decode(M.MemorySearchCursorBinding, {
    memorySpaceId: id(),
    queryDigest: "a".repeat(64),
    mode: "fts",
    scopeKey: "b".repeat(64),
  });
  const pair = {
    memorySpaceId: id(),
    ownerEnvironmentId: "owner",
    requesterEnvironmentId: "reader",
  };
  const ack = { ...pair, removalEpoch: 7, revokedThroughEpoch: 7 };
  it("binds search continuation to query, mode, space and canonical scope digest and caps length", () => {
    const cursor = M.encodeMemorySearchCursor(binding, M.MemoryId.make(id(2)));
    expect(cursor.length).toBeLessThanOrEqual(1024);
    expect(M.decodeMemorySearchCursor(cursor, binding)).toBe(id(2));
    for (const change of [
      { queryDigest: "c".repeat(64) },
      { mode: "substring" as const },
      { memorySpaceId: M.MemorySpaceId.make(id(3)) },
      { scopeKey: "d".repeat(64) },
    ])
      expect(() => M.decodeMemorySearchCursor(cursor, { ...binding, ...change })).toThrow();
    const overlong =
      "ms1:" + encodeURIComponent(" ".repeat(1024) + decodeURIComponent(cursor.slice(4)));
    rejects(M.MemorySearchInput, { memorySpaceId: id(), query: "query", cursor: overlong });
    for (const value of [overlong, "ms1:%broken", "ms2:bad", ""])
      expect(() => M.decodeMemorySearchCursor(value, binding)).toThrow(
        expect.objectContaining({ code: "invalid_cursor" }),
      );
  });
  it("extends v1 normal responses with strict revoke arms and matches pending removal epochs", () => {
    const normal = round(M.MemoryHubSourceReadRespondInput, {
      protocolVersion: 1,
      memorySpaceId: id(),
      requestId: id(4),
      outcome: { kind: "denied", requiredPermission: "orchestration:read" },
    });
    expect(normal.kind).toBe("normal");
    if (normal.kind === "normal") expect(normal.ownerPolicyEpoch).toBe(0);
    const revoke = {
      protocolVersion: 1,
      memorySpaceId: id(),
      kind: "revoke",
      requesterEnvironmentId: "reader",
      ownerPolicyEpoch: 7,
    };
    round(M.MemoryHubSourceReadRespondInput, revoke);
    rejects(M.MemoryHubSourceReadRespondInput, { ...revoke, ownerEnvironmentId: "forged" });
    rejects(M.MemorySourceReadRevokeAck, { ...ack, revokedThroughEpoch: 6 });

    const pending = { ...pair, state: "pending", removalEpoch: 7 };
    const typedAck = decode(M.MemorySourceReadRevokeAck, ack);
    const typedPending = decode(M.MemoryOwnerRemoval, pending);
    expect(M.matchesMemorySourceReadRevokeAck(typedPending, typedAck)).toBe(true);
    for (const change of [
      { memorySpaceId: M.MemorySpaceId.make(id(3)) },
      { ownerEnvironmentId: M.EnvironmentId.make("other") },
      { requesterEnvironmentId: M.EnvironmentId.make("other") },
      { removalEpoch: 6 },
    ])
      expect(M.matchesMemorySourceReadRevokeAck(typedPending, { ...typedAck, ...change })).toBe(
        false,
      );
    const blocked = {
      allowedRequesterEnvironmentIds: [],
      ownerPolicyEpoch: 8,
      removals: [pending],
      enrollments: [{ ...pair, state: "pending", removalEpoch: 7, ownerPolicyEpoch: 8 }],
    };
    round(M.MemoryOwnerSourceReadPolicy, blocked);
    rejects(M.MemoryOwnerSourceReadPolicy, {
      ...blocked,
      allowedRequesterEnvironmentIds: ["reader"],
    });
    rejects(M.MemoryOwnerSourceReadPolicy, {
      ...blocked,
      removals: [{ ...pending, state: "acknowledged", ack: { ...ack, revokedThroughEpoch: 9 } }],
      enrollments: [{ ...pair, state: "active", ownerPolicyEpoch: 8 }],
      allowedRequesterEnvironmentIds: ["reader"],
    });
    rejects(M.MemorySourceReadPairFences, [
      { ...pair, revokedThroughEpoch: 7 },
      { ...pair, revokedThroughEpoch: 8 },
    ]);
  });
});

describe("task memory grant ceiling JSON", () => {
  const codec = Schema.Struct({ memoryGrantCeiling: M.MemoryTaskGrantCeilingField });
  const json = Schema.fromJsonString(codec);
  it("omits missing and none while preserving read and read_write in JSON", () => {
    for (const input of [{}, { memoryGrantCeiling: "none" as const }]) {
      const encoded = Schema.encodeSync(json)(input);
      expect(JSON.parse(encoded)).not.toHaveProperty("memoryGrantCeiling");
      expect(Schema.decodeSync(json)(encoded)).toEqual({ memoryGrantCeiling: "none" });
    }
    for (const memoryGrantCeiling of ["read", "read_write"] as const) {
      const encoded = Schema.encodeSync(json)({ memoryGrantCeiling });
      expect(JSON.parse(encoded)).toHaveProperty("memoryGrantCeiling", memoryGrantCeiling);
      expect(Schema.decodeSync(json)(encoded)).toEqual({ memoryGrantCeiling });
    }
  });
});

describe("hub settings roster boundary", () => {
  const member = {
    environmentId: "device",
    credentialVersion: 1,
    status: "pending_ack",
    joinedAt: 0,
  };
  const view = { settings: { mode: "hub", memorySpaceId: id() }, version: 2, members: [member] };
  it("bounds and validates the live roster without accepting credential metadata", () => {
    round(M.MemoryHubSettingsView, view);
    rejects(M.MemoryHubSettingsView, {
      ...view,
      members: Array.from({ length: M.MEMORY_HUB_MAX_MEMBERS + 1 }, (_, n) => ({
        ...member,
        environmentId: `device-${n}`,
      })),
    });
    rejects(M.MemoryHubSettingsView, { ...view, members: [member, member] });
    for (const field of ["credential", "credentialDigest", "secretName", "endpoint"])
      rejects(M.MemoryHubSettingsView, { ...view, members: [{ ...member, [field]: "forged" }] });
    rejects(M.MemoryHubSettings, { mode: "disabled", credential: "synthetic" });
  });
});

describe("WP5 lineage checkpoint contracts", () => {
  const source = {
    memorySpaceId: id(),
    memoryId: id(2),
    kind: "sourceKey",
    sourceKey: { environmentId: "env", sourceId: id(10), sourceItemKey: "entry" },
  };
  const content = {
    memorySpaceId: id(),
    memoryId: id(2),
    kind: "content",
    content: {
      scope: { kind: "user" },
      assertionKind: "inference",
      contentFingerprint: "a".repeat(64),
    },
  };
  it("strictly rejects missing required checkpoint lineage and escaped byte overflow", () => {
    const { importLineage: _lineage, ...oldPage } = checkpoint;
    rejects(M.MemoryHubCheckpointPage, oldPage);
    expect(M.validateMemoryCheckpointRecords([oldPage as never])).toBe(false);
    const rows = Array.from({ length: 97 }, (_, n) => ({
      ...source,
      sourceKey: { ...source.sourceKey, sourceItemKey: `${n}${"\u0001".repeat(500)}` },
    }));
    rejects(M.MemoryHubCheckpointPage, { ...checkpoint, importLineage: rows });
  });
  it("validates identity, space and canonical duplicate keys across pages", () => {
    const page = (rows: unknown[]) =>
      decode(M.MemoryHubCheckpointPage, { ...checkpoint, importLineage: rows });
    for (const rows of [
      [{ ...source, memoryId: id(99) }],
      [{ ...source, memorySpaceId: id(99) }],
      [
        source,
        {
          ...source,
          sourceKey: { sourceItemKey: "entry", sourceId: id(10), environmentId: "env" },
        },
      ],
    ])
      expect(M.validateMemoryCheckpointRecords([page(rows)])).toBe(false);
    const reordered = decode(M.MemoryImportLineageRecord, {
      ...content,
      content: {
        contentFingerprint: content.content.contentFingerprint,
        assertionKind: "inference",
        scope: { kind: "user" },
      },
    });
    expect(M.memoryImportLineageRecordKey(reordered)).toBe(
      M.memoryImportLineageRecordKey(decode(M.MemoryImportLineageRecord, content)),
    );
  });
});

it("keeps restoration availability bounded to visible revisions in the selected page", () => {
  round(M.MemoryHistoryPage, { ...history, restorableRevisionIds: [revision.revisionId] });
  rejects(M.MemoryHistoryPage, { ...history, restorableRevisionIds: [id(9999)] });
  rejects(M.MemoryHistoryPage, {
    ...history,
    revisions: [{ revision, payload: null }],
    restorableRevisionIds: [revision.revisionId],
    localAvailability: {
      exposure: "held",
      reasons: ["secret_detected"],
      deferred: [],
      cleanupPending: false,
    },
  });
});
