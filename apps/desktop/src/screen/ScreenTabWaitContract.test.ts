// The wait conditions both browsers must answer alike (crates/goat2-host-screen/src/direct_cdp/testdata/wait_cases.json),
// here through the Desktop path: ScreenTabOps -> AutomationPorts -> CDP on real Chrome. Core CDP runs the same cases in
// ops_wait_contract_tests.rs. Skipped when no Chrome or Chromium is installed (set GOAT2_TEST_CHROME to point at one).
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import * as NodeHttp from "node:http";
import type { AddressInfo } from "node:net";
import { after, before, describe, it } from "node:test";
import { createAutomationPorts } from "../preview/automation/AutomationPorts.ts";
import type { AgentTabRef, AutomationPort } from "../preview/automation/AutomationPort.ts";
import { CHROME, launchTestChrome, type TestChrome } from "../test-fixtures/chromeBrowser.ts";
import { createChromeTabSource } from "../test-fixtures/chromeTabSource.ts";
import { serveExtendedTabOp } from "./ScreenTabOps.ts";

interface WaitCase {
  readonly name: string;
  readonly page: string;
  readonly condition: Record<string, unknown>;
  readonly met: boolean;
  readonly reason?: string;
  readonly timeoutMs?: number;
  readonly fresh?: boolean;
  readonly waitOnly?: boolean;
  /** A masked field may also answer with a refusal: either way it tells nothing. */
  readonly sensitive?: boolean;
}
const CONTRACT = JSON.parse(
  readFileSync(new URL("../../../../crates/goat2-host-screen/src/direct_cdp/testdata/wait_cases.json", import.meta.url), "utf8"),
) as { readonly pages: Record<string, string>; readonly slowPath: string; readonly slowMs: number; readonly cases: ReadonlyArray<WaitCase> };

const EPOCH = "0123456789abcdef0123456789abcdef";

describe("wait conditions shared with Core CDP", { skip: CHROME === undefined ? "no Chrome or Chromium installed" : false }, () => {
  let chrome: TestChrome;
  let server: NodeHttp.Server;
  let port: AutomationPort;
  let stop: () => void = () => undefined;
  let base = "";
  let seq = 0;
  const id = () => `${EPOCH}.t:${++seq}`;
  const now = () => performance.now();
  const open = async (path: string): Promise<AgentTabRef> => {
    const opened = await port.openAgentTab({ requestId: id(), url: base + path });
    if ("kind" in opened) assert.fail(JSON.stringify(opened));
    return opened;
  };

  before(async () => {
    chrome = await launchTestChrome();
    server = NodeHttp.createServer((req, res) => {
      const answer = () => {
        res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
        res.end(CONTRACT.pages[req.url ?? ""] ?? "done");
      };
      // discipline-allow: test-fixed-sleep the open request itself is what networkIdle must wait for
      if (req.url === CONTRACT.slowPath) setTimeout(answer, CONTRACT.slowMs);
      else answer();
    });
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", () => resolve()));
    base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
    const source = createChromeTabSource(chrome);
    const ports = createAutomationPorts({ tabs: source.tabs, renderer: source.renderer, epoch: EPOCH });
    port = ports.portFor("env:thread");
    stop = () => {
      ports.destroy();
      source.close();
    };
  });
  after(async () => {
    stop();
    server?.closeAllConnections();
    server?.close();
    await chrome?.close();
  });

  it("answers every case as Core CDP does", async () => {
    let form: AgentTabRef | null = null;
    const wrong: string[] = [];
    for (const each of CONTRACT.cases) {
      const tabRef: AgentTabRef = each.fresh || form === null ? await open(each.page) : form;
      for (const op of each.waitOnly ? ["wait_for"] : ["wait_for", "verify_state"]) {
        const outcome = await serveExtendedTabOp({
          port, op, id: id(), tabRef, deadline: now() + 20_000, now, maxReplyBytes: 1_000_000,
          request: { op, condition: each.condition, ...(op === "wait_for" ? { timeoutMs: each.timeoutMs ?? 400 } : {}) },
        });
        const value = outcome.kind === "ok" ? (outcome.value as { met?: boolean; reason?: string }) : null;
        const hidden = each.sensitive === true && outcome.kind === "refused" && outcome.reason === "redaction_refused";
        const reasonOk = op !== "wait_for" || each.reason === undefined || value?.reason === each.reason;
        if (!hidden && (value?.met !== each.met || !reasonOk)) wrong.push(`${each.name} (${op}): ${JSON.stringify(outcome)}`);
      }
      if (each.fresh) await port.closeAgentTab(id(), tabRef);
      else form = tabRef;
    }
    assert.deepEqual(wrong, []);
  });
});
