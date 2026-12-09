#!/usr/bin/env node
import { pathToFileURL } from "node:url";
import {
  PROTOCOL_VERSION,
  ProtocolError,
  StdioProtocolServer,
  installStdioGuards,
  type ProtocolHandlers,
} from "./protocol.ts";
import { TabManager } from "./tabManager.ts";
import { setTabFaviconEmitter } from "./tabFavicon.ts";
import { agentPolicyRefusal, installAgentBrowserPolicy, parseAgentBrowserPolicy } from "./browserPolicy.ts";

function optionalPositiveInt(value: unknown, name: string): number | undefined {
  if (value === undefined) return undefined;
  if (typeof value !== "number" || !Number.isSafeInteger(value) || value < 1) {
    throw new ProtocolError("bad_request", `'${name}' must be a positive integer.`);
  }
  return value;
}

function optionalString(value: unknown, name: string): string | undefined {
  if (value === undefined) return undefined;
  if (typeof value !== "string") {
    throw new ProtocolError("bad_request", `'${name}' must be a string.`);
  }
  return value;
}

function optionalFiniteNumber(value: unknown, name: string): number | undefined {
  if (value === undefined) return undefined;
  if (typeof value !== "number" || !Number.isFinite(value)) {
    throw new ProtocolError("bad_request", `'${name}' must be a finite number.`);
  }
  return value;
}

function optionalStringArray(value: unknown, name: string): ReadonlyArray<string> | undefined {
  if (value === undefined) return undefined;
  if (!Array.isArray(value) || !value.every((v): v is string => typeof v === "string")) {
    throw new ProtocolError("bad_request", `'${name}' must be an array of strings.`);
  }
  return value;
}

/** Wires protocol handlers to a TabManager instance (exported for tests). */
export function createProtocolHandlers(manager: TabManager): ProtocolHandlers {
  return {
    initialize(params) {
      const protocol = params["protocol"];
      if (protocol !== undefined && protocol !== PROTOCOL_VERSION) {
        throw new ProtocolError(
          "version_unsupported",
          `Unsupported browser-helper protocol version: ${String(protocol)}. Expected ${PROTOCOL_VERSION}.`,
        );
      }
      const executablePath = optionalString(params["executablePath"], "executablePath");
      const chromeHeadlessShellDir = optionalString(
        params["chromeHeadlessShellDir"],
        "chromeHeadlessShellDir",
      );
      const maxTabsPerThread = optionalPositiveInt(params["maxTabsPerThread"], "maxTabsPerThread");
      const maxTabsTotal = optionalPositiveInt(params["maxTabsTotal"], "maxTabsTotal");
      const idleTimeoutMs = optionalPositiveInt(params["idleTimeoutMs"], "idleTimeoutMs");
      const allowedUploadRoots = optionalStringArray(params["allowedUploadRoots"], "allowedUploadRoots");

      manager.configure({
        ...(executablePath !== undefined ? { executablePath } : {}),
        ...(chromeHeadlessShellDir !== undefined ? { chromeHeadlessShellDir } : {}),
        ...(maxTabsPerThread !== undefined ? { maxTabsPerThread } : {}),
        ...(maxTabsTotal !== undefined ? { maxTabsTotal } : {}),
        ...(idleTimeoutMs !== undefined ? { idleTimeoutMs } : {}),
        ...(allowedUploadRoots !== undefined ? { allowedUploadRoots } : {}),
      });

      const browser = manager.discoverBrowser();
      return {
        protocol: PROTOCOL_VERSION,
        epoch: manager.epoch,
        browserAvailable: browser.available,
        // blocked_browser_hosts: tab_request carries and set_policy pushes the agent browser policy (Track 6A-2).
        capabilities: ["headless_browser", "blocked_browser_hosts"],
        browser,
      };
    },

    probe(params) {
      const executablePath = optionalString(params["executablePath"], "executablePath");
      const status = manager.probe(executablePath);
      return {
        protocol: PROTOCOL_VERSION,
        browserAvailable: status.available,
        ...status,
      };
    },

    async tab_request(params, context) {
      const rawId = params["requestId"] ?? params["id"];
      if (typeof rawId !== "string" || rawId.length === 0 || rawId.length > 128) {
        throw new ProtocolError("bad_request", "tab_request requires a non-empty string 'id' or 'requestId'.");
      }
      const threadKey = params["threadKey"];
      if (typeof threadKey !== "string" || threadKey.length === 0 || threadKey.length > 513) {
        throw new ProtocolError("bad_request", "tab_request requires a non-empty string 'threadKey'.");
      }
      const request = params["request"];
      if (request === null || typeof request !== "object" || Array.isArray(request)) {
        throw new ProtocolError("bad_request", "tab_request requires a JSON object 'request'.");
      }
      // Track 6A-2: no request runs without a valid policy; a missing or malformed one never replaces the installed one.
      const policy = parseAgentBrowserPolicy(params["browserPolicy"]);
      if (policy === null) {
        throw new ProtocolError("bad_request", "tab_request requires a valid 'browserPolicy'.");
      }
      installAgentBrowserPolicy(policy);
      const budgetMs = optionalFiniteNumber(params["budgetMs"], "budgetMs");
      const deadlineAtMs = optionalFiniteNumber(params["deadlineAtMs"], "deadlineAtMs");
      const allowedUploadRoots = optionalStringArray(params["allowedUploadRoots"], "allowedUploadRoots");

      return manager.handleTabRequest({
        id: rawId,
        threadKey,
        ...(budgetMs !== undefined ? { budgetMs } : {}),
        ...(deadlineAtMs !== undefined ? { deadlineAtMs } : {}),
        ...(allowedUploadRoots !== undefined ? { allowedUploadRoots } : {}),
        ...(context?.signal ? { signal: context.signal } : {}),
        request: request as Readonly<Record<string, unknown>>,
      });
    },

    async set_policy(params) {
      const policy = parseAgentBrowserPolicy(params);
      if (policy === null) {
        throw new ProtocolError("bad_request", "set_policy requires generation, agentAccess and blockedBrowserHosts.");
      }
      if (!installAgentBrowserPolicy(policy)) return { installed: false, closedTabs: 0 };
      const closedTabs = await manager.closeTabsWhere((url) => agentPolicyRefusal(url, policy) !== null);
      return { installed: true, closedTabs };
    },

    cancel(params) {
      if (params.requestId !== undefined) {
        return manager.cancelRequest(params.requestId, params.threadKey);
      }
      return false;
    },

    async shutdown() {
      await manager.shutdown();
      return { ok: true };
    },
  };
}

/** Starts the stdio NDJSON browser-helper daemon with bounded signal and EOF cleanup. */
export function runMain(): void {
  const stdio = installStdioGuards();
  setTabFaviconEmitter((frame) => {
    stdio.writeFrame(JSON.stringify(frame));
  });
  const manager = new TabManager();
  let exitScheduled = false;

  const cleanupAndExit = (code: number): void => {
    if (exitScheduled) return;
    exitScheduled = true;
    const forceTimer = setTimeout(() => {
      process.exit(code);
    }, 3000);
    forceTimer.unref();
    void manager.shutdown().finally(() => {
      clearTimeout(forceTimer);
      process.exit(code);
    });
  };

  const server = new StdioProtocolServer({
    handlers: createProtocolHandlers(manager),
    writeFrame: stdio.writeFrame,
    writeDiagnostic: stdio.writeDiagnostic,
    onShutdownComplete: async () => {
      await manager.shutdown();
    },
  });

  process.stdin.on("data", (chunk: Buffer | string) => {
    const buf = typeof chunk === "string" ? Buffer.from(chunk, "utf8") : chunk;
    server.pushChunk(buf);
  });

  process.stdin.on("end", () => {
    void server.end().finally(() => {
      cleanupAndExit(0);
    });
  });

  process.on("SIGINT", () => {
    stdio.writeDiagnostic("received SIGINT; shutting down");
    cleanupAndExit(0);
  });

  process.on("SIGTERM", () => {
    stdio.writeDiagnostic("received SIGTERM; shutting down");
    cleanupAndExit(0);
  });

  process.on("uncaughtException", (error) => {
    stdio.writeDiagnostic(`uncaughtException: ${error instanceof Error ? error.message : String(error)}`);
    cleanupAndExit(1);
  });

  process.on("unhandledRejection", (reason) => {
    stdio.writeDiagnostic(`unhandledRejection: ${reason instanceof Error ? reason.message : String(reason)}`);
  });
}

const isEntrypoint =
  process.argv[1] !== undefined && import.meta.url === pathToFileURL(process.argv[1]).href;

if (isEntrypoint) {
  runMain();
}
