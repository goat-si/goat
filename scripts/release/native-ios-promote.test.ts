import * as NodeAssert from "node:assert/strict";
import * as NodeChild from "node:child_process";
import * as NodeCrypto from "node:crypto";
import * as NodeFS from "node:fs";
import { describe, it } from "node:test";
import { fileURLToPath } from "node:url";
import {
  describePlan,
  environmentProblem,
  iosPromotionConfig,
  NATIVE_IOS_CHECK,
  parseIosReleaseTag,
  promoteToTestFlight,
  PromotionRefused,
  readDeclaredRelease,
  storeToken,
  verifySource,
  type GitHubRead,
  type SourceInput,
  type StoreRequest,
  type TestFlightInput,
} from "./native-ios-promote.ts";

const SHA = "a".repeat(40);
const read = (path: string): string => NodeFS.readFileSync(new URL("../../" + path, import.meta.url), "utf8");
const WORKFLOW = read(".github/workflows/native-ios-promote.yml");
const refused = (pattern: RegExp) => (error: unknown): boolean => error instanceof PromotionRefused && pattern.test(error.message);

const ENVIRONMENT = {
  deployment_branch_policy: { protected_branches: false, custom_branch_policies: true },
  protection_rules: [{ type: "branch_policy" }, { type: "required_reviewers", prevent_self_review: true, reviewers: [{ type: "User" }] }],
};
const POLICIES = { branch_policies: [{ name: "goat2-ios-v*", type: "tag" }] };
const RULESET = {
  id: 7, target: "tag", enforcement: "active", conditions: { ref_name: { include: ["refs/tags/goat2-ios-v*"], exclude: [] } },
  rules: [{ type: "creation" }, { type: "update" }, { type: "deletion" }],
};
const RUN = { id: 5, head_sha: SHA, event: "workflow_dispatch", path: ".github/workflows/native-ios.yml" };
const JOB = { name: NATIVE_IOS_CHECK, conclusion: "success" };

type Answer = Awaited<ReturnType<GitHubRead>>;
function github(changes: { compare?: string; runs?: Answer; jobs?: Answer; environment?: Answer; policies?: Answer; ruleset?: Answer } = {}): GitHubRead {
  return async (path) => {
    if (path.includes("/compare/goat2...")) return { status: changes.compare ?? "behind" };
    if (path.includes("/actions/workflows/native-ios.yml/runs?")) return { workflow_runs: changes.runs ?? [RUN] };
    if (path.includes("/actions/runs/5/jobs?")) return { jobs: changes.jobs ?? [JOB] };
    if (path.includes("/rulesets?")) return [{ id: 7, target: "tag" }];
    if (path.includes("/rulesets/7")) return changes.ruleset ?? RULESET;
    if (path.includes("/deployment-branch-policies")) return changes.policies ?? POLICIES;
    if (path.includes("/environments/")) return changes.environment === undefined ? ENVIRONMENT : changes.environment;
    throw new Error("unexpected " + path);
  };
}
const SOURCE: SourceInput = {
  tag: "goat2-ios-v1.0.0-b31", sha: SHA, repository: "goat-si/goat", declared: { version: "1.0.0", build: "31" }, execute: true, promotionSwitch: "true",
};

describe("native iOS promotion source", () => {
  it("reads the version, build and bundle id the app declares", () => {
    const declared = readDeclaredRelease(read("apps/mobile-ios/project.yml"), read("apps/mobile-ios/Configs/Preview.xcconfig"));
    NodeAssert.match(declared.version, /^\d+\.\d+\.\d+$/u);
    NodeAssert.match(declared.build, /^[1-9]\d*$/u);
    NodeAssert.equal(declared.bundleId, "si.goat.goat2.native");
    NodeAssert.deepEqual(iosPromotionConfig("stable"), { scheme: "GOAT2ProductionCutover", xcconfig: "ProductionCutover.xcconfig", bundleId: "si.goat.goat2.mobile", ascAppId: "6841968709", defaultTestFlightGroup: "GOAT 2 Beta" });
    const stable = readDeclaredRelease(read("apps/mobile-ios/project.yml"), read("apps/mobile-ios/Configs/ProductionCutover.xcconfig"), "stable");
    NodeAssert.equal(stable.bundleId, "si.goat.goat2.mobile");
    NodeAssert.throws(() => readDeclaredRelease("", ""), refused(/exactly one MARKETING_VERSION/u));
  });

  it("accepts only an exact release tag", () => {
    NodeAssert.deepEqual(parseIosReleaseTag("goat2-ios-v1.2.3-b45"), { version: "1.2.3", build: "45" });
    for (const tag of ["", "goat2", "goat2-v1.0.0", "goat2-ios-v1.0-b31", "goat2-ios-v1.0.0-b031", "goat2-ios-v1.0.0-b31-x", "goat2-ios-v1.0.0-b31\nx"]) {
      NodeAssert.throws(() => parseIosReleaseTag(tag), refused(/tag named/u), tag);
    }
  });

  it("passes a tag that matches the app, on goat2, with a green native job and a protected environment", async () => {
    NodeAssert.deepEqual(await verifySource(SOURCE, github()), { version: "1.0.0", build: "31", environmentReady: true, environmentProblem: null });
    NodeAssert.equal((await verifySource(SOURCE, github({ compare: "identical" }))).environmentReady, true);
  });

  it("checks the selected App Store Connect identity for stable source verification", async () => {
    const stable = { ...SOURCE, channel: "stable" as const, declaredBundleId: "si.goat.goat2.mobile", ascAppId: "6841968709" };
    NodeAssert.equal((await verifySource(stable, github())).environmentReady, true);
    await NodeAssert.rejects(verifySource({ ...stable, declaredBundleId: "si.goat.goat2.native" }, github()), refused(/does not belong/u));
    await NodeAssert.rejects(verifySource({ ...stable, ascAppId: "6849753575" }, github()), refused(/App Store Connect App ID/u));
  });

  it("refuses another build, a commit off goat2 and a native job that did not run and pass on it", async () => {
    await NodeAssert.rejects(verifySource({ ...SOURCE, tag: "goat2-ios-v1.0.0-b30" }, github()), refused(/does not match/u));
    for (const compare of ["ahead", "diverged", ""]) await NodeAssert.rejects(verifySource(SOURCE, github({ compare })), refused(/not on goat2/u));
    for (const changes of [
      { runs: [] }, { runs: [{ ...RUN, head_sha: "b".repeat(40) }] }, { runs: [{ ...RUN, event: "pull_request" }] },
      { runs: [{ ...RUN, path: ".github/workflows/other.yml" }] }, { jobs: [] }, { jobs: [{ ...JOB, conclusion: "skipped" }] },
      { jobs: [{ ...JOB, name: "Native iOS fast static check" }] },
    ]) await NodeAssert.rejects(verifySource(SOURCE, github(changes)), refused(/has not passed/u));
  });

  it("trusts the environment only with exactly the tag rule, another reviewer and protected tags", async () => {
    NodeAssert.equal(environmentProblem(ENVIRONMENT, POLICIES, [RULESET]), null);
    const open = { ...ENVIRONMENT, deployment_branch_policy: null };
    NodeAssert.match(environmentProblem(open, POLICIES, [RULESET]) ?? "", /which refs/u);
    for (const branch_policies of [
      [], [{ name: "*", type: "branch" }], [{ name: "goat2-ios-v*", type: "branch" }], [{ name: "*", type: "tag" }],
      [...POLICIES.branch_policies, { name: "goat2", type: "branch" }],
    ]) NodeAssert.match(environmentProblem(ENVIRONMENT, { branch_policies }, [RULESET]) ?? "", /tag pattern/u);
    for (const protection_rules of [[], [{ type: "required_reviewers", reviewers: [] }]]) {
      NodeAssert.match(environmentProblem({ ...ENVIRONMENT, protection_rules }, POLICIES, [RULESET]) ?? "", /reviewer/u);
    }
    const protection_rules = [{ type: "required_reviewers", reviewers: [{ type: "User" }] }];
    NodeAssert.match(environmentProblem({ ...ENVIRONMENT, protection_rules }, POLICIES, [RULESET]) ?? "", /may approve it/u);
    for (const ruleset of [
      { ...RULESET, enforcement: "evaluate" }, { ...RULESET, target: "branch" }, { ...RULESET, rules: RULESET.rules.slice(1) },
      { ...RULESET, conditions: { ref_name: { include: ["refs/tags/goat2-v*"], exclude: [] } } },
      { ...RULESET, conditions: { ref_name: { include: ["~ALL"], exclude: ["refs/tags/goat2-ios-v9*"] } } },
    ]) {
      NodeAssert.match(environmentProblem(ENVIRONMENT, POLICIES, [ruleset]) ?? "", /no active ruleset/u);
      await NodeAssert.rejects(verifySource(SOURCE, github({ ruleset })), refused(/no active ruleset/u));
    }
  });

  it("stops a real run without the switch or the environment, and lets a dry run say so", async () => {
    for (const promotionSwitch of ["", "false", "TRUE"]) await NodeAssert.rejects(verifySource({ ...SOURCE, promotionSwitch }, github()), refused(/Promotion is off/u));
    await NodeAssert.rejects(verifySource(SOURCE, github({ environment: null })), refused(/does not exist/u));
    const dry = await verifySource({ ...SOURCE, execute: false, promotionSwitch: "" }, github({ environment: null }));
    NodeAssert.deepEqual([dry.environmentReady, dry.environmentProblem], [false, "it does not exist"]);
  });
});

interface StoreWorld {
  build?: Record<string, unknown>;
  detail?: Record<string, unknown>;
  group?: Record<string, unknown>;
  member?: boolean;
  builds?: number;
  loses?: boolean;
  appBundleId?: string;
  appId?: string;
}
function appStore(world: StoreWorld = {}): { readonly store: StoreRequest; readonly posts: [string, unknown][] } {
  const posts: [string, unknown][] = [];
  let member = world.member === true;
  const build = {
    type: "builds", id: "build-1",
    attributes: { version: "31", processingState: "VALID", expired: false, uploadedDate: "2026-12-24T00:00:00Z", ...world.build },
    relationships: { buildBetaDetail: { data: { type: "buildBetaDetails", id: "detail-1" } } },
  };
  const answer = async (method: string, path: string, body?: unknown): Promise<unknown> => {
    if (method === "POST") {
      posts.push([path, body]);
      member = world.loses !== true;
      return null;
    }
    const url = new URL(path, "https://store.test");
    if (url.pathname === "/v1/apps") {
      // The filter also returns apps whose id only starts with the asked one.
      return { data: [{ type: "apps", id: world.appId ?? "app-1", attributes: { bundleId: world.appBundleId ?? "si.goat.goat2.native" } }, { type: "apps", id: "app-2", attributes: { bundleId: "si.goat.goat2.native.dev" } }] };
    }
    if (url.pathname === "/v1/betaGroups") {
      NodeAssert.equal(url.searchParams.get("filter[app]"), world.appId ?? "app-1");
      return { data: [{ type: "betaGroups", id: "group-1", attributes: { name: "Friends", isInternalGroup: false, hasAccessToAllBuilds: null, ...world.group } }] };
    }
    if (url.searchParams.has("filter[betaGroups]")) return { data: member ? [build] : [] };
    NodeAssert.equal(url.searchParams.get("filter[preReleaseVersion.version]"), "1.0.0");
    return {
      data: Array.from({ length: world.builds ?? 1 }, () => build),
      included: [{ type: "buildBetaDetails", id: "detail-1", attributes: { internalBuildState: "IN_BETA_TESTING", externalBuildState: "BETA_APPROVED", autoNotifyEnabled: true, ...world.detail } }],
    };
  };
  return { store: answer as StoreRequest, posts };
}
const INPUT: TestFlightInput = { version: "1.0.0", build: "31", bundleId: "si.goat.goat2.native", group: "Friends", execute: true };

describe("native iOS promotion in TestFlight", () => {
  it("adds exactly this build to the group once", async () => {
    const { store, posts } = appStore();
    const plan = await promoteToTestFlight(INPUT, store);
    NodeAssert.deepEqual([plan.outcome, plan.buildId, plan.audience, plan.testersNotified], ["promoted", "build-1", "external", true]);
    NodeAssert.deepEqual(posts, [["/v1/betaGroups/group-1/relationships/builds", { data: [{ type: "builds", id: "build-1" }] }]]);
    NodeAssert.equal((await promoteToTestFlight(INPUT, store)).outcome, "already_promoted");
    NodeAssert.equal(posts.length, 1);
  });

  it("changes nothing in a dry run and shows whether testers would be told", async () => {
    const { store, posts } = appStore();
    const plan = await promoteToTestFlight({ ...INPUT, execute: false }, store);
    NodeAssert.equal(plan.outcome, "would_promote");
    NodeAssert.equal(posts.length, 0);
    const summary = describePlan({ version: "1.0.0", build: "31", tag: SOURCE.tag, sha: SHA }, plan);
    NodeAssert.match(summary, /Testers are notified \| yes/u);
    NodeAssert.match(summary, /does not say which commit/u);
  });

  it("treats an internal group that gets every build as done", async () => {
    const { store, posts } = appStore({ group: { isInternalGroup: true, hasAccessToAllBuilds: true } });
    NodeAssert.equal((await promoteToTestFlight(INPUT, store)).outcome, "already_promoted");
    NodeAssert.equal(posts.length, 0);
  });

  it("selects the Stable App Store Connect App ID and bundle ID", async () => {
    const { store } = appStore({ appBundleId: "si.goat.goat2.mobile", appId: "6841968709" });
    const plan = await promoteToTestFlight({ ...INPUT, bundleId: "si.goat.goat2.mobile", ascAppId: "6841968709", channel: "stable" }, store);
    NodeAssert.equal(plan.outcome, "promoted");
    await NodeAssert.rejects(promoteToTestFlight({ ...INPUT, bundleId: "si.goat.goat2.mobile", ascAppId: "6849753575", channel: "stable" }, store), refused(/expected 6849753575/u));
  });

  it("refuses a build that is not ready, and never submits one for review", async () => {
    const cases: [StoreWorld, RegExp][] = [
      [{ build: { processingState: "PROCESSING" } }, /not VALID/u],
      [{ build: { expired: true } }, /expired/u],
      [{ build: { expired: undefined } }, /expired/u],
      [{ detail: { externalBuildState: "READY_FOR_BETA_SUBMISSION" } }, /not ready for external/u],
      [{ detail: { externalBuildState: "BETA_REJECTED" } }, /not ready for external/u],
      [{ detail: { externalBuildState: undefined } }, /no testing state/u],
      [{ group: { isInternalGroup: true }, detail: { internalBuildState: "MISSING_EXPORT_COMPLIANCE" } }, /not ready for internal/u],
      [{ group: { name: "Friends and family" } }, /exactly one TestFlight group/u],
      [{ builds: 0 }, /exactly one build/u],
      [{ builds: 2 }, /exactly one build/u],
    ];
    for (const [world, reason] of cases) {
      const { store, posts } = appStore(world);
      await NodeAssert.rejects(promoteToTestFlight(INPUT, store), refused(reason), JSON.stringify(world));
      NodeAssert.equal(posts.length, 0);
    }
  });

  it("reports a request that App Store Connect accepted but did not apply", async () => {
    await NodeAssert.rejects(promoteToTestFlight(INPUT, appStore({ loses: true }).store), refused(/does not list/u));
  });

  it("ends a refused run with one error line and exit code 1", () => {
    const run = NodeChild.spawnSync(process.execPath, [fileURLToPath(new URL("./native-ios-promote.ts", import.meta.url)), "testflight"], {
      encoding: "utf8",
      env: { PATH: process.env["PATH"], RELEASE_TAG: "goat2", RELEASE_SHA: SHA },
    });
    NodeAssert.equal(run.status, 1);
    NodeAssert.match(run.stderr, /^::error::Run this workflow on a tag named [^\n]+\n$/u);
  });

  it("signs a short App Store Connect token", () => {
    const { privateKey, publicKey } = NodeCrypto.generateKeyPairSync("ec", { namedCurve: "P-256" });
    const token = storeToken({ keyId: "KEY", issuerId: "ISSUER", privateKeyPem: privateKey.export({ type: "pkcs8", format: "pem" }) as string }, 1_000_000);
    const [head = "", claims = "", signature = ""] = token.split(".");
    NodeAssert.deepEqual(JSON.parse(Buffer.from(head, "base64url").toString()), { alg: "ES256", kid: "KEY", typ: "JWT" });
    NodeAssert.deepEqual(JSON.parse(Buffer.from(claims, "base64url").toString()), { iss: "ISSUER", iat: 1000, exp: 1600, aud: "appstoreconnect-v1" });
    NodeAssert.ok(NodeCrypto.verify("sha256", Buffer.from(head + "." + claims), { key: publicKey, dsaEncoding: "ieee-p1363" }, Buffer.from(signature, "base64url")));
  });
});

describe("native-ios-promote.yml", () => {
  const [head = "", jobs = ""] = WORKFLOW.split("\njobs:\n");
  const [verify = "", testflight = ""] = jobs.split("\n  testflight:\n");

  it("starts by hand only, as a dry run, with a read-only token", () => {
    const triggers = /\non:\n([\s\S]*?)\npermissions:/u.exec(head)?.[1] ?? "";
    NodeAssert.deepEqual(triggers.match(/^ {2}\w+:/gmu), ["  workflow_dispatch:"]);
    NodeAssert.match(triggers, /dry_run:\n(?: {8}.*\n)*? {8}default: true\n/u);
    NodeAssert.doesNotMatch(WORKFLOW, /: write\b/u);
    NodeAssert.match(verify, /if: github\.repository == 'goat-si\/goat'/u);
  });

  it("gives secrets only to the job behind the checked environment", () => {
    NodeAssert.doesNotMatch(head + verify, /\$\{\{[^}]*\bsecrets\b/u);
    NodeAssert.match(testflight, /\$\{\{ secrets\.ASC_PRIVATE_KEY \}\}/u);
    NodeAssert.doesNotMatch(verify, /\n {4}environment:/u);
    NodeAssert.match(testflight, /needs: \[verify_source\]\n {4}if: needs\.verify_source\.outputs\.environment_ready == 'true'\n {4}environment: goat2-ios-promote\n/u);
    NodeAssert.doesNotMatch(testflight, /always\(\)|cancelled\(\)|failure\(\)/u);
  });

  it("pins every action and keeps expressions out of the shell", () => {
    const uses = [...WORKFLOW.matchAll(/uses: (\S+)/gu)].map((match) => match[1] ?? "");
    NodeAssert.ok(uses.length > 0);
    for (const action of uses) NodeAssert.match(action, /@[0-9a-f]{40}$/u);
    for (const [, script = ""] of WORKFLOW.matchAll(/ {8}run: \|\n((?: {10}.*\n|\n)+)/gu)) NodeAssert.doesNotMatch(script, /\$\{\{/u);
  });

  it("executes only when the dry run is off and the switch is on", () => {
    NodeAssert.match(testflight, /if \[ "\$DRY_RUN" = "false" \] && \[ "\$GOAT2_IOS_PROMOTE" = "true" \]; then\n\s+args\+=\(--execute\)/u);
  });
});
