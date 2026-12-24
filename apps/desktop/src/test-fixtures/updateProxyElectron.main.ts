// Electron main of updates/updateProxy.electron.test.ts, which bundles and starts it. Runs the real updater adapter with
// the network client the app gives it, once per scenario in PLAN, and prints one result line each. The update servers and
// the proxies live in the test process.
import { readFileSync } from "node:fs";
import { app, net, session } from "electron";
import { createElectronUpdaterAdapter } from "../updates/ElectronUpdaterAdapter.ts";
import { describeUpdateErrorCause } from "../updates/updateFailures.ts";
import { createUpdateFetch } from "../updates/updateFetch.ts";

export interface UpdateProxyScenario {
  readonly name: string;
  /** The environment the updater reads its proxy from (hostEnv in the app). */
  readonly env: Readonly<Record<string, string>>;
  readonly feed: string;
  readonly currentVersion: string;
  readonly cacheDir: string;
  readonly timeoutMs?: number;
  /** Stop after the check. */
  readonly checkOnly?: boolean;
  /** Fetch this URL, read its first bytes and cancel, instead of updating. */
  readonly cancel?: string;
}

export interface UpdateProxyPlan {
  readonly certificateFingerprint: string;
  readonly publicKeyPem: string;
  readonly scenarios: readonly UpdateProxyScenario[];
}

export interface UpdateProxyResult {
  readonly name: string;
  readonly file: string | null;
  readonly error: string | null;
  readonly errorName: string | null;
  readonly log: readonly string[];
  readonly partitions: readonly string[];
}

const plan = JSON.parse(readFileSync(process.env.UPDATE_PROXY_PLAN ?? "", "utf8")) as UpdateProxyPlan;

async function run(scenario: UpdateProxyScenario): Promise<UpdateProxyResult> {
  const log: string[] = [];
  const partitions: string[] = [];
  const fetch = createUpdateFetch({
    request: (options) => net.request(options),
    fromPartition: (partition, options) => {
      // A scenario stands for one app run, so each gets sessions of its own.
      const own = session.fromPartition(`${scenario.name}:${partition}`, options);
      partitions.push(partition);
      // The test's own certificate only; everything else keeps Chromium's verdict.
      own.setCertificateVerifyProc((request, callback) =>
        callback(request.certificate.fingerprint === plan.certificateFingerprint ? 0 : -3));
      return own;
    },
    env: () => scenario.env,
    log: (line) => log.push(line),
  });
  const answer = (file: string | null, error: unknown): UpdateProxyResult => ({
    name: scenario.name,
    file,
    error: error === null ? null : describeUpdateErrorCause(error),
    errorName: error === null ? null : (error as Error).constructor.name,
    log,
    partitions,
  });
  try {
    if (scenario.cancel !== undefined) {
      const response = await fetch(scenario.cancel, { method: "GET", redirect: "manual", signal: AbortSignal.timeout(10_000) });
      const reader = response.body?.getReader();
      if (reader === undefined) throw new Error("the response has no body");
      await reader.read();
      await reader.cancel();
      return answer(null, null);
    }
    const adapter = createElectronUpdaterAdapter({
      currentVersion: scenario.currentVersion,
      cacheDir: scenario.cacheDir,
      feedBaseUrl: scenario.feed,
      platform: "linux",
      arch: "x64",
      osVersion: null,
      isPackaged: true,
      requireSignature: true,
      requireSignedManifest: true,
      trustedPublicKeysPem: [plan.publicKeyPem],
      mldsa65PublicKeyPem: null,
      ...(scenario.timeoutMs !== undefined ? { requestTimeoutMs: scenario.timeoutMs } : {}),
      fetch,
      log: (line) => log.push(line),
    });
    await adapter.checkForUpdates();
    return answer(scenario.checkOnly === true ? null : ((await adapter.downloadUpdate())[0] ?? null), null);
  } catch (error) {
    return answer(null, error);
  }
}

void app.whenReady().then(async () => {
  for (const scenario of plan.scenarios) console.log("UPDATE_PROXY_RESULT " + JSON.stringify(await run(scenario)));
  app.exit(0);
});
