// Local SDK double: each message selects a deterministic interaction, no network or login.
let counter = 0;
let checkpoint: unknown;
// Every message sent to an agent, for in-process tests.
export const sent: string[] = [];
// In-process race hooks: a gate makes listRuns or a send wait until the test releases it.
export const hooks: { listRunsGate?: Promise<void>; listRunsReached?: () => void; sendGate?: Promise<void>; sendReached?: () => void; cancelHangs?: boolean; cancelRejects?: boolean; cancelledRuns: string[]; closedAgents: string[] } = { cancelledRuns: [], closedAgents: [] };
export async function createAgentPlatform() {
  return { store: {}, checkpointStore: { loadLatest: async () => { if (checkpoint === "throw") throw new Error("unavailable"); if (checkpoint === "hang") return new Promise(() => {}); return checkpoint; } }, eventStore: undefined, eventNotifier: undefined,
    prewarmLocalWorkspace: async () => async () => {} };
}
export class CursorAgentPlatform {
  cancelled = false;
  async listRuns(_id: string, options: { cursor?: string }) {
    if (hooks.listRunsGate) { hooks.listRunsReached?.(); await hooks.listRunsGate; }
    return options.cursor ? { items: [{ id: "abandoned", status: "running" }] } : { items: [], nextCursor: "page2" };
  }
  async cancelRun(id: string) { if (id !== "abandoned") throw new Error("wrong run"); this.cancelled = true; }
  async createAgent(options: any) {
    if (process.env.GOAT_TEST_DIAGNOSTIC) { process.stderr.write("fake-"); process.stderr.write("key fake-mcp\n"); }
    if (process.env.GOAT_TEST_EXPECT_KEY && (options.apiKey ?? "none") !== process.env.GOAT_TEST_EXPECT_KEY) throw new Error("API key scope mismatch");
    if (process.env.GOAT_TEST_EXPECT_TOKEN && (process.env.CURSOR_AUTH_TOKEN ?? "none") !== process.env.GOAT_TEST_EXPECT_TOKEN) throw new Error("auth token scope mismatch");
    if (process.env.GOAT_TEST_EXPECT_DISALLOWED_TOOLS && JSON.stringify(options.disallowedTools ?? null) !== process.env.GOAT_TEST_EXPECT_DISALLOWED_TOOLS) {
      throw new Error("disallowedTools mismatch: " + JSON.stringify(options.disallowedTools ?? null));
    }
    if (process.env.GOAT_TEST_EXPECT_CREATE_MODE && options.mode !== process.env.GOAT_TEST_EXPECT_CREATE_MODE) {
      throw new Error("createAgent mode mismatch: " + String(options.mode));
    }
    if (process.env.GOAT_TEST_SANDBOX_UNSUPPORTED === "1" && options.local?.sandboxOptions?.enabled === true) {
      throw new Error("Local SDK sandboxing was requested, but sandboxing is not supported in this environment. Disable local.sandboxOptions.enabled or remove ~/.cursor/sandbox.json to run without sandboxing.");
    }
    if (process.env.GOAT_TEST_FORBID_LOCAL_DIRS === "1" && options.local?.dirs !== undefined) {
      throw new Error("local.dirs must not be set: " + JSON.stringify(options.local.dirs));
    }
    if (options.mode !== "plan" && process.env.GOAT_TEST_NO_MCP !== "1" && (options.mcpServers?.goat?.type !== "http" || options.mcpServers.goat.headers?.Authorization !== "Bearer fake-mcp")) throw new Error("MCP mismatch");
    return this.agent("cursor-new");
  }
  async resumeAgent(id: string, options?: any) {
    if (process.env.GOAT_TEST_FORBID_LOCAL_DIRS === "1" && options?.local?.dirs !== undefined) {
      throw new Error("resume local.dirs must not be set: " + JSON.stringify(options.local.dirs));
    }
    return this.agent(id);
  }
  private agent(agentId: string) {
    const platform = this;
    return { agentId, close() { hooks.closedAgents.push(agentId); }, async send(input: string | { text: string; images?: unknown[] }, options: any) {
      if (process.env.GOAT_TEST_NO_MCP === "1" && JSON.stringify(options.mcpServers) !== "{}") throw new Error("MCP was not cleared");
      if (process.env.GOAT_TEST_EXPECT_SEND_MODE && options.mode !== process.env.GOAT_TEST_EXPECT_SEND_MODE) {
        throw new Error("send mode mismatch: " + String(options.mode));
      }
      const message = typeof input === "string" ? input : input.text;
      sent.push(message);
      if (process.env.GOAT_TEST_SENT_LOG) (await import("node:fs")).appendFileSync(process.env.GOAT_TEST_SENT_LOG, JSON.stringify(message) + "\n");
      if (message === "send-held" && hooks.sendGate) { hooks.sendReached?.(); await hooks.sendGate; }
      // Child-process variant: hold the send for a fixed time (the helper is shut down meanwhile).
      if (message === "send-slow" && process.env.GOAT_TEST_CANCEL_LOG) (await import("node:fs")).appendFileSync(process.env.GOAT_TEST_CANCEL_LOG, "sending\n");
      if (message === "send-slow") await new Promise((resolve) => setTimeout(resolve, Number(process.env.GOAT_TEST_SEND_DELAY_MS ?? 300)));
      checkpoint = message === "usage" ? { tokenDetails: { usedTokens: 123, maxTokens: 1000 } } : message === "bad-usage" ? { tokenDetails: { usedTokens: -1, maxTokens: 1000 } } : message === "usage-error" ? "throw" : message === "usage-stuck" ? "hang" : undefined;
      if (message === "switch-model" && options.model?.id !== "new-model") throw new Error("model was not switched");
      if (message === "check-fast") {
        const params = JSON.stringify(options.model?.params ?? []);
        if (process.env.GOAT_TEST_EXPECT_PARAMS && params !== process.env.GOAT_TEST_EXPECT_PARAMS) throw new Error("model params mismatch: " + params);
      }
      if (message === "crash") setImmediate(() => process.exit(42));
      if (message === "recover" && !platform.cancelled) throw new Error("already has active run");
      if (message === "reject") throw new Error("scripted failure");
      const id = `run-${++counter}`;
      let cancelCount = 0;
      let resolve: (value: any) => void = () => {};
      let reject: (reason: Error) => void = () => {};
      const finished = new Promise((r, j) => { resolve = r; reject = j; });
      const run = { id, agentId, async wait() { return finished; }, async cancel() {
        hooks.cancelledRuns.push(id);
        if (process.env.GOAT_TEST_CANCEL_LOG) (await import("node:fs")).appendFileSync(process.env.GOAT_TEST_CANCEL_LOG, id + "\n");
        if (hooks.cancelHangs) return new Promise<void>(() => {});
        if (hooks.cancelRejects) throw new Error("scripted cancel rejection");
        if (message === "cancel-retry-hang" && ++cancelCount === 1) throw new Error("temporary cancel failure");
        if (message === "wait-done-cancel-hang") { resolve({ id, status: "finished" }); return new Promise<void>(() => {}); }
        if (message === "wait-error-cancel-hang") { reject(new Error("cancelled")); await new Promise<void>(r => setImmediate(r)); return; }
        if (message === "cancel-fails-hang") { resolve({ id, status: "finished" }); await new Promise<void>(r => setImmediate(r)); throw new Error("cancel failed"); }
        resolve({ id, status: "cancelled" });
      }, async steer(text: string) { return text === "refuse" ? "revert_to_followup" : "complete_delivered"; } };
      if (options.mode === "plan") {
        if (!message.endsWith("hang")) {
          setImmediate(async () => {
            if (message === "text-tool") {
              await options.onDelta({ update: { type: "tool-call-started", callId: "c1", toolCall: { type: "shell", args: { command: "ls" } } } });
              resolve({ id, status: "finished", result: '{"title":"Should Fail"}' });
              return;
            }
            if (message === "text-fenced") {
              resolve({ id, status: "finished", result: '```json\n{"title":"Fenced Cursor","needsRefinement":true}\n```' });
              return;
            }
            if (message === "text-garbage") {
              resolve({ id, status: "finished", result: "not json at all" });
              return;
            }
            if (message === "text-usage-limit") {
              resolve({ id, status: "error", error: { code: "PRO_USER_USAGE_LIMIT" } });
              return;
            }
            await options.onDelta({ update: { type: "text-delta", text: '{"title":"Cursor Title",' } });
            await options.onDelta({ update: { type: "text-delta", text: '"needsRefinement":false}' } });
            resolve({ id, status: "finished" });
          });
        }
        return run;
      }
      if (message === "early") await options.onDelta({ update: { type: "text-delta", text: "early " } });
      if (message !== "crash" && !message.endsWith("hang")) setImmediate(async () => {
        if (message.startsWith("verify image")) {
          if (typeof input === "string" || JSON.stringify(input.images) !== JSON.stringify([{ data: Buffer.from("fake-image").toString("base64"), mimeType: "image/png" }])) throw new Error("image mismatch");
          await options.onDelta({ update: { type: "text-delta", text: "image verified" } });
        } else if (message.startsWith("check attachments")) {
          if (!message.includes('[Attached file "report.txt" is saved at: /tmp/report.txt]') || !message.includes('[Attached file "lost.txt" is unavailable:')) throw new Error("attachment prompt mismatch");
          await options.onDelta({ update: { type: "text-delta", text: "attachments verified" } });
        } else {
          await options.onDelta({ update: { type: "text-delta", text: message === "secret" ? "fake-" : "hello " } });
          await options.onDelta({ update: { type: "text-delta", text: message === "secret" ? "key" : "world" } });
        }
        if (message === "content-secret") {
          await options.onDelta({ update: { type: "thinking-delta", text: "fake-" } });
          await options.onDelta({ update: { type: "thinking-delta", text: "key" } });
        }
        if (message === "projects") {
          await options.onDelta({ update: { type: "thinking-delta", text: "reason" } });
          await options.onDelta({ update: { type: "partial-tool-call", callId: "plan", toolCall: { type: "createPlan", args: { plan: "do " } } } });
          await options.onDelta({ update: { type: "partial-tool-call", callId: "plan", toolCall: { type: "createPlan", args: { plan: "do work" } } } });
          await options.onDelta({ update: { type: "tool-call-completed", callId: "plan", toolCall: { type: "createPlan", args: { plan: "do work" } } } });
          await options.onDelta({ update: { type: "tool-call-started", callId: "cmd", toolCall: { type: "shell", args: { command: "ls" } } } });
          await options.onDelta({ update: { type: "shell-output-delta", event: { toolCallId: "cmd", case: "stdout", value: { data: "file" } } } });
          await options.onDelta({ update: { type: "tool-call-completed", callId: "cmd", toolCall: { type: "shell", args: { command: "ls" }, result: { status: "success", value: { exitCode: 0, stdout: "file", stderr: "" } } } } });
          await options.onDelta({ update: { type: "tool-call-completed", callId: "edit", toolCall: { type: "edit", args: { path: "a.ts" }, result: { status: "success", value: { diffString: "+x", linesAdded: 1, linesRemoved: 0 } } } } });
          await options.onDelta({ update: { type: "tool-call-completed", callId: "todos", toolCall: { type: "updateTodos", args: { todos: [{ content: "work", status: "completed" }] } } } });
          await options.onDelta({ update: { type: "tool-call-started", callId: "task", toolCall: { type: "task", args: { description: "research", prompt: "inspect" } } } });
          await options.onDelta({ update: { type: "tool-call-completed", callId: "task", toolCall: { type: "task", args: { description: "research", prompt: "inspect" }, result: { status: "success", value: { resultSuffix: "done" } } } } });
        }
        await options.onDelta({ update: { type: "tool-call-completed", callId: "call-1", toolCall: { type: "mcp", args: { providerIdentifier: "goat", toolName: "goat_describe", args: {} }, result: { status: "success", value: {} } } } });
        resolve({ id, status: message === "fail" ? "error" : "finished", ...(message === "fail" ? { error: { code: "PRO_USER_USAGE_LIMIT" } } : {}) });
      });
      return run;
    } };
  }
}
export class InMemoryCredentialStore {
  private credentials: any;
  async load() { return this.credentials; }
  async save(credentials: any) { this.credentials = credentials; }
  async clear() { this.credentials = undefined; }
}

export async function readKeychainAccessToken(): Promise<string | null> {
  if (process.env.GOAT_TEST_KEYCHAIN_ERROR) {
    throw new Error(`keychain boom ${process.env.GOAT_TEST_KEYCHAIN_ERROR}`);
  }
  const token = process.env.GOAT_TEST_KEYCHAIN_TOKEN?.trim();
  return token ? token : null;
}

export const Cursor = {
  me: async ({ apiKey }: { apiKey?: string }) => {
    if (apiKey === "bad-key") throw Object.assign(new Error("unauthorized"), { status: 401 });
    if (!apiKey && process.env.GOAT_TEST_SIGNED_IN !== "1") throw Object.assign(new Error("offline"), { name: "NetworkError" });
    return { apiKeyName: "" };
  },
  models: { list: async () => [{ id: "test-model", displayName: "Test model" }] },
  auth: {
    login: async (options: {
      backendUrl?: string;
      openBrowser?: boolean;
      store?: { save(c: any): Promise<void> } | null;
      signal?: AbortSignal;
      apiKeyName?: string;
      onLoginUrl?: (url: string) => void;
    } = {}) => {
      if (options.openBrowser !== false) throw new Error("expected openBrowser: false");
      const mode = process.env.GOAT_TEST_AUTH_MODE ?? "succeed";
      const url = process.env.GOAT_TEST_AUTH_URL ?? "https://cursor.com/loginDeepControl?challenge=fake-challenge";
      const apiKey = process.env.GOAT_TEST_AUTH_KEY ?? "oauth-minted-key";
      const email = process.env.GOAT_TEST_AUTH_EMAIL ?? "oauth@example.com";
      const backendUrl = options.backendUrl ?? "https://api2.cursor.sh";
      const apiKeyExpiresAtMs = Date.now() + 86_400_000;
      const creds = { version: 1, backendUrl, apiKey, createdAtMs: Date.now(), apiKeyExpiresAtMs, email };

      options.onLoginUrl?.(url);

      if (mode === "fail-secret") {
        throw Object.assign(new Error(`Login failed or timed out: Bearer ${apiKey}`), { name: "CursorSdkError" });
      }
      if (mode === "fail-api-key-restricted") {
        throw Object.assign(new Error(`Login succeeded, but creating an SDK API key failed: ${apiKey}`), { name: "CursorSdkError" });
      }
      if (mode === "fail-generic-secret") {
        throw new Error(`unexpected error containing ${apiKey}`);
      }
      if (mode === "hold") {
        await new Promise<void>((_, reject) => {
          const onAbort = () => reject(Object.assign(new Error("aborted"), { name: "AbortError" }));
          if (options.signal?.aborted) { onAbort(); return; }
          options.signal?.addEventListener("abort", onAbort, { once: true });
        });
      }
      if (mode === "late-after-cancel") {
        await new Promise<void>((resolve) => {
          if (options.signal?.aborted) { resolve(); return; }
          options.signal?.addEventListener("abort", () => resolve(), { once: true });
        });
        await options.store?.save(creds);
        return { apiKey, email, apiKeyExpiresAtMs };
      }

      const delayMs = Number(process.env.GOAT_TEST_AUTH_DELAY_MS ?? 10);
      await new Promise<void>((resolve, reject) => {
        const onAbort = () => { clearTimeout(timer); reject(Object.assign(new Error("aborted"), { name: "AbortError" })); };
        const timer = setTimeout(() => { options.signal?.removeEventListener("abort", onAbort); resolve(); }, delayMs);
        if (options.signal?.aborted) { onAbort(); return; }
        options.signal?.addEventListener("abort", onAbort, { once: true });
      });

      await options.store?.save(creds);
      return { apiKey, email, apiKeyExpiresAtMs };
    },
  },
};
