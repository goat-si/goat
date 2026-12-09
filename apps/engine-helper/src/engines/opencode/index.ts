import { execFile } from "node:child_process";
import { promisify } from "node:util";
import type { EngineModule } from "../../engine.ts";
import { fakeSdkPath } from "../../sdkLoader.ts";
import { OpenCodeSession } from "./session.ts";
import { client, externalServerUrl, sdk, startServer, verifyServerVersion, type OpenCodeServerTarget } from "./runtime.ts";
import { mergePlatformEnv, resolveOpenCodeLaunch } from "./windowsBinary.ts";
import { variantCapabilities } from "./variant.ts";
import { HelperError } from "../../protocol.ts";
import { OpenCode2Session } from "../opencode2/session.ts";
import { probeOpenCode2 } from "../opencode2/probe.ts";
import { selectOpenCodeRuntime, type ProbedOpenCode } from "../opencode2/select.ts";
import { generateOpenCode2Text } from "../opencode2/textGeneration.ts";
import { generateOpenCode1Text } from "./textGeneration.ts";
import { readOpenCodeGoUsageLimits, type OpenCodeUsageOutcome, type ReadOpenCodeGoUsageOptions } from "./usageLimits.ts";
import { openCode1Catalog } from "./catalog.ts";
import { probeCatalogFields } from "../../catalog.ts";
import type { LaunchSpec, ProbeParams, ProbeResult } from "../../protocol.ts";
import type { EngineHost } from "../../engine.ts";

const exec = promisify(execFile);
export interface OpenCode1ProbeDependencies {
  readGoUsage?: (options: ReadOpenCodeGoUsageOptions) => Promise<OpenCodeUsageOutcome>;
}

function externalProbeFailure(error: unknown, checkedAt: string, version: string | null = null): ProbeResult {
  const detail = error instanceof Error ? error.message : "";
  const lower = detail.toLowerCase();
  if (lower.includes("401") || lower.includes("unauthorized") || lower.includes("rejected authentication") || lower.includes("rejected the password")) {
    return {
      installed: true,
      version,
      status: "error",
      auth: { status: "unauthenticated" },
      models: [],
      checkedAt,
      message: "OpenCode server rejected authentication. Check the server URL and password.",
    };
  }
  const safeMessage =
    detail === "The OpenCode server URL is not a valid http:// or https:// URL." ||
    detail === "The server did not identify itself as OpenCode." ||
    detail === "OpenCode 1.x server version could not be verified"
      ? detail
      : "Couldn't reach the configured OpenCode server. Check that the server is running and the URL is correct.";
  return {
    installed: true,
    version,
    status: "error",
    auth: { status: "unknown" },
    models: [],
    checkedAt,
    message: safeMessage,
  };
}

// status.ts:945-978 at 916b5ccc1b2: connected providers with models mean ready;
// no catalog means warning and unknown auth, not necessarily signed out.
export async function probeOpenCode1(
  params: ProbeParams,
  host: Pick<EngineHost, "now">,
  dependencies: OpenCode1ProbeDependencies = {},
): Promise<ProbeResult> {
  const extUrl = externalServerUrl(params);
  let version: string | null = null;
  let installed = Boolean(extUrl);
  try {
    const module = await sdk();
    const usingFakeSdk = !extUrl && Boolean(fakeSdkPath("opencode") && module.startFakeServer);
    if (extUrl) {
      // External server mode skips local CLI binary probing; verifyServerVersion below checks health.
      installed = true;
    } else if (usingFakeSdk) { installed = true; version = "1.15.13"; }
    else {
      let result: Awaited<ReturnType<typeof exec>>;
      try {
        const probeEnv = mergePlatformEnv(process.env, params.launch?.env);
        const resolved = resolveOpenCodeLaunch(params.launch?.binary || "opencode", [...(params.launch?.args ?? []), "--version"], probeEnv);
        result = await exec(resolved.command, [...resolved.args], {
          cwd: params.cwd ?? undefined,
          env: probeEnv,
          timeout: 10_000,
          maxBuffer: 64 * 1024,
          windowsHide: true,
          windowsVerbatimArguments: Boolean(resolved.windowsVerbatimArguments),
        });
        installed = true;
      } catch (error) {
        installed = (error as NodeJS.ErrnoException).code !== "ENOENT";
        throw error;
      }
      const parseVersion = (output: string | Buffer | undefined): string | null => {
        const text = typeof output === "string" ? output : output?.toString("utf8") ?? "";
        const found = /\b(\d+\.\d+\.\d+(?:[-+][\w.-]+)?)/.exec(text)?.[1]?.trim();
        return found && found.length > 0 ? found : null;
      };
      const parsed = parseVersion(result.stdout) ?? parseVersion(result.stderr);
      if (!parsed) throw new Error("version");
      version = parsed;
    }
    if (!extUrl && (!version || !version.startsWith("1."))) return { installed: true, version, status: "error", auth: { status: "unknown" }, models: [], checkedAt: host.now(), message: "OpenCode 1.x is required" };
    const server = await startServer(module, params.cwd ?? process.cwd(), params.launch, params);
    try {
      const api = client(module, server, params.cwd ?? process.cwd());
      version = await verifyServerVersion(api);
      const result = await api.provider.list({}, { throwOnError: true });
      const catalog = result.data; if (!catalog) throw new Error("inventory");
      const connected = new Set(catalog.connected);
      const models = catalog.all.filter((p) => connected.has(p.id)).flatMap((provider) => Object.values(provider.models).filter((model) => model.name?.trim()).map((model) => ({ slug: `${provider.id}/${model.id}`, name: model.name, isCustom: false, isDefault: catalog.default[provider.id] === model.id, capabilities: variantCapabilities(provider.id, Object.keys(model.variants ?? {})) })));
      const ready = connected.size > 0 && models.length > 0;
      // v1 status.ts:944-961: the inventory that lists models also lists skills and commands.
      const lists = await openCode1Catalog({
        skills: () => api.app.skills({}, { throwOnError: true }).then((reply) => reply.data),
        commands: () => api.command.list({}, { throwOnError: true }).then((reply) => reply.data),
      }, params.cwd);
      const checkedAt = host.now();
      let usageOutcome: OpenCodeUsageOutcome | undefined;
      if (dependencies.readGoUsage) {
        usageOutcome = await dependencies.readGoUsage({
          providerInstanceId: params.instanceId ?? "opencode",
          checkedAt,
          environment: mergePlatformEnv(process.env, params.launch?.env),
        });
      } else if (!usingFakeSdk && !extUrl) {
        usageOutcome = await readOpenCodeGoUsageLimits({
          providerInstanceId: params.instanceId ?? "opencode",
          checkedAt,
          environment: mergePlatformEnv(process.env, params.launch?.env),
        });
      }
      return {
        installed: true,
        version,
        status: ready ? "ready" : "warning",
        auth: { status: ready ? "authenticated" : "unknown", type: "opencode" },
        models,
        checkedAt,
        ...probeCatalogFields(lists),
        ...(usageOutcome === undefined
          ? {}
          : usageOutcome.kind === "snapshot"
            ? { usage: usageOutcome.usage }
            : { usageClear: true }),
      };
    } finally { await server.close(); }
  } catch (error) {
    if (extUrl) return externalProbeFailure(error, host.now(), version);
    return { installed, version, cli: installed ? "present" : "missing", status: "error", auth: { status: "unknown" }, models: [], checkedAt: host.now(), message: "OpenCode could not be probed", ...(installed ? {} : { usageClear: true }) };
  }
}

const opencode1Engine = {
  async start(params, host) {
    try { return await OpenCodeSession.create(await sdk(), params, host); }
    catch (error) { if (error instanceof HelperError) throw error; throw new Error("OpenCode engine initialization failed"); }
  },
  probe: (params, host) => probeOpenCode1(params, host),
} satisfies EngineModule;

// driver.ts:176-240: select from the external server or installed runtime; the server verifies its own version.
async function generation(
  cwd: string | null,
  launch: LaunchSpec | null,
  target?: OpenCodeServerTarget,
): Promise<ProbedOpenCode> {
  const extUrl = externalServerUrl(target);
  if (extUrl) {
    return selectOpenCodeRuntime({
      serverUrl: extUrl,
      ...(target?.serverPassword ? { serverPassword: target.serverPassword } : {}),
    });
  }
  const environment = mergePlatformEnv(process.env, launch?.env);
  const fake2 = environment.GOAT2_ENGINE_HELPER_SDK_OPENCODE2;
  if (fake2?.trim()) return { generation: "v2", version: environment.GOAT2_ENGINE_HELPER_FAKE_OPENCODE2_VERSION || "2.0.28" };
  if (fakeSdkPath("opencode", environment)) return { generation: "v1", version: "1.15.13" };
  return selectOpenCodeRuntime({ ...(launch?.binary ? { binary: launch.binary } : {}), ...(launch?.args ? { args: launch.args } : {}), ...(cwd ? { cwd } : {}), environment });
}

export const opencodeEngine: EngineModule = {
  async start(params, host) {
    try {
      const selected = await generation(params.cwd, params.launch, params);
      return selected.generation === "v2" ? await OpenCode2Session.create(params, host) : await opencode1Engine.start(params, host);
    } catch (error) {
      if (error instanceof HelperError) throw error;
      throw new HelperError("start_failed", "OpenCode runtime generation could not be selected");
    }
  },
  async probe(params, host) {
    const startedAt = Date.now();
    const extUrl = externalServerUrl(params);
    try {
      const selected = await generation(params.cwd, params.launch, params);
      if (selected.generation === "v2") {
        const fake = !extUrl ? mergePlatformEnv(process.env, params.launch?.env).GOAT2_ENGINE_HELPER_SDK_OPENCODE2 : undefined;
        let clock = 0;
        return await probeOpenCode2(params, host, { select: async () => selected, startedAt: fake?.trim() ? 0 : startedAt, ...(fake?.trim() ? { now: () => clock, sleep: async (milliseconds: number) => { clock += milliseconds; } } : {}) });
      }
      return await opencode1Engine.probe(params, host);
    } catch (error) {
      if (extUrl) return externalProbeFailure(error, host.now());
      // Preserve v1's installed/missing classification if the CLI did not identify itself.
      return opencode1Engine.probe(params, host);
    }
  },
  async generateText(params, host, signal) {
    let selected: ProbedOpenCode;
    try {
      selected = await generation(params.cwd, params.launch, params);
    } catch (error) {
      if (error instanceof HelperError) throw error;
      throw new HelperError("start_failed", "OpenCode runtime generation could not be selected.");
    }
    return selected.generation === "v2"
      ? generateOpenCode2Text(params, host, signal)
      : generateOpenCode1Text(params, host, signal);
  },
};
