// P15-10 evidence: an MCP app timeline row renders through the timeline.itemRenderer slot in real Chromium, light and
// dark: FeatureSlot loads the slot host and the generated index, the index loads the mcp-app feature's chunk, and the
// feature's McpAppFrame shows the app the host minted (a sandboxed iframe) in place of the row.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { page } from "vitest/browser";
import { ThreadId, TurnItemId } from "@goat2/contracts";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import type { TimelineItemSlotProps } from "../feature-sdk/slots.ts";
import type { HostClient } from "../host/client.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import type { CommandBody, CommandResult } from "../host/wire.ts";
import { TimelineThreadContext } from "../timeline/threadContext.ts";
import { FeatureSlot } from "./FeatureSlot.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const THREAD_ID = ThreadId.make("t-mcp-slot");

function appHtml(theme: "light" | "dark"): string {
  const fg = theme === "dark" ? "#E6E8EC" : "#1A1D23";
  const muted = theme === "dark" ? "#9AA1AD" : "#5B616B";
  const line = theme === "dark" ? "#2A2F38" : "#E4E6EA";
  const rows = [["#7712", "Antigravity model list per account", "81 / 81"], ["#7709", "Pool failover banner", "64 / 64"], ["#7701", "Fleet update rail", "47 / 48"]]
    .map(([pr, title, tests]) => "<tr><td>" + pr + "</td><td>" + title + "</td><td class=n>" + tests + "</td></tr>")
    .join("");
  return "<!doctype html><html><head><meta charset=utf-8><style>:root{color-scheme:" + theme + "}html,body{margin:0;background:transparent;color:" + fg +
    ";font:13px system-ui,sans-serif}main{padding:16px}h1{font-size:14px;margin:0 0 4px}p{margin:0 0 12px;color:" + muted +
    "}table{width:100%;border-collapse:collapse}td{padding:8px 4px;border-top:1px solid " + line + "}td.n{text-align:right;color:" + muted +
    "}</style></head><body><main><h1>Release dashboard</h1><p>Pull requests in the next npm release</p><table>" + rows + "</table></main></body></html>";
}

function fakeClient(theme: "light" | "dark"): HostClient {
  const command = async (body: CommandBody): Promise<CommandResult> =>
    body.type === "create_asset_url"
      ? ({ type: "command_result", reqId: "asset", ok: true, value: { assetUrl: { relativeUrl: "data:text/html;charset=utf-8," + encodeURIComponent(appHtml(theme)), expiresAt: Date.now() + 3_600_000 } } } as CommandResult)
      : ({ type: "command_result", reqId: "cmd", ok: true } as CommandResult);
  const snapshot = { connection: "open", state: { cards: {}, threads: { [THREAD_ID]: { lines: [] } }, hostStatus: null } };
  return {
    command,
    mcpAppRequest: async () => ({ type: "command_result", reqId: "mcp", ok: true, value: {} }),
    getSnapshot: () => snapshot,
    subscribe: () => () => {},
    setDocumentHidden: () => {},
  } as unknown as HostClient;
}

const row = {
  kind: "mcp-app",
  id: "mcp-app:item-1",
  createdAt: "2026-12-13T00:00:00.000Z",
  sourceThreadId: THREAD_ID,
  itemId: TurnItemId.make("item-1"),
  revision: "1",
  mcpApp: { attachmentId: "att-release-dashboard", server: "release-tools", tool: "show_dashboard", resourceUri: "ui://release-tools/dashboard" },
} as unknown as TimelineItemSlotProps["row"];

afterEach(() => {
  document.documentElement.classList.remove("dark");
  document.documentElement.style.colorScheme = "";
});

describe("MCP app row through the timeline.itemRenderer slot", () => {
  for (const theme of ["light", "dark"] as const) {
    it(`${theme}: renders the minted app in its sandboxed frame`, async () => {
      await page.viewport(820, 520);
      document.documentElement.classList.toggle("dark", theme === "dark");
      document.documentElement.style.colorScheme = theme;
      const host = document.createElement("div");
      // The timeline sits in a V1Boundary in the app: the lifted Tailwind classes are scoped to [data-v1].
      host.setAttribute("data-v1", "");
      host.style.cssText = "width:760px;padding:24px;background:var(--background)";
      document.body.append(host);
      const root = createRoot(host);
      try {
        await act(async () => {
          root.render(
            <HostProvider value={{ client: fakeClient(theme), now: () => new Date(), desktop: false, build: null }}>
              <TimelineThreadContext value={THREAD_ID}>
                <FeatureSlot
                  slot="timeline.itemRenderer"
                  context={{ item: "mcp-app" }}
                  pending={<div data-slot-pending="" />}
                  props={{ row, environmentId: GOAT2_ENVIRONMENT_ID, conversationThreadId: THREAD_ID, awaitingUser: false, onSendAppMessage: undefined, onFullscreenChange: () => undefined }}
                />
              </TimelineThreadContext>
            </HostProvider>,
          );
        });
        await expect.poll(() => host.querySelector("[data-mcp-app-frame] iframe")?.getAttribute("src") ?? "", { timeout: 15_000 }).toMatch(/^data:text\/html/);
        await expect.poll(() => host.querySelector("[data-mcp-app-skeleton]"), { timeout: 15_000 }).toBeNull();
        expect(host.querySelector("[data-mcp-app-frame] iframe")?.getAttribute("sandbox")).toBe("allow-scripts allow-forms");
        expect(host.querySelector("[data-slot-pending]")).toBeNull();
        await page.screenshot({ element: host, path: `../../../../.vitest/feature-slot-mcp-app-${theme}.png` });
      } finally {
        await act(async () => root.unmount());
        host.remove();
      }
    });
  }
});
