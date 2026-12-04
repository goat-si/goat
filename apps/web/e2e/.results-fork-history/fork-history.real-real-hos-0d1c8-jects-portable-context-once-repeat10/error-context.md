# Instructions

- Following Playwright test failed.
- Explain why, be concise, respect Playwright best practices.
- Provide a snippet of code with the fix, if possible.

# Test info

- Name: fork-history.real.spec.ts >> real host shows bounded fork history and injects portable context once
- Location: e2e/fork-history.real.spec.ts:85:1

# Error details

```
Error: Timed out waiting for host frame
```

# Page snapshot

```yaml
- generic [active] [ref=e1]:
  - generic [ref=e6]:
    - generic [ref=e8]:
      - button "GOAT" [ref=e10]
      - button "Threads" [ref=e20] [cursor=pointer]
      - button "More & customize rail" [ref=e24]
      - generic [ref=e30]:
        - button "Inbox" [ref=e34]
        - button "Usage" [ref=e40]
        - button "Memory" [ref=e44]
        - button "Routines" [ref=e55]
        - button "Fleet" [ref=e62]
      - button "Account and settings" [ref=e67] [cursor=pointer]
    - generic [ref=e73]:
      - generic [ref=e79]:
        - button "Open parent thread" [ref=e86] [cursor=pointer]:
          - generic [ref=e87]: Forked from
          - generic [ref=e93]: · DF3_SOURCE
        - generic [ref=e106]:
          - alert [ref=e108]:
            - generic [ref=e110]:
              - strong [ref=e111]: Host disconnected
              - text: Connection to GOAT host was lost. Reconnecting automatically — unsent messages wait safely here.
          - generic [ref=e120]:
            - generic [ref=e124]:
              - generic [aria-hidden]: Ask anything. @ files, $ skills, / commands
              - textbox "Message" [ref=e126]:
                - paragraph [ref=e127]
            - generic [ref=e128]:
              - generic [ref=e129]:
                - button "Attach files" [disabled] [ref=e131] [cursor=pointer]
                - button "Take snapshot" [disabled]
              - generic [ref=e132]:
                - 'button "Context window: No context usage reported yet" [ref=e134] [cursor=pointer]'
                - 'button "DF3_SOURCE fork model: gpt-6-luna" [ref=e138] [cursor=pointer]':
                  - generic "gpt-6-luna" [ref=e145]
                - generic [ref=e146]:
                  - combobox "Runtime mode" [ref=e147] [cursor=pointer]:
                    - generic [ref=e148]: Full access
                  - textbox [aria-hidden] [ref=e149]: full-access
              - button "Send" [disabled] [ref=e151] [cursor=pointer]
      - generic [ref=e154]:
        - navigation "Thread breadcrumb" [ref=e158]:
          - list [ref=e159]:
            - listitem [ref=e160]:
              - generic "run-3682120" [ref=e161]:
                - img [ref=e164]:
                  - generic [ref=e165]: R3
            - listitem [aria-hidden] [ref=e168]:
              - generic [ref=e169]: /
            - listitem [ref=e170]:
              - heading "DF3_SOURCE fork" [level=2] [ref=e171]
        - generic [ref=e173]:
          - button "Toggle side chat" [ref=e176] [cursor=pointer]
          - button "Toggle thread details panel" [ref=e181] [cursor=pointer]
          - button "Toggle terminal drawer" [ref=e182]
          - button "Toggle right panel" [ref=e185]
    - generic [ref=e189]:
      - generic [ref=e191]:
        - generic [ref=e195]:
          - combobox "Search threads" [ref=e201]
          - button "New thread" [ref=e203] [cursor=pointer]
        - generic [ref=e207]:
          - generic [ref=e208]: Priority (1)
          - generic [ref=e209]:
            - button "Priority actions" [ref=e210] [cursor=pointer]
            - button "Clear read threads" [ref=e211] [cursor=pointer]
          - button "DF3_SOURCE, run-3682120" [ref=e212]:
            - generic [ref=e213]:
              - generic [ref=e214]:
                - img "codex" [ref=e215]
                - generic [ref=e218]: DF3_SOURCE
                - generic:
                  - generic:
                    - button "Snooze thread"
                    - button "Mark done"
              - generic [ref=e219]: run-3682120
          - button "Threads 1" [ref=e221] [cursor=pointer]:
            - generic [ref=e222]: Threads
            - generic [ref=e223]: "1"
          - button "DF3_SOURCE fork, run-3682120" [ref=e226]:
            - generic [ref=e227]:
              - generic [ref=e228]:
                - img "codex" [ref=e229]
                - generic [ref=e232]: DF3_SOURCE fork
                - generic:
                  - generic:
                    - button "Reopen"
              - generic [ref=e233]: run-3682120
          - status [ref=e235]
      - separator "Resize sidebar" [ref=e236]
    - generic [ref=e239]:
      - button "Toggle main sidebar" [pressed] [ref=e240] [cursor=pointer]:
        - generic [ref=e241]: Toggle Sidebar
      - generic [ref=e243]:
        - button "Go back" [ref=e244] [cursor=pointer]
        - button "Go forward" [disabled]
      - link "Open GOAT Bot" [ref=e245] [cursor=pointer]:
        - /url: "#"
        - generic [ref=e246]: GOAT
      - button "Turn off activity view" [pressed] [ref=e252] [cursor=pointer]
  - generic:
    - generic:
      - region "Notifications":
        - dialog "Still forking…" [ref=e253]:
          - button "Dismiss notification" [ref=e255] [cursor=pointer]
          - generic [ref=e261]:
            - generic [ref=e262]:
              - status "Loading"
            - heading "Still forking…" [level=2] [ref=e264]
```

# Test source

```ts
  1   | import { expect, test } from "@playwright/test";
  2   | import { spawn, type ChildProcess } from "node:child_process";
  3   | import { once } from "node:events";
  4   | import { existsSync, mkdirSync, readFileSync, rmSync } from "node:fs";
  5   | import { homedir } from "node:os";
  6   | import { resolve } from "node:path";
  7   | import { createInterface } from "node:readline";
  8   | 
  9   | const repo = resolve(process.cwd(), "../..");
  10  | const scratchRoot = resolve(homedir(), ".cache/goat2/scratch/df3/fork-history");
  11  | const webOrigin = `http://127.0.0.1:${Number(process.env.GOAT2_WEB_PORT ?? 5734)}`;
  12  | const token = "df3-isolated-test-token";
  13  | type Frame = { type?: string; reqId?: string; subId?: string; threadId?: string; ok?: boolean; line?: { type: string }; value?: { threadId?: string }; card?: { id: string; cardSeq: number; status: string; latestRunOutcome?: string; forkedFrom?: { threadId: string } } };
  14  | 
  15  | class Wire {
  16  |   private readonly frames: Frame[] = [];
  17  |   private wake: (() => void) | null = null;
  18  |   constructor(readonly socket: WebSocket) {
  19  |     socket.addEventListener("message", (event) => { this.frames.push(JSON.parse(String(event.data))); this.wake?.(); });
  20  |   }
  21  |   send(frame: object) { this.socket.send(JSON.stringify(frame)); }
  22  |   async take(predicate: (frame: Frame) => boolean, timeoutMs = 20_000): Promise<Frame> {
  23  |     const deadline = Date.now() + timeoutMs;
  24  |     for (;;) {
  25  |       const index = this.frames.findIndex(predicate);
  26  |       if (index >= 0) return this.frames.splice(index, 1)[0]!;
  27  |       const remaining = deadline - Date.now();
> 28  |       if (remaining <= 0) throw new Error("Timed out waiting for host frame");
      |                                 ^ Error: Timed out waiting for host frame
  29  |       await new Promise<void>((resolveWait) => {
  30  |         const timer = setTimeout(() => { this.wake = null; resolveWait(); }, remaining);
  31  |         this.wake = () => { clearTimeout(timer); this.wake = null; resolveWait(); };
  32  |       });
  33  |     }
  34  |   }
  35  |   async command(frame: { reqId: string } & Record<string, unknown>) {
  36  |     this.send(frame);
  37  |     const result = await this.take((value) => value.type === "command_result" && value.reqId === frame.reqId);
  38  |     if (!result.ok) throw new Error(`Host rejected ${String(frame.type)} request`);
  39  |     return result;
  40  |   }
  41  | }
  42  | 
  43  | async function hostReady(child: ChildProcess): Promise<string> {
  44  |   if (!child.stdout) throw new Error("Host stdout unavailable");
  45  |   const lines = createInterface({ input: child.stdout });
  46  |   try {
  47  |     const [line] = await Promise.race([
  48  |       once(lines, "line") as Promise<[string]>,
  49  |       once(child, "exit").then(() => { throw new Error("Host exited before readiness"); }),
  50  |       new Promise<never>((_, reject) => setTimeout(() => reject(new Error("Host readiness timed out")), 10_000)),
  51  |     ]);
  52  |     const ready = JSON.parse(line) as { wsUrl?: string };
  53  |     if (!ready.wsUrl) throw new Error("Host readiness omitted wsUrl");
  54  |     return ready.wsUrl;
  55  |   } finally { lines.close(); child.stdout.resume(); }
  56  | }
  57  | 
  58  | async function stopHost(child: ChildProcess, recordPath: string) {
  59  |   const exited = child.exitCode !== null || child.signalCode !== null ? Promise.resolve() : once(child, "exit").then(() => {});
  60  |   child.stdin?.end();
  61  |   const graceful = await Promise.race([exited.then(() => true), new Promise<false>((resolveWait) => setTimeout(() => resolveWait(false), 5000))]);
  62  |   if (!graceful && child.pid) {
  63  |     try { process.kill(-child.pid, "SIGKILL"); } catch (error) { if ((error as NodeJS.ErrnoException).code !== "ESRCH") throw error; }
  64  |     await exited;
  65  |   }
  66  |   // The host owns its engine children; if it did not reap one, terminate only PIDs this fixture recorded.
  67  |   const records = existsSync(recordPath) ? readFileSync(recordPath, "utf8").trim().split("\n").filter(Boolean).map((line) => JSON.parse(line)) : [];
  68  |   const exitedPids = new Set(records.filter((record) => record.method === "exit").map((record) => record.pid));
  69  |   for (const record of records.filter((entry) => entry.method === "ready")) {
  70  |     if (!exitedPids.has(record.pid)) {
  71  |       try { process.kill(record.pid, "SIGKILL"); } catch (error) { if ((error as NodeJS.ErrnoException).code !== "ESRCH") throw error; }
  72  |     }
  73  |     const deadline = Date.now() + 5000;
  74  |     for (;;) {
  75  |       try { process.kill(record.pid, 0); } catch (error) {
  76  |         if ((error as NodeJS.ErrnoException).code === "ESRCH") break;
  77  |         throw error;
  78  |       }
  79  |       if (Date.now() >= deadline) throw new Error("Fake Codex process did not exit during teardown");
  80  |       await new Promise((resolveWait) => setTimeout(resolveWait, 25));
  81  |     }
  82  |   }
  83  | }
  84  | 
  85  | test("real host shows bounded fork history and injects portable context once", async ({ page }) => {
  86  |   test.setTimeout(180_000);
  87  |   let proofPassed = false;
  88  |   const hostBin = resolve(repo, "target/debug/goat2-host");
  89  |   if (!existsSync(hostBin)) throw new Error("Build target/debug/goat2-host before running this proof");
  90  |   mkdirSync(scratchRoot, { recursive: true });
  91  |   const scratch = resolve(scratchRoot, `run-${process.pid}`);
  92  |   rmSync(scratch, { recursive: true, force: true });
  93  |   mkdirSync(scratch);
  94  |   const recordPath = resolve(scratch, "codex.jsonl");
  95  |   const fake = resolve(repo, "apps/web/e2e/fork-history.fake-codex.cjs");
  96  |   const host = spawn(hostBin, [], {
  97  |     cwd: repo, detached: true, stdio: ["pipe", "pipe", "ignore"],
  98  |     env: { ...process.env, GOAT2_DATA_DIR: resolve(scratch, "data"), GOAT2_HOST_PORT: "0", GOAT2_HOST_TOKEN: token, GOAT2_ENGINE: "codex", GOAT2_CODEX_BIN: fake, GOAT2_DEV_ALLOWED_ORIGINS: webOrigin,
  99  |       DF3_CODEX_RECORD: recordPath, DF3_CODEX_TEMPLATE: resolve(repo, "crates/goat2-engine-codex/tests/fixtures/codex-0.167.0/basic.json") },
  100 |   });
  101 |   let socket: WebSocket | undefined;
  102 |   try {
  103 |     const url = await hostReady(host);
  104 |     socket = new WebSocket(`${url}?token=${encodeURIComponent(token)}`);
  105 |     await once(socket, "open");
  106 |     const wire = new Wire(socket);
  107 |     wire.send({ type: "subscribe_cards", subId: "df3-cards", after: null });
  108 |     await wire.take((frame) => frame.type === "cards_caught_up" && frame.subId === "df3-cards");
  109 |     const started = await wire.command({ type: "start_thread", reqId: "start", clientRequestId: "start", kind: "user", title: "DF3_SOURCE", cwd: scratch,
  110 |       modelSelection: { instanceId: "codex", model: "gpt-6-luna" }, runtimeMode: "full-access", text: "DF3_FIRST_QUESTION" });
  111 |     const sourceId = started.value?.threadId;
  112 |     if (!sourceId) throw new Error("Host did not return the source thread id");
  113 |     // The engine writes its ready record as soon as its child process starts; only then do turn deadlines apply.
  114 |     await expect.poll(() => existsSync(recordPath) && readFileSync(recordPath, "utf8").includes('"method":"ready"'), { timeout: 10_000 }).toBe(true);
  115 |     await wire.take((frame) => frame.type === "card_changed" && frame.card?.id === sourceId && frame.card.status === "idle" && frame.card.latestRunOutcome === "completed");
  116 |     wire.send({ type: "subscribe_thread", subId: "df3-source", threadId: sourceId, after: null });
  117 |     await wire.take((frame) => frame.type === "thread_caught_up" && frame.subId === "df3-source");
  118 |     await wire.command({ type: "send_input", reqId: "second", clientRequestId: "second", threadId: sourceId, text: "DF3_SECOND_QUESTION", mode: "followup" });
  119 |     await wire.take((frame) => frame.type === "thread_event" && frame.subId === "df3-source" && frame.line?.type === "run.finished");
  120 | 
  121 |     await page.goto(`/?host=${encodeURIComponent(url)}&token=${encodeURIComponent(token)}`);
  122 |     await page.getByRole("button", { name: "Threads", exact: true }).click();
  123 |     await page.getByText("DF3_SOURCE", { exact: true }).first().click();
  124 |     await expect(page.getByText("DF3_FIRST_ANSWER", { exact: true })).toBeVisible();
  125 |     await expect(page.getByText("DF3_SECOND_ANSWER", { exact: true })).toBeVisible();
  126 |     await page.getByRole("button", { name: "Fork from this response" }).first().click();
  127 |     const child = await wire.take((frame) => frame.type === "card_changed" && frame.card?.forkedFrom?.threadId === sourceId);
  128 |     const childId = child.card!.id;
```