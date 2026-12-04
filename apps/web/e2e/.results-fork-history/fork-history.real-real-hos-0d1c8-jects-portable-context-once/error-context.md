# Instructions

- Following Playwright test failed.
- Explain why, be concise, respect Playwright best practices.
- Provide a snippet of code with the fix, if possible.

# Test info

- Name: fork-history.real.spec.ts >> real host shows bounded fork history and injects portable context once
- Location: e2e/fork-history.real.spec.ts:85:1

# Error details

```
Error: expect(locator).toContainText(expected) failed

Locator: locator('[data-timeline="thr_fork_b7d854dba5902430a9d31f5e"]')
Expected substring: "DF3_FIRST_QUESTION"
Timeout: 5000ms
Error: element(s) not found

Call log:
  - Expect "toContainText" locator('[data-timeline="thr_fork_b7d854dba5902430a9d31f5e"]') with timeout 5000ms
  - waiting for locator('[data-timeline="thr_fork_b7d854dba5902430a9d31f5e"]')

```

```yaml
- button "GOAT"
- button "Threads"
- button "More & customize rail":
  - img
- button "Inbox":
  - img
- button "Usage":
  - img
- button "Memory":
  - img
- button "Routines":
  - img
- button "Fleet":
  - img
- button "Account and settings"
- heading "You" [level=3]
- paragraph: DF3_FIRST_QUESTION
- paragraph: 9:30 AM
- button "Copy message"
- button "Copy to composer"
- button "Memory"
- heading "GOAT" [level=3]
- paragraph: DF3_FIRST_ANSWER
- button "Copy message"
- button "Fork from this response"
- button "Reply to this response"
- paragraph: 11/28 11:42 PM
- heading "You" [level=3]
- paragraph: DF3_SECOND_QUESTION
- paragraph: 9:30 AM
- button "Copy message"
- button "Copy to composer"
- button "Memory"
- heading "GOAT" [level=3]
- paragraph: DF3_SECOND_ANSWER
- button "Copy message"
- button "Fork from this response"
- button "Reply to this response"
- paragraph: 11/28 11:42 PM
- button "Previous turn" [disabled]
- 'button "Jump to message: User message"'
- button "Next turn" [disabled]
- textbox "Message":
  - paragraph
- button "Attach files"
- button "Take snapshot"
- 'button "Context window: No usage reported yet"'
- 'button "DF3_SOURCE model: gpt-6-luna"': gpt-6-luna
- combobox "Runtime mode": Full access
- button "Voice dictation" [disabled]
- button "Send" [disabled]
- navigation "Thread breadcrumb":
  - list:
    - listitem: run-3593181
    - listitem:
      - heading "DF3_SOURCE" [level=2]
- button "Toggle side chat"
- button "Toggle thread details panel"
- button "Toggle terminal drawer":
  - img
- button "Toggle right panel":
  - img
- button "Update 18 18"
- combobox "Search threads"
- button "New thread"
- text: Priority (1)
- button "Priority actions"
- button "Clear read threads"
- button "DF3_SOURCE, run-3593181":
  - img "codex"
  - text: DF3_SOURCE
  - button "Snooze thread"
  - button "Mark done"
  - text: run-3593181
- button "Threads 1"
- status
- separator "Resize sidebar"
- button "Toggle main sidebar" [pressed]: Toggle Sidebar
- button "Go back"
- button "Go forward" [disabled]
- link "Open GOAT Bot":
  - /url: "#"
  - text: GOAT
- button "Turn off activity view" [pressed]
- region "Notifications"
```

# Test source

```ts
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
  86  |   let proofPassed = false;
  87  |   const hostBin = resolve(repo, "target/debug/goat2-host");
  88  |   if (!existsSync(hostBin)) throw new Error("Build target/debug/goat2-host before running this proof");
  89  |   mkdirSync(scratchRoot, { recursive: true });
  90  |   const scratch = resolve(scratchRoot, `run-${process.pid}`);
  91  |   rmSync(scratch, { recursive: true, force: true });
  92  |   mkdirSync(scratch);
  93  |   const recordPath = resolve(scratch, "codex.jsonl");
  94  |   const fake = resolve(repo, "apps/web/e2e/fork-history.fake-codex.cjs");
  95  |   const host = spawn(hostBin, [], {
  96  |     cwd: repo, detached: true, stdio: ["pipe", "pipe", "ignore"],
  97  |     env: { ...process.env, GOAT2_DATA_DIR: resolve(scratch, "data"), GOAT2_HOST_PORT: "0", GOAT2_HOST_TOKEN: token, GOAT2_ENGINE: "codex", GOAT2_CODEX_BIN: fake, GOAT2_DEV_ALLOWED_ORIGINS: webOrigin,
  98  |       DF3_CODEX_RECORD: recordPath, DF3_CODEX_TEMPLATE: resolve(repo, "crates/goat2-engine-codex/tests/fixtures/codex-0.167.0/basic.json") },
  99  |   });
  100 |   let socket: WebSocket | undefined;
  101 |   try {
  102 |     const url = await hostReady(host);
  103 |     socket = new WebSocket(`${url}?token=${encodeURIComponent(token)}`);
  104 |     await once(socket, "open");
  105 |     const wire = new Wire(socket);
  106 |     wire.send({ type: "subscribe_cards", subId: "df3-cards", after: null });
  107 |     await wire.take((frame) => frame.type === "cards_caught_up" && frame.subId === "df3-cards");
  108 |     const started = await wire.command({ type: "start_thread", reqId: "start", clientRequestId: "start", kind: "user", title: "DF3_SOURCE", cwd: scratch,
  109 |       modelSelection: { instanceId: "codex", model: "gpt-6-luna" }, runtimeMode: "full-access", text: "DF3_FIRST_QUESTION" });
  110 |     const sourceId = started.value?.threadId;
  111 |     if (!sourceId) throw new Error("Host did not return the source thread id");
  112 |     // The engine writes its ready record as soon as its child process starts; only then do turn deadlines apply.
  113 |     await expect.poll(() => existsSync(recordPath) && readFileSync(recordPath, "utf8").includes('"method":"ready"'), { timeout: 10_000 }).toBe(true);
  114 |     await wire.take((frame) => frame.type === "card_changed" && frame.card?.id === sourceId && frame.card.status === "idle" && frame.card.latestRunOutcome === "completed");
  115 |     wire.send({ type: "subscribe_thread", subId: "df3-source", threadId: sourceId, after: null });
  116 |     await wire.take((frame) => frame.type === "thread_caught_up" && frame.subId === "df3-source");
  117 |     await wire.command({ type: "send_input", reqId: "second", clientRequestId: "second", threadId: sourceId, text: "DF3_SECOND_QUESTION", mode: "followup" });
  118 |     await wire.take((frame) => frame.type === "thread_event" && frame.subId === "df3-source" && frame.line?.type === "run.finished");
  119 | 
  120 |     await page.goto(`/?host=${encodeURIComponent(url)}&token=${encodeURIComponent(token)}`);
  121 |     await page.getByRole("button", { name: "Threads", exact: true }).click();
  122 |     await page.getByText("DF3_SOURCE", { exact: true }).first().click();
  123 |     await expect(page.getByText("DF3_FIRST_ANSWER", { exact: true })).toBeVisible();
  124 |     await expect(page.getByText("DF3_SECOND_ANSWER", { exact: true })).toBeVisible();
  125 |     await page.getByRole("button", { name: "Fork from this response" }).first().click();
  126 |     const child = await wire.take((frame) => frame.type === "card_changed" && frame.card?.forkedFrom?.threadId === sourceId);
  127 |     const childId = child.card!.id;
  128 |     const timeline = page.locator(`[data-timeline="${childId}"]`);
> 129 |     await expect(timeline).toContainText("DF3_FIRST_QUESTION");
      |                            ^ Error: expect(locator).toContainText(expected) failed
  130 |     await expect(timeline).toContainText("DF3_FIRST_ANSWER");
  131 |     await expect(timeline).not.toContainText("DF3_SECOND_QUESTION");
  132 |     await expect(timeline).not.toContainText("DF3_SECOND_ANSWER");
  133 |     const input = page.locator('[data-chat-column] [role="textbox"][aria-label="Message"]');
  134 |     await input.fill("DF3_FOLLOWUP");
  135 |     await input.press("Enter");
  136 |     await expect(timeline).toContainText("DF3_CONTEXT_KEPT");
  137 |     await input.fill("DF3_NEXT");
  138 |     await input.press("Enter");
  139 |     await expect.poll(() => readFileSync(recordPath, "utf8").split("\n").filter((line) => line.includes('"method":"turn/start"')).length).toBe(4);
  140 |     const turns = readFileSync(recordPath, "utf8").trim().split("\n").map((line) => JSON.parse(line)).filter((entry) => entry.method === "turn/start");
  141 |     const followup = turns.find((entry) => entry.text.includes("DF3_FOLLOWUP"));
  142 |     const next = turns.find((entry) => entry.text.includes("DF3_NEXT"));
  143 |     expect(followup.text.match(/DF3_FIRST_QUESTION/g)).toHaveLength(1);
  144 |     expect(followup.text.match(/DF3_FIRST_ANSWER/g)).toHaveLength(1);
  145 |     expect(followup.text).not.toContain("DF3_SECOND_QUESTION");
  146 |     expect(followup.text).not.toContain("DF3_SECOND_ANSWER");
  147 |     expect(followup.text.trim().endsWith("DF3_FOLLOWUP")).toBe(true);
  148 |     expect(next.text).not.toContain("DF3_FIRST_QUESTION");
  149 |     proofPassed = true;
  150 |   } finally {
  151 |     socket?.close();
  152 |     try { await stopHost(host, recordPath); }
  153 |     finally {
  154 |       if (proofPassed) rmSync(scratch, { recursive: true, force: true });
  155 |       else console.log("retained failure scratch:", scratch);
  156 |     }
  157 |   }
  158 | });
  159 | 
```