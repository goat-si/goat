import * as NodeFs from "node:fs";
import * as NodeHttp from "node:http";
import type { AddressInfo } from "node:net";
import * as NodeOs from "node:os";
import * as NodePath from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { discoverBrowserExecutable } from "../src/browserDiscovery.ts";
import type { AgentTabRef, Observation, ReadPageResult, TabLogs } from "../src/observation.ts";
import { TabManager } from "../src/tabManager.ts";

const PAGE_ONE_HTML = `<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>GOAT Helper Fixture</title></head>
<body style="height: 2000px; font-family: sans-serif;">
  <h1>Welcome Browser Helper</h1>
  <p id="status-text">Initial Status</p>
  <form id="demo-form">
    <label for="name-input">Full Name</label>
    <input id="name-input" name="fullName" type="text" placeholder="Enter name" />
    <label for="pw-input">Secret Password</label>
    <input id="pw-input" name="password" type="password" value="hunter2-secret" />
    <label for="color-select">Favorite Color</label>
    <select id="color-select" name="color">
      <option value="red">Red</option>
      <option value="blue">Blue</option>
      <option value="green">Green</option>
    </select>
    <button id="apply-btn" type="button">Apply</button>
    <button id="dialog-btn" type="button">Open Prompt</button>
  </form>
  <p id="result-box">Waiting</p>
  <a id="page2-link" href="/page2">Go to Page 2</a>
  <script>
    console.log("fixture-loaded");
    document.getElementById("apply-btn").addEventListener("click", function() {
      var name = document.getElementById("name-input").value;
      var color = document.getElementById("color-select").value;
      document.getElementById("result-box").textContent = "Applied: " + name + " (" + color + ")";
      console.info("applied-clicked");
    });
    document.getElementById("name-input").addEventListener("keydown", function(e) {
      if (e.key === "Enter") {
        e.preventDefault();
        document.getElementById("status-text").textContent = "Enter Pressed";
      }
    });
    document.getElementById("dialog-btn").addEventListener("click", function() {
      var answer = window.prompt("Who goes there?", "default");
      document.getElementById("result-box").textContent = "Prompt: " + String(answer);
    });
  </script>
</body>
</html>`;

const PAGE_TWO_HTML = `<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>Fixture Page Two</title></head>
<body>
  <h1>Second Page</h1>
  <p>Arrived on page two</p>
  <button id="purchase-btn" type="button" onclick="document.title='CLICKED purchase'">Purchase</button>
  <button id="secondary-btn" type="button" onclick="document.title='CLICKED secondary'">Secondary</button>
</body>
</html>`;

const DYNAMIC_PAGE_HTML = `<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>Dynamic DOM Fixture</title></head>
<body>
  <h1>Dynamic Controls</h1>
  <div id="row-list">
    <button id="delete-row-3" type="button">Delete row 3</button>
  </div>
  <input id="file-upload" type="file" />
  <p id="action-log">none</p>
  <script>
    document.getElementById("delete-row-3").addEventListener("click", function() {
      document.getElementById("action-log").textContent = "clicked:delete-row-3";
    });
  </script>
</body>
</html>`;

const browserAvailable = discoverBrowserExecutable().available;

describe.skipIf(!browserAvailable)("headless Chromium integration", () => {
  let server: NodeHttp.Server | null = null;
  let baseUrl = "";
  let manager: TabManager | null = null;

  beforeAll(async () => {
    server = NodeHttp.createServer((req, res) => {
      if (req.url === "/page2") {
        res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
        res.end(PAGE_TWO_HTML);
        return;
      }
      if (req.url === "/dynamic") {
        res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
        res.end(DYNAMIC_PAGE_HTML);
        return;
      }
      res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
      res.end(PAGE_ONE_HTML);
    });
    await new Promise<void>((resolve) => {
      server?.listen(0, "127.0.0.1", () => resolve());
    });
    const addr = server.address() as AddressInfo;
    baseUrl = `http://127.0.0.1:${addr.port}`;
    manager = new TabManager({ sweepIntervalMs: 0 });
  }, 30_000);

  afterAll(async () => {
    if (manager) {
      await manager.shutdown();
      manager = null;
    }
    if (server) {
      await new Promise<void>((resolve) => server?.close(() => resolve()));
      server = null;
    }
  }, 30_000);

  it("exercises full headless browser workflow end-to-end", async () => {
    if (!manager) throw new Error("TabManager not initialized");
    const threadKey = "goat2-local:integration-thread";

    const opened = await manager.handleTabRequest({
      id: "int-open-1",
      threadKey,
      request: { op: "open", url: `${baseUrl}/` },
    });
    expect(opened.outcome.kind).toBe("ok");
    const tabRef: AgentTabRef | undefined = opened.outcome.kind === "ok" ? opened.outcome.tabRef : undefined;
    expect(tabRef).toBeDefined();
    if (!tabRef) return;

    // Observe page: password is sensitive & never exposes value, button/input refs exist
    const obsRes = await manager.handleTabRequest({
      id: "int-obs-1",
      threadKey,
      request: { op: "observe", tabRef },
    });
    expect(obsRes.outcome.kind).toBe("ok");
    const obs = obsRes.outcome.kind === "ok" ? (obsRes.outcome.value as Observation) : undefined;
    expect(obs?.title).toBe("GOAT Helper Fixture");
    expect(JSON.stringify(obs)).not.toContain("hunter2-secret");

    const pwEl = obs?.elements.find((el) => el.field?.kind === "password");
    expect(pwEl?.omitted).toBe("sensitive");

    const nameEl = obs?.elements.find((el) => el.field?.kind === "text");
    const applyBtn = obs?.elements.find((el) => el.role === "button" && el.name === "Apply");
    expect(nameEl).toBeDefined();
    expect(applyBtn).toBeDefined();
    if (!nameEl || !applyBtn) return;

    // type_text into observed ref, then set_value replaces it cleanly
    const typed = await manager.handleTabRequest({
      id: "int-type-1",
      threadKey,
      request: {
        op: "type_text",
        tabRef,
        target: { kind: "ref", elementRef: { frameId: nameEl.frameId, backendNodeId: nameEl.backendNodeId } },
        text: "Temp",
      },
    });
    expect(typed.outcome.kind).toBe("ok");

    const setVal = await manager.handleTabRequest({
      id: "int-setval-1",
      threadKey,
      request: {
        op: "set_value",
        tabRef,
        target: { kind: "selector", selector: "#name-input" },
        text: "Ada Lovelace",
      },
    });
    expect(setVal.outcome.kind).toBe("ok");

    // press_key Enter triggers keydown listener
    const pressed = await manager.handleTabRequest({
      id: "int-key-1",
      threadKey,
      request: { op: "press_key", tabRef, key: "Enter" },
    });
    expect(pressed.outcome.kind).toBe("ok");

    // select option by label
    const selected = await manager.handleTabRequest({
      id: "int-select-1",
      threadKey,
      request: {
        op: "select",
        tabRef,
        target: { kind: "selector", selector: "#color-select" },
        label: "Blue",
      },
    });
    expect(selected.outcome.kind).toBe("ok");

    // hover & click Apply button by ref
    const hovered = await manager.handleTabRequest({
      id: "int-hover-1",
      threadKey,
      request: {
        op: "hover",
        tabRef,
        target: { kind: "ref", elementRef: { frameId: applyBtn.frameId, backendNodeId: applyBtn.backendNodeId } },
      },
    });
    expect(hovered.outcome.kind).toBe("ok");

    const clicked = await manager.handleTabRequest({
      id: "int-click-1",
      threadKey,
      request: {
        op: "click",
        tabRef,
        target: { kind: "ref", elementRef: { frameId: applyBtn.frameId, backendNodeId: applyBtn.backendNodeId } },
      },
    });
    expect(clicked.outcome.kind).toBe("ok");

    // verify_state and wait_for check applied text
    const verified = await manager.handleTabRequest({
      id: "int-verify-1",
      threadKey,
      request: {
        op: "verify_state",
        tabRef,
        condition: { text: "Applied: Ada Lovelace (blue)", loadState: "loaded" },
      },
    });
    expect(verified.outcome.kind).toBe("ok");
    if (verified.outcome.kind === "ok") {
      expect((verified.outcome.value as { met: boolean }).met).toBe(true);
    }

    const waited = await manager.handleTabRequest({
      id: "int-wait-1",
      threadKey,
      request: {
        op: "wait_for",
        tabRef,
        condition: { text: "Enter Pressed" },
        timeoutMs: 2000,
      },
    });
    expect(waited.outcome.kind).toBe("ok");
    if (waited.outcome.kind === "ok") {
      expect((waited.outcome.value as { status: string }).status).toBe("met");
    }

    // read_page
    const pageRead = await manager.handleTabRequest({
      id: "int-read-1",
      threadKey,
      request: { op: "read_page", tabRef, maxChars: 2000 },
    });
    expect(pageRead.outcome.kind).toBe("ok");
    if (pageRead.outcome.kind === "ok") {
      const val = pageRead.outcome.value as ReadPageResult;
      expect(val.text).toContain("Applied: Ada Lovelace (blue)");
      expect(val.text).not.toContain("hunter2-secret");
    }

    // scroll and evaluate
    const scrolled = await manager.handleTabRequest({
      id: "int-scroll-1",
      threadKey,
      request: { op: "scroll", tabRef, deltaX: 0, deltaY: 250 },
    });
    expect(scrolled.outcome.kind).toBe("ok");

    const evaluated = await manager.handleTabRequest({
      id: "int-eval-1",
      threadKey,
      request: { op: "evaluate", tabRef, expression: "1 + 41" },
    });
    expect(evaluated.outcome.kind).toBe("ok");
    if (evaluated.outcome.kind === "ok") {
      expect(evaluated.outcome.value).toEqual({ result: 42 });
    }

    // screenshot returns valid PNG bytes + dimensions
    const shot = await manager.handleTabRequest({
      id: "int-shot-1",
      threadKey,
      request: { op: "screenshot", tabRef },
    });
    expect(shot.outcome.kind).toBe("ok");
    if (shot.outcome.kind === "ok") {
      const val = shot.outcome.value as { mimeType: string; base64: string; width: number; height: number };
      expect(val.mimeType).toBe("image/png");
      expect(val.width).toBeGreaterThan(0);
      expect(val.height).toBeGreaterThan(0);
      const raw = Buffer.from(val.base64, "base64");
      expect(raw.subarray(0, 8)).toEqual(Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]));
    }

    // logs captured console messages
    const logsRes = await manager.handleTabRequest({
      id: "int-logs-1",
      threadKey,
      request: { op: "logs", tabRef, since: 0 },
    });
    expect(logsRes.outcome.kind).toBe("ok");
    if (logsRes.outcome.kind === "ok") {
      const logs = logsRes.outcome.value as TabLogs;
      expect(logs.entries.some((e) => e.text.includes("fixture-loaded"))).toBe(true);
      expect(logs.entries.some((e) => e.text.includes("applied-clicked"))).toBe(true);
    }

    // Trigger and accept JS prompt dialog
    const openDialog = await manager.handleTabRequest({
      id: "int-dialog-click-1",
      threadKey,
      request: { op: "click", tabRef, target: { kind: "selector", selector: "#dialog-btn" } },
    });
    expect(openDialog.outcome.kind).toBe("ok");

    const acceptedDialog = await manager.handleTabRequest({
      id: "int-dialog-accept-1",
      threadKey,
      request: { op: "dialog", tabRef, accept: true, promptText: "Alice" },
    });
    expect(acceptedDialog.outcome.kind).toBe("ok");

    const verifiedDialog = await manager.handleTabRequest({
      id: "int-verify-dialog-1",
      threadKey,
      request: { op: "verify_state", tabRef, condition: { text: "Prompt: Alice" } },
    });
    expect(verifiedDialog.outcome.kind).toBe("ok");
    if (verifiedDialog.outcome.kind === "ok") {
      expect((verifiedDialog.outcome.value as { met: boolean }).met).toBe(true);
    }

    // navigate -> history back -> history forward
    const nav = await manager.handleTabRequest({
      id: "int-nav-2",
      threadKey,
      request: { op: "navigate", tabRef, url: `${baseUrl}/page2` },
    });
    expect(nav.outcome.kind).toBe("ok");

    const status2 = await manager.handleTabRequest({
      id: "int-status-2",
      threadKey,
      request: { op: "status", tabRef },
    });
    expect(status2.outcome.kind).toBe("ok");
    if (status2.outcome.kind === "ok") {
      const s = status2.outcome.value as { title: string; canGoBack: boolean; canGoForward: boolean };
      expect(s.title).toBe("Fixture Page Two");
      expect(s.canGoBack).toBe(true);
      expect(s.canGoForward).toBe(false);
    }

    const back = await manager.handleTabRequest({
      id: "int-back-1",
      threadKey,
      request: { op: "history", tabRef, direction: "back" },
    });
    expect(back.outcome.kind).toBe("ok");

    const fwd = await manager.handleTabRequest({
      id: "int-fwd-1",
      threadKey,
      request: { op: "history", tabRef, direction: "forward" },
    });
    expect(fwd.outcome.kind).toBe("ok");

    // list_tabs and select_tab
    const listed = await manager.handleTabRequest({
      id: "int-list-1",
      threadKey,
      request: { op: "list_tabs" },
    });
    expect(listed.outcome.kind).toBe("ok");
    if (listed.outcome.kind === "ok") {
      const tabs = (listed.outcome.value as { tabs: ReadonlyArray<{ tabId: string }> }).tabs;
      expect(tabs).toHaveLength(1);
      expect(tabs[0]?.tabId).toBe(tabRef.tabId);
    }

    const selTab = await manager.handleTabRequest({
      id: "int-seltab-1",
      threadKey,
      request: { op: "select_tab", url: "/page2" },
    });
    expect(selTab.outcome.kind).toBe("ok");
    if (selTab.outcome.kind === "ok") {
      expect(selTab.outcome.tabRef).toEqual(tabRef);
    }

    // close tab
    const closed = await manager.handleTabRequest({
      id: "int-close-1",
      threadKey,
      request: { op: "close", tabRef },
    });
    expect(closed.outcome.kind).toBe("ok");
    expect(manager.openTabCount).toBe(0);
  }, 30_000);

  it("P1-1 & P1-2: keeps stable isolated-world IDs across DOM shifts, supports pushState history, upload, and fails closed on eval timeout", async () => {
    if (!manager) throw new Error("TabManager not initialized");
    const threadKey = "goat2-local:integration-p1-p2";

    const opened = await manager.handleTabRequest({
      id: "dyn-open-1",
      threadKey,
      request: { op: "open", url: `${baseUrl}/dynamic` },
    });
    expect(opened.outcome.kind).toBe("ok");
    const tabRef = opened.outcome.kind === "ok" ? opened.outcome.tabRef : undefined;
    expect(tabRef).toBeDefined();
    if (!tabRef) return;

    // Initial observe -> capture backendNodeId for "Delete row 3"
    const obs1Res = await manager.handleTabRequest({
      id: "dyn-obs-1",
      threadKey,
      request: { op: "observe", tabRef },
    });
    expect(obs1Res.outcome.kind).toBe("ok");
    const obs1 = obs1Res.outcome.kind === "ok" ? (obs1Res.outcome.value as Observation) : undefined;
    const row3Before = obs1?.elements.find((el) => el.role === "button" && el.name === "Delete row 3");
    expect(row3Before).toBeDefined();
    if (!row3Before) return;
    const originalRow3Id = row3Before.backendNodeId;

    // Main-world JS must NOT see the isolated registry
    const leakCheck = await manager.handleTabRequest({
      id: "dyn-eval-iso",
      threadKey,
      request: { op: "evaluate", tabRef, expression: "typeof globalThis.__goat2_isolated_reg__" },
    });
    expect(leakCheck.outcome.kind).toBe("ok");
    if (leakCheck.outcome.kind === "ok") {
      expect(leakCheck.outcome.value).toEqual({ result: "undefined" });
    }

    // Insert a new button BEFORE "Delete row 3" in the DOM
    const inserted = await manager.handleTabRequest({
      id: "dyn-insert-before",
      threadKey,
      request: {
        op: "evaluate",
        tabRef,
        expression: `(() => {
          const btn = document.createElement("button");
          btn.id = "inserted-before";
          btn.type = "button";
          btn.textContent = "Inserted Before";
          btn.addEventListener("click", () => {
            document.getElementById("action-log").textContent = "clicked:inserted-before";
          });
          const list = document.getElementById("row-list");
          list.insertBefore(btn, list.firstChild);
          return "inserted";
        })()`,
      },
    });
    expect(inserted.outcome.kind).toBe("ok");

    // Run wait_for + observe -> "Delete row 3" must keep the EXACT same backendNodeId
    const waited = await manager.handleTabRequest({
      id: "dyn-wait-1",
      threadKey,
      request: { op: "wait_for", tabRef, condition: { text: "Inserted Before" }, timeoutMs: 2000 },
    });
    expect(waited.outcome.kind).toBe("ok");

    const obs2Res = await manager.handleTabRequest({
      id: "dyn-obs-2",
      threadKey,
      request: { op: "observe", tabRef },
    });
    expect(obs2Res.outcome.kind).toBe("ok");
    const obs2 = obs2Res.outcome.kind === "ok" ? (obs2Res.outcome.value as Observation) : undefined;
    const row3After = obs2?.elements.find((el) => el.role === "button" && el.name === "Delete row 3");
    const insertedEl = obs2?.elements.find((el) => el.role === "button" && el.name === "Inserted Before");
    expect(row3After?.backendNodeId).toBe(originalRow3Id);
    expect(insertedEl).toBeDefined();
    expect(insertedEl?.backendNodeId).not.toBe(originalRow3Id);

    // Click original backendNodeId -> hits "Delete row 3", NOT "Inserted Before"
    const clickRow3 = await manager.handleTabRequest({
      id: "dyn-click-row3",
      threadKey,
      request: {
        op: "click",
        tabRef,
        target: { kind: "ref", elementRef: { frameId: "main", backendNodeId: originalRow3Id } },
      },
    });
    expect(clickRow3.outcome.kind).toBe("ok");

    const verifyClicked = await manager.handleTabRequest({
      id: "dyn-verify-click",
      threadKey,
      request: { op: "verify_state", tabRef, condition: { text: "clicked:delete-row-3" } },
    });
    expect(verifyClicked.outcome.kind).toBe("ok");
    if (verifyClicked.outcome.kind === "ok") {
      expect((verifyClicked.outcome.value as { met: boolean }).met).toBe(true);
    }

    // Remove "Delete row 3" from DOM -> clicking old backendNodeId returns refused("field_mismatch")
    const removed = await manager.handleTabRequest({
      id: "dyn-remove-row3",
      threadKey,
      request: { op: "evaluate", tabRef, expression: 'document.getElementById("delete-row-3").remove(); "removed"' },
    });
    expect(removed.outcome.kind).toBe("ok");

    const staleClick = await manager.handleTabRequest({
      id: "dyn-click-removed",
      threadKey,
      request: {
        op: "click",
        tabRef,
        target: { kind: "ref", elementRef: { frameId: "main", backendNodeId: originalRow3Id } },
      },
    });
    expect(staleClick.outcome).toEqual({ kind: "refused", reason: "field_mismatch" });

    // Upload via CDP isolated world DOM.describeNode + DOM.setFileInputFiles
    // (requires explicit authorized upload root; fails closed without one).
    const tmpDir = NodeFs.mkdtempSync(NodePath.join(NodeOs.tmpdir(), "goat2-bh-upload-"));
    const tmpFile = NodePath.join(tmpDir, "sample.txt");
    NodeFs.writeFileSync(tmpFile, "hello isolated upload");
    try {
      const deniedWithoutRoot = await manager.handleTabRequest({
        id: "dyn-upload-denied",
        threadKey,
        request: {
          op: "upload",
          tabRef,
          target: { kind: "selector", selector: "#file-upload" },
          files: [tmpFile],
        },
      });
      expect(deniedWithoutRoot.outcome).toEqual({ kind: "refused", reason: "params_not_allowed" });

      const uploaded = await manager.handleTabRequest({
        id: "dyn-upload-1",
        threadKey,
        allowedUploadRoots: [tmpDir],
        request: {
          op: "upload",
          tabRef,
          target: { kind: "selector", selector: "#file-upload" },
          files: [tmpFile],
        },
      });
      expect(uploaded.outcome.kind).toBe("ok");

      const fileNameCheck = await manager.handleTabRequest({
        id: "dyn-upload-check",
        threadKey,
        request: { op: "evaluate", tabRef, expression: 'document.getElementById("file-upload").files[0]?.name ?? ""' },
      });
      expect(fileNameCheck.outcome.kind).toBe("ok");
      if (fileNameCheck.outcome.kind === "ok") {
        expect(fileNameCheck.outcome.value).toEqual({ result: "sample.txt" });
      }
    } finally {
      NodeFs.rmSync(tmpDir, { recursive: true, force: true });
    }

    // history.pushState back & forward work in real Chromium
    const pushed = await manager.handleTabRequest({
      id: "dyn-pushstate",
      threadKey,
      request: { op: "evaluate", tabRef, expression: 'history.pushState({ step: 2 }, "", "/spa-step-2"); location.pathname' },
    });
    expect(pushed.outcome.kind).toBe("ok");

    const statusPushed = await manager.handleTabRequest({
      id: "dyn-status-pushed",
      threadKey,
      request: { op: "status", tabRef },
    });
    expect(statusPushed.outcome.kind).toBe("ok");
    if (statusPushed.outcome.kind === "ok") {
      const s = statusPushed.outcome.value as { url: string; canGoBack: boolean; canGoForward: boolean };
      expect(s.url).toContain("/spa-step-2");
      expect(s.canGoBack).toBe(true);
      expect(s.canGoForward).toBe(false);
    }

    const spaBack = await manager.handleTabRequest({
      id: "dyn-spa-back",
      threadKey,
      request: { op: "history", tabRef, direction: "back" },
    });
    expect(spaBack.outcome.kind).toBe("ok");

    const statusAfterBack = await manager.handleTabRequest({
      id: "dyn-status-back",
      threadKey,
      request: { op: "status", tabRef },
    });
    expect(statusAfterBack.outcome.kind).toBe("ok");
    if (statusAfterBack.outcome.kind === "ok") {
      const s = statusAfterBack.outcome.value as { url: string; canGoBack: boolean; canGoForward: boolean };
      expect(s.url).toContain("/dynamic");
      expect(s.canGoBack).toBe(false);
      expect(s.canGoForward).toBe(true);
    }

    const spaFwd = await manager.handleTabRequest({
      id: "dyn-spa-fwd",
      threadKey,
      request: { op: "history", tabRef, direction: "forward" },
    });
    expect(spaFwd.outcome.kind).toBe("ok");

    // evaluate timeout fails closed with unknown/lost_channel (never refused/expired)
    const timedOutEval = await manager.handleTabRequest({
      id: "dyn-eval-timeout",
      threadKey,
      budgetMs: 120,
      request: {
        op: "evaluate",
        tabRef,
        expression: 'new Promise((resolve) => setTimeout(() => resolve("late"), 1500))',
      },
    });
    expect(timedOutEval.outcome).toEqual({ kind: "unknown", reason: "lost_channel" });

    const closed = await manager.handleTabRequest({
      id: "dyn-close-1",
      threadKey,
      request: { op: "close", tabRef },
    });
    expect(closed.outcome.kind).toBe("ok");
  }, 30_000);

  it("R2-P1-1: stale element refs across navigation + wait_for are refused field_mismatch and never click new-page elements", async () => {
    if (!manager) throw new Error("TabManager not initialized");
    const threadKey = "goat2-local:stale-nav-thread";

    const opened = await manager.handleTabRequest({
      id: "nav-stale-open",
      threadKey,
      request: { op: "open", url: `${baseUrl}/dynamic` },
    });
    expect(opened.outcome.kind).toBe("ok");
    const tabRef = opened.outcome.kind === "ok" ? opened.outcome.tabRef : undefined;
    expect(tabRef).toBeDefined();
    if (!tabRef) return;

    const obsPageA = await manager.handleTabRequest({
      id: "nav-stale-obs-a",
      threadKey,
      request: { op: "observe", tabRef },
    });
    expect(obsPageA.outcome.kind).toBe("ok");
    const pageA = obsPageA.outcome.kind === "ok" ? (obsPageA.outcome.value as Observation) : undefined;
    const staleBtn = pageA?.elements.find((el) => el.role === "button" && el.name === "Delete row 3");
    expect(staleBtn).toBeDefined();
    if (!staleBtn) return;

    // Navigate to Page 2 and run wait_for (which observes Page 2 in a fresh isolated world)
    const navigated = await manager.handleTabRequest({
      id: "nav-stale-goto-b",
      threadKey,
      request: { op: "navigate", tabRef, url: `${baseUrl}/page2` },
    });
    expect(navigated.outcome.kind).toBe("ok");

    const waitedB = await manager.handleTabRequest({
      id: "nav-stale-wait-b",
      threadKey,
      request: { op: "wait_for", tabRef, condition: { text: "Arrived on page two" }, timeoutMs: 3000 },
    });
    expect(waitedB.outcome.kind).toBe("ok");
    if (waitedB.outcome.kind === "ok") {
      expect((waitedB.outcome.value as { met: boolean }).met).toBe(true);
    }

    // Clicking the stale ref from Page A MUST be refused field_mismatch and NEVER click Page 2's buttons
    const staleClick = await manager.handleTabRequest({
      id: "nav-stale-click",
      threadKey,
      request: {
        op: "click",
        tabRef,
        target: { kind: "ref", elementRef: { frameId: staleBtn.frameId, backendNodeId: staleBtn.backendNodeId } },
      },
    });
    expect(staleClick.outcome).toEqual({ kind: "refused", reason: "field_mismatch" });

    // Verify Page 2 buttons were NOT clicked and Page 2 IDs are strictly disjoint from Page A's ID
    const obsPageB = await manager.handleTabRequest({
      id: "nav-stale-obs-b",
      threadKey,
      request: { op: "observe", tabRef },
    });
    expect(obsPageB.outcome.kind).toBe("ok");
    if (obsPageB.outcome.kind === "ok") {
      const pageB = obsPageB.outcome.value as Observation;
      expect(pageB.title).toBe("Fixture Page Two");
      expect(pageB.elements.some((el) => el.backendNodeId === staleBtn.backendNodeId)).toBe(false);
    }

    const closed = await manager.handleTabRequest({
      id: "nav-stale-close",
      threadKey,
      request: { op: "close", tabRef },
    });
    expect(closed.outcome.kind).toBe("ok");
  }, 30_000);
});
