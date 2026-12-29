import { describe, expect, it } from "@effect/vitest";
import * as Schema from "effect/Schema";

import {
  ComputerUseCallAdmission,
  ComputerUseForegroundGrant,
  ComputerUseLeaseThreadUpdate,
  ComputerUseLeaseUpdate,
  ComputerUsePrimitiveControlCutoff,
  ComputerUsePrimitiveControlReady,
  ComputerUsePrimitiveReply,
  ComputerUsePrimitiveRequest,
  ComputerUseRequestInput,
  ComputerUseRequestResult,
  CuaAgentBlock,
  CuaDriverMcpConfiguration,
  CuaHostStatus,
  DesktopCuaDriverReport,
  DesktopCuaGrants,
  DesktopCuaPersonStopReport,
  DesktopCuaSessionLockReport,
} from "./cua.ts";
import {
  DesktopHostTelemetryMessage,
  DesktopTelemetryControlMessage,
} from "./resourceTelemetry.ts";
import { ForwardCompatibleOptional, TrimmedNonEmptyString } from "./baseSchemas.ts";

const encodeComputerUsePrimitiveReply = Schema.encodeSync(ComputerUsePrimitiveReply);
const decodeComputerUseLeaseThreadUpdate = Schema.decodeSync(ComputerUseLeaseThreadUpdate);
const decodeComputerUsePrimitiveRequest = Schema.decodeSync(ComputerUsePrimitiveRequest);
const encodeComputerUsePrimitiveRequest = Schema.encodeSync(ComputerUsePrimitiveRequest);
const decodeControlMessage = Schema.decodeUnknownSync(DesktopTelemetryControlMessage);
const decodeTelemetryMessage = Schema.decodeUnknownSync(DesktopHostTelemetryMessage);
const decodeRequestResult = Schema.decodeUnknownSync(ComputerUseRequestResult);
const decodeLeaseUpdate = Schema.decodeUnknownSync(ComputerUseLeaseUpdate);
const decodeCallAdmission = Schema.decodeUnknownSync(ComputerUseCallAdmission);
const decodeDesktopGrants = Schema.decodeUnknownSync(DesktopCuaGrants);
const decodeDesktopReport = Schema.decodeUnknownSync(DesktopCuaDriverReport);

const decodeDesktopGrantsBeforeUnanswered = Schema.decodeUnknownSync(
  Schema.Union([
    Schema.Struct({
      principal: Schema.Literals(["helper", "app"]),
      name: Schema.String,
      bundlePath: Schema.optionalKey(Schema.String),
      bundleId: Schema.String,
      accessibility: Schema.Boolean,
      screenRecording: Schema.Boolean,
    }),
    Schema.Struct({ principal: Schema.Literal("unusable"), message: Schema.String }),
  ]),
);

describe("computer use wire security and compatibility", () => {
  it("carries host generations while older telemetry decoders ignore the extra field", () => {
    const ready = {
      version: 1,
      type: "cuaDriverReport",
      requestId: "r1",
      status: "ready",
      mcp: { command: "/driver", args: [], environment: [] },
      hostGeneration: 7,
    } as const;
    expect(decodeTelemetryMessage(ready)).toEqual(ready);
    const legacyReport = Schema.Union([
      Schema.Struct({
        version: Schema.Literal(1),
        type: Schema.Literal("cuaDriverReport"),
        requestId: TrimmedNonEmptyString,
        status: Schema.Literal("ready"),
        mcp: CuaDriverMcpConfiguration,
      }),
      Schema.Struct({
        version: Schema.Literal(1),
        type: Schema.Literal("cuaDriverReport"),
        requestId: TrimmedNonEmptyString,
        status: Schema.Literals(["stopped", "unavailable"]),
        message: Schema.optionalKey(Schema.String),
        block: ForwardCompatibleOptional(CuaAgentBlock),
      }),
    ]);
    const messages = DesktopHostTelemetryMessage.members;
    const legacyTelemetry = Schema.Union([
      messages[0],
      messages[1],
      messages[2],
      legacyReport,
      messages[4],
      messages[5],
      messages[6],
      messages[7],
      messages[8],
      messages[9],
    ]);
    const { hostGeneration: _, ...older } = ready;
    expect(Schema.decodeSync(legacyTelemetry)(ready)).toEqual(older);
    expect(decodeTelemetryMessage(older)).toEqual(older);
    expect(() => decodeTelemetryMessage({ ...ready, hostGeneration: 0 })).toThrow();
  });

  it("bounds primitive requests, requires control identity, and rejects excess authority", () => {
    const request = {
      state: "primitive-request",
      requestId: "request:1",
      registrationId: "registration:1",
      controlId: "control:1",
      connectionGeneration: "driver:1",
      runId: "run:1",
      turnId: "turn:1",
      callId: 1,
      deadlineMillis: 10,
      tool: "click",
      args: { x: 1, y: 2 },
    } as const;
    expect(encodeComputerUsePrimitiveRequest(decodeComputerUsePrimitiveRequest(request))).toEqual(
      request,
    );
    expect(decodeLeaseUpdate(request)).toEqual(request);
    expect(decodeComputerUseLeaseThreadUpdate(request)).toEqual(request);
    expect(() =>
      decodeLeaseUpdate({ ...request, args: { text: "x".repeat(64 * 1024) } }),
    ).toThrow();

    const report = {
      registrationId: "registration:1",
      controlId: "control:1",
      connectionId: "driver:1",
      driverGeneration: 0,
    };
    for (const schema of [ComputerUsePrimitiveControlReady, ComputerUsePrimitiveControlCutoff]) {
      const decode = Schema.decodeUnknownSync(schema);
      expect(Schema.encodeSync(schema)(decode(report))).toEqual(report);
      expect(() => decode({ ...report, driverGeneration: -1 })).toThrow();
      expect(() => decode({ ...report, threadId: "thread:forged" })).toThrow();
    }

    const reply = {
      requestId: "request:1",
      registrationId: "registration:1",
      controlId: "control:1",
      connectionGeneration: "driver:1",
      runId: "run:1",
      turnId: "turn:1",
      callId: 1,
      status: "settled",
      result: { content: [{ type: "text", text: "ok" }] },
    } as const;
    const decodeReply = Schema.decodeUnknownSync(ComputerUsePrimitiveReply);
    expect(encodeComputerUsePrimitiveReply(decodeReply(reply))).toEqual(reply);
    expect(() => decodeReply({ ...reply, status: "replay" })).toThrow();
    expect(() => decodeReply({ ...reply, proxyChannelToken: "forged" })).toThrow();
  });

  it("enforces thread snapshot expiry, app listing caps, and permission/foreground grant bounds", () => {
    const decodeThread = Schema.decodeUnknownSync(ComputerUseLeaseThreadUpdate);
    for (const state of ["paused", "idle"]) {
      const snapshot = {
        state,
        controlId: "control:one",
        ...(state === "paused" ? { reason: "takeover" } : {}),
      };
      expect(() => decodeThread(snapshot)).toThrow();
      const withExpiry = { ...snapshot, expiresAt: "1970-01-01T00:10:00.000Z" };
      expect(decodeThread(withExpiry)).toEqual(withExpiry);
    }

    expect(decodeControlMessage({ version: 1, type: "cuaAppsRequest", requestId: "apps-1" })).toEqual({
      version: 1,
      type: "cuaAppsRequest",
      requestId: "apps-1",
    });
    expect(() =>
      decodeTelemetryMessage({
        version: 1,
        type: "cuaApps",
        requestId: "apps-1",
        status: "listed",
        apps: Array.from({ length: 1001 }, () => "app"),
      }),
    ).toThrow();
    expect(
      decodeRequestResult({
        kind: "refused",
        reason: "unknown_app",
        unknownApps: ["Editor window"],
        message: "Call list_apps and ask again.",
      }).kind,
    ).toBe("refused");

    const admitted = { status: "admitted", reservationId: "ticket" };
    for (const permissions of [
      { apps: [7], validUntilMillis: 1 },
      {},
      { validUntilMillis: -1 },
      { validUntilMillis: Number.MAX_SAFE_INTEGER + 1 },
    ])
      expect(() => decodeCallAdmission({ ...admitted, permissions })).toThrow();

    const grant = {
      handoffId: "handoff:foreground",
      purpose: "Check build",
      target: "desktop",
      expiresAtMillis: 1234,
    };
    const decodeGrant = Schema.decodeUnknownSync(ComputerUseForegroundGrant);
    expect(decodeGrant(grant)).toEqual(grant);
    for (const invalid of [
      { ...grant, handoffId: "" },
      { ...grant, target: "app" },
      { ...grant, expiresAtMillis: -1 },
    ])
      expect(() => decodeGrant(invalid)).toThrow();
    expect(() =>
      Schema.decodeUnknownSync(ComputerUseRequestInput)({ purpose: "Check", foreground: "true" }),
    ).toThrow();
  });

  it("drops future optional readiness, block, and grant fields independently across versions", () => {
    const decodeStatus = Schema.decodeUnknownSync(CuaHostStatus);
    const readiness = {
      grants: { accessibility: "granted", screenCapture: "pending" },
      helper: "authenticated",
      capture: "pending",
      tree: "ready",
      input: "foregroundOnly",
      blockers: ["restartRequired"],
      reasons: ["Waiting for consent."],
    };
    const signals = { humanInput: "supported", privateMode: "unsupported" };
    expect(
      decodeStatus({
        platform: "linux",
        running: true,
        readiness: { ...readiness, helper: "future" },
        signals,
        tools: "future",
      }),
    ).toEqual({ platform: "linux", running: true, signals });

    const fromNewerPeer: unknown = {
      version: 1,
      type: "cuaDriverReport",
      requestId: "r1",
      status: "unavailable",
      message: "Computer use cannot start.",
      block: { reason: "permissionsNotGranted", missing: ["inputMonitoring"], holder: "helper" },
    };
    expect(decodeDesktopReport(fromNewerPeer)).toEqual({
      version: 1,
      type: "cuaDriverReport",
      requestId: "r1",
      status: "unavailable",
      message: "Computer use cannot start.",
    });

    const withMonitoring = {
      principal: "helper",
      name: "GOAT Computer Use",
      bundleId: "si.goat.desktop.computer-use",
      accessibility: true,
      screenRecording: true,
      inputMonitoring: false,
    } as const;
    expect(decodeDesktopGrants(withMonitoring)).toEqual(withMonitoring);
    const { inputMonitoring: _omitted, ...withoutMonitoring } = withMonitoring;
    expect(decodeDesktopGrantsBeforeUnanswered(withMonitoring)).toEqual(withoutMonitoring);
  });

  it("decodes person stop and session lock safety reports and rejects unknown reasons", () => {
    const decodePersonStop = Schema.decodeUnknownSync(DesktopCuaPersonStopReport);
    const decodeSessionLock = Schema.decodeUnknownSync(DesktopCuaSessionLockReport);
    const personStop = {
      version: 1,
      type: "cuaPersonStop",
      generation: 4,
      reason: "person_esc",
    } as const;
    expect(decodeTelemetryMessage(personStop)).toEqual(personStop);
    expect(() => decodePersonStop({ ...personStop, reason: "other" })).toThrow();

    const sessionLock = {
      version: 1,
      type: "cuaSessionLock",
      generation: 4,
      locked: true,
      reasons: ["screen_locked", "system_suspended"],
    } as const;
    expect(decodeTelemetryMessage(sessionLock)).toEqual(sessionLock);
    expect(() => decodeSessionLock({ ...sessionLock, reasons: ["unknown_reason"] })).toThrow();
  });
});
