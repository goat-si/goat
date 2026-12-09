import assert from "node:assert/strict";
import * as NodeCrypto from "node:crypto";
import * as NodePath from "node:path";
import { describe, it } from "node:test";

import {
  AscApiError,
  DEFAULT_ASC_BASE_URL,
  distributeBuildToExternalGroup,
  expandHomePath,
  loadAscEnvOverlay,
  parseAscPrivateKey,
  resolveAscCredentials,
  sanitizeAscText,
  signAscJwt,
  type AscFetch,
} from "./asc-testflight.ts";

const BASE_NOW = 1_792_000_000_000;
const EPHEMERAL_EC = NodeCrypto.generateKeyPairSync("ec", { namedCurve: "P-256" });
const TEST_PEM = EPHEMERAL_EC.privateKey.export({ format: "pem", type: "pkcs8" }).toString();
const TEST_CREDS = {
  keyPath: "/virtual/AuthKey_TEST123.p8",
  keyId: "TESTKEY123",
  issuerId: "11111111-2222-3333-4444-555555555555",
} as const;

interface RecordedRequest {
  readonly method: string;
  readonly url: string;
  readonly pathWithQuery: string;
  readonly authHeader: string | null;
  readonly redirect: RequestRedirect | undefined;
  readonly body: unknown;
}

function jsonResponse(status: number, body?: unknown, headers: Record<string, string> = {}): Response {
  return new Response(body === undefined ? null : JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json", ...headers },
  });
}

function defaultAscRoute(req: RecordedRequest): Response {
  if (req.method === "GET" && req.pathWithQuery.startsWith("/v1/apps?")) {
    return jsonResponse(200, {
      data: [{ id: "app-1", type: "apps", attributes: { bundleId: "si.goat.goat2.mobile" } }],
    });
  }
  if (req.method === "GET" && req.pathWithQuery.startsWith("/v1/builds?filter[app]=")) {
    return jsonResponse(200, {
      data: [{ id: "build-1", type: "builds", attributes: { version: "29946826", processingState: "VALID" } }],
    });
  }
  if (req.method === "GET" && req.pathWithQuery.startsWith("/v1/builds/build-1/betaBuildLocalizations")) {
    return jsonResponse(200, {
      data: [
        {
          id: "loc-1",
          type: "betaBuildLocalizations",
          attributes: { locale: "en-US", whatsNew: "GOAT 2 mobile beta (build 29946826)." },
        },
      ],
    });
  }
  if (req.method === "GET" && req.pathWithQuery === "/v1/builds/build-1/buildBetaDetail") {
    return jsonResponse(200, {
      data: {
        id: "detail-1",
        type: "buildBetaDetails",
        attributes: { autoNotifyEnabled: true, externalBuildState: "IN_BETA_TESTING" },
      },
    });
  }
  if (req.method === "GET" && req.pathWithQuery.startsWith("/v1/apps/app-1/betaGroups")) {
    return jsonResponse(200, {
      data: [
        { id: "grp-int", type: "betaGroups", attributes: { name: "Internal", isInternalGroup: true } },
        { id: "grp-ext", type: "betaGroups", attributes: { name: "GOAT 2 Beta", isInternalGroup: false } },
      ],
    });
  }
  if (req.method === "POST" && req.pathWithQuery === "/v1/betaGroups/grp-ext/relationships/builds") {
    return new Response(null, { status: 204 });
  }
  throw new Error(`Unexpected request: ${req.method} ${req.pathWithQuery}`);
}

function createMockHarness(
  override: (req: RecordedRequest, index: number) => Response | null | Promise<Response | null>,
) {
  let clock = BASE_NOW;
  const requests: Array<RecordedRequest> = [];
  const sleeps: Array<number> = [];
  const logs: Array<string> = [];

  const fetchImpl: AscFetch = async (input, init) => {
    const url = new URL(input);
    const headers = new Headers(init.headers);
    const req: RecordedRequest = {
      method: (init.method ?? "GET").toUpperCase(),
      url: input,
      pathWithQuery: `${url.pathname}${url.search}`,
      authHeader: headers.get("authorization"),
      redirect: init.redirect,
      body: typeof init.body === "string" ? JSON.parse(init.body) : undefined,
    };
    requests.push(req);
    const custom = await override(req, requests.length - 1);
    return custom ?? defaultAscRoute(req);
  };

  return {
    requests,
    sleeps,
    logs,
    options: {
      credentials: TEST_CREDS,
      bundleId: "si.goat.goat2.mobile",
      buildNumber: "29946826",
      shortVersion: "1.0.0",
      groupTarget: "GOAT 2 Beta",
      whatsNew: "GOAT 2 mobile beta (build 29946826).",
      pollTimeoutMs: 120_000,
      pollIntervalMs: 10_000,
      complianceWaitMs: 15_000,
      requestTimeoutMs: 5_000,
      fetchImpl,
      sleep: async (ms: number) => {
        sleeps.push(ms);
        clock += ms;
      },
      now: () => clock,
      readKeyFile: () => TEST_PEM,
      onLog: (line: string) => logs.push(line),
    },
  };
}

describe("expandHomePath, loadAscEnvOverlay, and resolveAscCredentials", () => {
  // expandHomePath joins with the platform separator (backslashes on Windows), so expected paths do too.
  const home = "/Users/tester";
  const inHome = (relative: string) => NodePath.join(home, relative);

  it("expands ~ and ~/ paths cleanly and rejects ~otheruser syntax", () => {
    assert.equal(expandHomePath("~", home), home);
    assert.equal(
      expandHomePath("~/.appstoreconnect/AuthKey_ABC.p8", home),
      inHome(".appstoreconnect/AuthKey_ABC.p8"),
    );
    assert.equal(expandHomePath(" /abs/key.p8 ", home), "/abs/key.p8");
    assert.throws(() => expandHomePath("~other/key.p8", home), /Unsupported tilde path/);
  });

  it("applies precedence repoEnv > user env file and imports only allowlisted ASC keys", () => {
    const files = new Map<string, string>([
      [
        inHome(".appstoreconnect/goat2.env"),
        [
          "ASC_KEY_PATH=~/.appstoreconnect/AuthKey_USER.p8",
          "ASC_KEY_ID=USERKEY",
          "ASC_ISSUER_ID=user-issuer",
          "ASC_EXTERNAL_GROUP=User Beta Group",
          "UNRELATED_SECRET=should-not-import",
          "APP_VARIANT=preview",
        ].join("\n"),
      ],
    ]);
    const merged = loadAscEnvOverlay(
      { ASC_KEY_ID: "REPO_OR_PROCESS_KEY" },
      {
        homeDir: home,
        existsSync: (filePath) => files.has(filePath),
        readFileSync: (filePath) => files.get(filePath) ?? "",
      },
    );
    assert.equal(merged.ASC_KEY_ID, "REPO_OR_PROCESS_KEY");
    assert.equal(merged.ASC_KEY_PATH, "~/.appstoreconnect/AuthKey_USER.p8");
    assert.equal(merged.ASC_ISSUER_ID, "user-issuer");
    assert.equal(merged.ASC_EXTERNAL_GROUP, "User Beta Group");
    assert.equal(merged.UNRELATED_SECRET, undefined);
    assert.equal(merged.APP_VARIANT, undefined);

    assert.deepEqual(resolveAscCredentials(merged, { homeDir: home }), {
      keyPath: inHome(".appstoreconnect/AuthKey_USER.p8"),
      keyId: "REPO_OR_PROCESS_KEY",
      issuerId: "user-issuer",
    });
  });

  it("skips missing default ~/.appstoreconnect/goat2.env, throws on missing ASC_ENV_FILE or partial keys", () => {
    const merged = loadAscEnvOverlay({}, { homeDir: home, existsSync: () => false });
    assert.equal(resolveAscCredentials(merged), null);
    assert.throws(
      () =>
        loadAscEnvOverlay(
          { ASC_ENV_FILE: "~/missing-asc.env" },
          { homeDir: home, existsSync: () => false },
        ),
      { message: `ASC_ENV_FILE does not exist: ${inHome("missing-asc.env")}` },
    );
    assert.throws(() => resolveAscCredentials({ ASC_KEY_ID: "ONLY_ID" }), /Set all of ASC_KEY_PATH/);
  });
});

describe("signAscJwt and secret redaction", () => {
  it("signs a verifiable ES256 IEEE P1363 JWT with exp <= iat + 15m", () => {
    const token = signAscJwt({
      keyId: TEST_CREDS.keyId,
      issuerId: TEST_CREDS.issuerId,
      privateKey: TEST_PEM,
      nowMs: BASE_NOW,
    });
    const parts = token.split(".");
    assert.equal(parts.length, 3);
    const header = JSON.parse(Buffer.from(parts[0] ?? "", "base64url").toString("utf8")) as Record<string, unknown>;
    const payload = JSON.parse(Buffer.from(parts[1] ?? "", "base64url").toString("utf8")) as Record<string, unknown>;
    const sig = Buffer.from(parts[2] ?? "", "base64url");

    assert.deepEqual(header, { alg: "ES256", kid: TEST_CREDS.keyId, typ: "JWT" });
    assert.equal(payload.iss, TEST_CREDS.issuerId);
    assert.equal(payload.aud, "appstoreconnect-v1");
    assert.equal(payload.iat, Math.floor(BASE_NOW / 1000));
    assert.equal(payload.exp, Number(payload.iat) + 900);
    assert.equal(sig.byteLength, 64);
    assert.equal(
      NodeCrypto.verify(
        "sha256",
        Buffer.from(`${parts[0]}.${parts[1]}`, "utf8"),
        { key: EPHEMERAL_EC.publicKey, dsaEncoding: "ieee-p1363" },
        sig,
      ),
      true,
    );
  });

  it("rejects TTL > 900s, non-P256 keys, and invalid PEM without leaking PEM bytes", () => {
    assert.throws(
      () => signAscJwt({ keyId: "K", issuerId: "I", privateKey: TEST_PEM, nowMs: BASE_NOW, ttlSeconds: 901 }),
      /between 1 and 900/,
    );
    const rsa = NodeCrypto.generateKeyPairSync("rsa", { modulusLength: 2048 });
    assert.throws(
      () => parseAscPrivateKey(rsa.privateKey.export({ format: "pem", type: "pkcs8" }).toString()),
      /EC P-256/,
    );

    const fakeSecret = "-----BEGIN PRIVATE KEY-----\nSUPER_SECRET_BODY_12345\n-----END PRIVATE KEY-----";
    assert.throws(
      () => parseAscPrivateKey(fakeSecret),
      (error: unknown) => {
        const msg = error instanceof Error ? error.message : String(error);
        return !msg.includes("SUPER_SECRET_BODY_12345") && !msg.includes("BEGIN PRIVATE KEY");
      },
    );
  });

  it("sanitizes PEM blocks, Bearer headers, and raw JWTs", () => {
    const sampleJwt = signAscJwt({
      keyId: TEST_CREDS.keyId,
      issuerId: TEST_CREDS.issuerId,
      privateKey: TEST_PEM,
      nowMs: BASE_NOW,
    });
    const cleaned = sanitizeAscText(`err Authorization: Bearer ${sampleJwt} key=${TEST_PEM}`);
    assert.doesNotMatch(cleaned, /BEGIN PRIVATE KEY/);
    assert.equal(cleaned.includes(sampleJwt), false);
    assert.match(cleaned, /REDACTED/);
  });
});

describe("distributeBuildToExternalGroup", () => {
  it("polls to VALID with fresh JWTs, configures autoNotify BEFORE attach, and submits READY_FOR_BETA_SUBMISSION", async () => {
    let buildPolls = 0;
    let detailReads = 0;
    const harness = createMockHarness((req) => {
      assert.equal(req.redirect, "manual");
      if (req.method === "GET" && req.pathWithQuery.startsWith("/v1/builds?")) {
        assert.match(req.pathWithQuery, /filter\[preReleaseVersion\.platform\]=IOS/);
        assert.match(req.pathWithQuery, /filter\[preReleaseVersion\.version\]=1\.0\.0/);
        buildPolls += 1;
        if (buildPolls === 1) return jsonResponse(200, { data: [] });
        if (buildPolls === 2) {
          return jsonResponse(200, {
            data: [{ id: "build-1", type: "builds", attributes: { version: "29946826", processingState: "PROCESSING" } }],
          });
        }
        return null;
      }
      if (req.method === "GET" && req.pathWithQuery.startsWith("/v1/builds/build-1/betaBuildLocalizations")) {
        return jsonResponse(200, { data: [] });
      }
      if (req.method === "POST" && req.pathWithQuery === "/v1/betaBuildLocalizations") {
        return jsonResponse(201, { data: { id: "loc-1", type: "betaBuildLocalizations" } });
      }
      if (req.method === "GET" && req.pathWithQuery === "/v1/builds/build-1/buildBetaDetail") {
        detailReads += 1;
        return jsonResponse(200, {
          data: {
            id: "detail-1",
            type: "buildBetaDetails",
            attributes: {
              autoNotifyEnabled: detailReads > 1,
              externalBuildState: detailReads >= 4 ? "WAITING_FOR_BETA_REVIEW" : "READY_FOR_BETA_SUBMISSION",
            },
          },
        });
      }
      if (req.method === "PATCH" && req.pathWithQuery === "/v1/buildBetaDetails/detail-1") {
        return jsonResponse(200, { data: { id: "detail-1", type: "buildBetaDetails" } });
      }
      if (req.method === "GET" && req.pathWithQuery === "/v1/builds/build-1/betaAppReviewSubmission") {
        return jsonResponse(404, { errors: [{ code: "NOT_FOUND" }] });
      }
      if (req.method === "POST" && req.pathWithQuery === "/v1/betaAppReviewSubmissions") {
        return jsonResponse(201, { data: { id: "sub-1", type: "betaAppReviewSubmissions" } });
      }
      return null;
    });

    const result = await distributeBuildToExternalGroup({ ...harness.options, shortVersion: "1.0.0" });
    assert.equal(result.outcome, "in_review");
    assert.equal(result.autoNotifyEnabled, true);
    assert.equal(result.externalBuildState, "WAITING_FOR_BETA_REVIEW");
    assert.deepEqual(harness.sleeps, [10_000, 10_000]);

    const patchIdx = harness.requests.findIndex((r) => r.method === "PATCH" && r.pathWithQuery === "/v1/buildBetaDetails/detail-1");
    const attachIdx = harness.requests.findIndex((r) => r.method === "POST" && r.pathWithQuery === "/v1/betaGroups/grp-ext/relationships/builds");
    assert.ok(patchIdx >= 0 && attachIdx > patchIdx);

    const iats = harness.requests
      .filter((r) => r.method === "GET" && r.pathWithQuery.startsWith("/v1/builds?"))
      .map((r) => {
        const token = (r.authHeader ?? "").replace(/^Bearer\s+/, "");
        return (JSON.parse(Buffer.from(token.split(".")[1] ?? "", "base64url").toString("utf8")) as { iat: number }).iat;
      });
    assert.equal(iats.length, 3);
    assert.ok((iats[1] ?? 0) > (iats[0] ?? 0) && (iats[2] ?? 0) > (iats[1] ?? 0));
  });

  it("handles BETA_APPROVED (autoNotify true vs false, and non-replay on ambiguous 500)", async () => {
    // 0-tester Public Link case: BETA_APPROVED + autoNotifyEnabled=true -> no buildBetaNotifications POST
    const liveApproved = createMockHarness((req) =>
      req.pathWithQuery === "/v1/builds/build-1/buildBetaDetail"
        ? jsonResponse(200, {
            data: { id: "detail-1", type: "buildBetaDetails", attributes: { autoNotifyEnabled: true, externalBuildState: "BETA_APPROVED" } },
          })
        : null,
    );
    const r1 = await distributeBuildToExternalGroup(liveApproved.options);
    assert.equal(r1.outcome, "beta_approved");
    assert.equal(liveApproved.requests.some((r) => r.pathWithQuery === "/v1/buildBetaNotifications"), false);

    // BETA_APPROVED + autoNotifyEnabled=false -> notifies once -> IN_BETA_TESTING
    let notified = false;
    const manualNotify = createMockHarness((req) => {
      if (req.pathWithQuery === "/v1/builds/build-1/buildBetaDetail") {
        return jsonResponse(200, {
          data: {
            id: "detail-1",
            type: "buildBetaDetails",
            attributes: { autoNotifyEnabled: false, externalBuildState: notified ? "IN_BETA_TESTING" : "BETA_APPROVED" },
          },
        });
      }
      if (req.method === "PATCH" && req.pathWithQuery === "/v1/buildBetaDetails/detail-1") {
        return jsonResponse(409, { errors: [{ code: "STATE_ERROR", title: "Immutable" }] });
      }
      if (req.method === "POST" && req.pathWithQuery === "/v1/buildBetaNotifications") {
        notified = true;
        return jsonResponse(201, { data: { id: "notif-1", type: "buildBetaNotifications" } });
      }
      return null;
    });
    const r2 = await distributeBuildToExternalGroup(manualNotify.options);
    assert.equal(r2.outcome, "in_beta_testing");
    assert.equal(manualNotify.requests.filter((r) => r.pathWithQuery === "/v1/buildBetaNotifications").length, 1);

    // BETA_APPROVED + autoNotifyEnabled=false where PATCH flips it to true before attach -> no redundant notification POST
    let patchedAutoNotify = false;
    const patchedBeforeAttach = createMockHarness((req) => {
      if (req.pathWithQuery === "/v1/builds/build-1/buildBetaDetail") {
        return jsonResponse(200, {
          data: {
            id: "detail-1",
            type: "buildBetaDetails",
            attributes: { autoNotifyEnabled: patchedAutoNotify, externalBuildState: "BETA_APPROVED" },
          },
        });
      }
      if (req.method === "PATCH" && req.pathWithQuery === "/v1/buildBetaDetails/detail-1") {
        patchedAutoNotify = true;
        return jsonResponse(200, { data: { id: "detail-1", type: "buildBetaDetails" } });
      }
      return null;
    });
    const rPatched = await distributeBuildToExternalGroup(patchedBeforeAttach.options);
    assert.equal(rPatched.outcome, "beta_approved");
    assert.equal(patchedBeforeAttach.requests.some((r) => r.pathWithQuery === "/v1/buildBetaNotifications"), false);

    // Ambiguous 500 on notification POST -> never replays, fails with ambiguous error
    const ambiguousNotify = createMockHarness((req) => {
      if (req.pathWithQuery === "/v1/builds/build-1/buildBetaDetail") {
        return jsonResponse(200, {
          data: { id: "detail-1", type: "buildBetaDetails", attributes: { autoNotifyEnabled: false, externalBuildState: "BETA_APPROVED" } },
        });
      }
      if (req.method === "PATCH" && req.pathWithQuery === "/v1/buildBetaDetails/detail-1") {
        return jsonResponse(409, { errors: [{ code: "STATE_ERROR" }] });
      }
      if (req.method === "POST" && req.pathWithQuery === "/v1/buildBetaNotifications") {
        return jsonResponse(500, { errors: [{ code: "INTERNAL_ERROR" }] });
      }
      return null;
    });
    await assert.rejects(() => distributeBuildToExternalGroup(ambiguousNotify.options), /Ambiguous outcome.*did not retry/);
    assert.equal(ambiguousNotify.requests.filter((r) => r.pathWithQuery === "/v1/buildBetaNotifications").length, 1);
  });

  it("reconciles 409 on group attach via /v1/builds?filter[id]&filter[betaGroups] and verifies 409 review submissions", async () => {
    for (const alreadyAttached of [true, false]) {
      const h = createMockHarness((req) => {
        if (req.pathWithQuery.startsWith("/v1/builds?filter[id]=build-1&filter[betaGroups]=grp-ext")) {
          return jsonResponse(200, { data: alreadyAttached ? [{ id: "build-1", type: "builds" }] : [] });
        }
        if (req.method === "POST" && req.pathWithQuery === "/v1/betaGroups/grp-ext/relationships/builds") {
          return jsonResponse(409, { errors: [{ code: "ENTITY_ERROR", title: "Conflict" }] });
        }
        return null;
      });
      if (alreadyAttached) {
        assert.equal((await distributeBuildToExternalGroup(h.options)).outcome, "in_beta_testing");
      } else {
        await assert.rejects(() => distributeBuildToExternalGroup(h.options), /HTTP 409/);
      }
    }

    for (const existingReviewState of ["WAITING_FOR_REVIEW", null]) {
      const h = createMockHarness((req) => {
        if (req.pathWithQuery === "/v1/builds/build-1/buildBetaDetail") {
          return jsonResponse(200, {
            data: { id: "detail-1", type: "buildBetaDetails", attributes: { autoNotifyEnabled: true, externalBuildState: "READY_FOR_BETA_SUBMISSION" } },
          });
        }
        if (req.pathWithQuery === "/v1/builds/build-1/betaAppReviewSubmission") {
          return existingReviewState
            ? jsonResponse(200, { data: { id: "sub-1", type: "betaAppReviewSubmissions", attributes: { betaReviewState: existingReviewState } } })
            : jsonResponse(404, { errors: [{ code: "NOT_FOUND" }] });
        }
        if (req.method === "POST" && req.pathWithQuery === "/v1/betaAppReviewSubmissions") {
          return jsonResponse(409, { errors: [{ code: "STATE_ERROR", detail: "Missing beta app review contact email" }] });
        }
        return null;
      });
      if (existingReviewState) {
        assert.equal((await distributeBuildToExternalGroup(h.options)).outcome, "in_review");
      } else {
        await assert.rejects(() => distributeBuildToExternalGroup(h.options), /Missing beta app review contact email/);
      }
    }
  });

  it("handles WAITING_FOR_BETA_REVIEW, IN_BETA_REVIEW, READY_FOR_BETA_TESTING, compliance wait recovery, and timeout", async () => {
    for (const reviewState of ["WAITING_FOR_BETA_REVIEW", "IN_BETA_REVIEW"]) {
      const h = createMockHarness((req) =>
        req.pathWithQuery === "/v1/builds/build-1/buildBetaDetail"
          ? jsonResponse(200, {
              data: { id: "detail-1", type: "buildBetaDetails", attributes: { autoNotifyEnabled: true, externalBuildState: reviewState } },
            })
          : null,
      );
      const res = await distributeBuildToExternalGroup({ ...h.options, groupTarget: "grp-ext" });
      assert.equal(res.outcome, "in_review");
    }

    // READY_FOR_BETA_TESTING with APPROVED submission and autoNotifyEnabled=true -> beta_approved
    const readyTest = createMockHarness((req) => {
      if (req.pathWithQuery === "/v1/builds/build-1/buildBetaDetail") {
        return jsonResponse(200, {
          data: { id: "detail-1", type: "buildBetaDetails", attributes: { autoNotifyEnabled: true, externalBuildState: "READY_FOR_BETA_TESTING" } },
        });
      }
      if (req.pathWithQuery === "/v1/builds/build-1/betaAppReviewSubmission") {
        return jsonResponse(200, {
          data: { id: "sub-1", type: "betaAppReviewSubmissions", attributes: { betaReviewState: "APPROVED" } },
        });
      }
      return null;
    });
    assert.equal((await distributeBuildToExternalGroup(readyTest.options)).outcome, "beta_approved");

    // IN_EXPORT_COMPLIANCE_REVIEW -> recovers after brief wait
    let complianceReads = 0;
    const compliance = createMockHarness((req) => {
      if (req.pathWithQuery === "/v1/builds/build-1/buildBetaDetail") {
        complianceReads += 1;
        return jsonResponse(200, {
          data: {
            id: "detail-1",
            type: "buildBetaDetails",
            attributes: { autoNotifyEnabled: true, externalBuildState: complianceReads === 1 ? "IN_EXPORT_COMPLIANCE_REVIEW" : "IN_BETA_TESTING" },
          },
        });
      }
      return null;
    });
    assert.equal((await distributeBuildToExternalGroup(compliance.options)).outcome, "in_beta_testing");
    assert.deepEqual(compliance.sleeps, [5_000]);

    // Build processing poll timeout
    const timeoutH = createMockHarness((req) =>
      req.pathWithQuery.startsWith("/v1/builds?")
        ? jsonResponse(200, { data: [{ id: "build-1", type: "builds", attributes: { version: "29946826", processingState: "PROCESSING" } }] })
        : null,
    );
    await assert.rejects(
      () => distributeBuildToExternalGroup({ ...timeoutH.options, pollTimeoutMs: 25_000, pollIntervalMs: 10_000 }),
      /Timed out waiting for build 29946826/,
    );
  });

  it("refuses internal groups, duplicate builds/groups, failed processing, and terminal bad states", async () => {
    const internalH = createMockHarness((req) =>
      req.pathWithQuery.startsWith("/v1/apps/app-1/betaGroups")
        ? jsonResponse(200, { data: [{ id: "grp-int", type: "betaGroups", attributes: { name: "GOAT 2 Beta", isInternalGroup: true } }] })
        : null,
    );
    await assert.rejects(() => distributeBuildToExternalGroup(internalH.options), /internal TestFlight group/);

    const dupBuilds = createMockHarness((req) =>
      req.pathWithQuery.startsWith("/v1/builds?")
        ? jsonResponse(200, {
            data: [
              { id: "b1", type: "builds", attributes: { version: "29946826", processingState: "VALID" } },
              { id: "b2", type: "builds", attributes: { version: "29946826", processingState: "VALID" } },
            ],
          })
        : null,
    );
    await assert.rejects(() => distributeBuildToExternalGroup(dupBuilds.options), /Multiple iOS builds/);

    const dupGroups = createMockHarness((req) =>
      req.pathWithQuery.startsWith("/v1/apps/app-1/betaGroups")
        ? jsonResponse(200, {
            data: [
              { id: "g1", type: "betaGroups", attributes: { name: "GOAT 2 Beta", isInternalGroup: false } },
              { id: "g2", type: "betaGroups", attributes: { name: "GOAT 2 Beta", isInternalGroup: false } },
            ],
          })
        : null,
    );
    await assert.rejects(() => distributeBuildToExternalGroup(dupGroups.options), /Multiple TestFlight beta groups/);

    const failedProc = createMockHarness((req) =>
      req.pathWithQuery.startsWith("/v1/builds?")
        ? jsonResponse(200, { data: [{ id: "b1", type: "builds", attributes: { version: "29946826", processingState: "FAILED" } }] })
        : null,
    );
    await assert.rejects(() => distributeBuildToExternalGroup(failedProc.options), /processingState=FAILED/);

    for (const badState of ["MISSING_EXPORT_COMPLIANCE", "BETA_REJECTED", "EXPIRED", "IN_EXPORT_COMPLIANCE_REVIEW"]) {
      const h = createMockHarness((req) =>
        req.pathWithQuery === "/v1/builds/build-1/buildBetaDetail"
          ? jsonResponse(200, {
              data: { id: "detail-1", type: "buildBetaDetails", attributes: { autoNotifyEnabled: true, externalBuildState: badState } },
            })
          : null,
      );
      await assert.rejects(() => distributeBuildToExternalGroup(h.options), new RegExp(badState));
    }
  });

  it("retries 429/503 on GET, blocks redirects/malicious pagination/http baseUrl, and redacts credentials in errors", async () => {
    let appAttempts = 0;
    const retryH = createMockHarness((req) => {
      if (req.pathWithQuery.startsWith("/v1/apps?")) {
        appAttempts += 1;
        if (appAttempts === 1) return jsonResponse(429, { errors: [] }, { "retry-after": "3" });
        if (appAttempts === 2) return jsonResponse(503, { errors: [] });
        return null;
      }
      if (req.pathWithQuery.startsWith("/v1/apps/app-1/betaGroups") && !req.pathWithQuery.includes("cursor=2")) {
        return jsonResponse(200, {
          data: [],
          links: { next: `${DEFAULT_ASC_BASE_URL}/v1/apps/app-1/betaGroups?limit=200&cursor=2` },
        });
      }
      return null;
    });
    assert.equal((await distributeBuildToExternalGroup(retryH.options)).outcome, "in_beta_testing");
    assert.deepEqual(retryH.sleeps, [3000, 2000]);

    const redirectH = createMockHarness(() => new Response(null, { status: 302, headers: { location: "https://evil.example/steal" } }));
    await assert.rejects(() => distributeBuildToExternalGroup(redirectH.options), /Refused unexpected HTTP 302 redirect/);

    const ssrfH = createMockHarness(() =>
      jsonResponse(200, { data: [], links: { next: "https://evil.example/v1/apps?filter[bundleId]=si.goat.goat2.mobile" } }),
    );
    await assert.rejects(() => distributeBuildToExternalGroup(ssrfH.options), /Refused cross-origin or invalid/);
    assert.equal(ssrfH.requests.length, 1);

    const insecureH = createMockHarness(() => null);
    await assert.rejects(
      () => distributeBuildToExternalGroup({ ...insecureH.options, baseUrl: "http://api.appstoreconnect.apple.com" }),
      /must use HTTPS/,
    );

    const secretJwt = signAscJwt({ keyId: TEST_CREDS.keyId, issuerId: TEST_CREDS.issuerId, privateKey: TEST_PEM, nowMs: BASE_NOW });
    const redactionH = createMockHarness(() =>
      jsonResponse(401, {
        errors: [{ code: "NOT_AUTHORIZED", title: "Auth failed", detail: `Bad Authorization: Bearer ${secretJwt} ${TEST_PEM}` }],
      }),
    );
    await assert.rejects(
      () => distributeBuildToExternalGroup(redactionH.options),
      (error: unknown) =>
        error instanceof AscApiError &&
        !error.message.includes(secretJwt) &&
        !error.message.includes("BEGIN PRIVATE KEY") &&
        error.cause === undefined,
    );
  });

  it("requires shortVersion or ascBuildId, aborts stalled JSON bodies, fails closed on terminal post-submit states, and does not replay 429 on POST", async () => {
    // P1-1: require shortVersion or ascBuildId
    const noVer = createMockHarness(() => null);
    await assert.rejects(
      () => distributeBuildToExternalGroup({ ...noVer.options, shortVersion: undefined, ascBuildId: undefined }),
      /shortVersion .* or ascBuildId is required/,
    );
    const byId = createMockHarness((req) => {
      if (req.pathWithQuery.startsWith("/v1/builds?")) {
        assert.match(req.pathWithQuery, /filter\[id\]=build-1/);
        return jsonResponse(200, {
          data: [{ id: "build-1", type: "builds", attributes: { version: "29946826", processingState: "VALID" } }],
        });
      }
      return null;
    });
    assert.equal(
      (await distributeBuildToExternalGroup({ ...byId.options, shortVersion: undefined, ascBuildId: "build-1" })).outcome,
      "in_beta_testing",
    );

    // P1-3: abort timer stays active during response.json() body read (stalled body on POST -> ambiguous, no replay)
    let notifCalls = 0;
    const stalledBody = createMockHarness((req) => {
      if (req.pathWithQuery === "/v1/builds/build-1/buildBetaDetail") {
        return jsonResponse(200, {
          data: { id: "detail-1", type: "buildBetaDetails", attributes: { autoNotifyEnabled: false, externalBuildState: "BETA_APPROVED" } },
        });
      }
      if (req.method === "PATCH" && req.pathWithQuery === "/v1/buildBetaDetails/detail-1") {
        return jsonResponse(409, { errors: [{ code: "STATE_ERROR" }] });
      }
      if (req.method === "POST" && req.pathWithQuery === "/v1/buildBetaNotifications") {
        notifCalls += 1;
        return null;
      }
      return null;
    });
    const origFetch = stalledBody.options.fetchImpl;
    await assert.rejects(
      () =>
        distributeBuildToExternalGroup({
          ...stalledBody.options,
          requestTimeoutMs: 25,
          fetchImpl: async (url, init) => {
            if (url.endsWith("/v1/buildBetaNotifications")) {
              notifCalls += 1;
              return {
                ok: true,
                status: 201,
                headers: new Headers({ "content-type": "application/json" }),
                json: () =>
                  new Promise((_, reject) => {
                    init.signal?.addEventListener("abort", () => reject(new Error("aborted")));
                  }),
              } as unknown as Response;
            }
            return origFetch(url, init);
          },
        }),
      /Ambiguous outcome sending TestFlight notification/,
    );
    assert.equal(notifCalls, 1);

    // P1-4: post-submission reconciliation MUST NOT treat APPROVED review state as success if externalBuildState is terminal bad
    let submitCalled = false;
    const terminalAfterSubmit = createMockHarness((req) => {
      if (req.pathWithQuery === "/v1/builds/build-1/buildBetaDetail") {
        return jsonResponse(200, {
          data: {
            id: "detail-1",
            type: "buildBetaDetails",
            attributes: { autoNotifyEnabled: true, externalBuildState: submitCalled ? "EXPIRED" : "READY_FOR_BETA_SUBMISSION" },
          },
        });
      }
      if (req.pathWithQuery === "/v1/builds/build-1/betaAppReviewSubmission") {
        return submitCalled
          ? jsonResponse(200, { data: { id: "sub-1", type: "betaAppReviewSubmissions", attributes: { betaReviewState: "APPROVED" } } })
          : jsonResponse(404, { errors: [{ code: "NOT_FOUND" }] });
      }
      if (req.method === "POST" && req.pathWithQuery === "/v1/betaAppReviewSubmissions") {
        submitCalled = true;
        return jsonResponse(409, { errors: [{ code: "STATE_ERROR" }] });
      }
      return null;
    });
    await assert.rejects(() => distributeBuildToExternalGroup(terminalAfterSubmit.options), /EXPIRED/);

    // P2-1: HTTP 429 on POST is NOT automatically replayed
    const post429 = createMockHarness((req) => {
      if (req.method === "POST" && req.pathWithQuery === "/v1/betaGroups/grp-ext/relationships/builds") {
        return jsonResponse(429, { errors: [{ code: "RATE_LIMIT_EXCEEDED" }] }, { "retry-after": "1" });
      }
      return null;
    });
    await assert.rejects(() => distributeBuildToExternalGroup(post429.options), /HTTP 429/);
    assert.equal(
      post429.requests.filter((r) => r.method === "POST" && r.pathWithQuery === "/v1/betaGroups/grp-ext/relationships/builds").length,
      1,
    );
  });
});
