// Test-only entry for the Rust parity run (parity.rs): the engine-helper's own SlackIpc on the
// host's JSONL protocol, with Slack's API, socket, file and upload hosts pointed at the mock Slack
// that the native runtime talks to in the same run. Nothing here ships.
import { createInterface } from "node:readline";

import { createSlackIpc } from "../../../../../apps/engine-helper/src/slack/ipc.ts";
import { defaultFetchImpl, defaultWebSocketFactory } from "../../../../../apps/engine-helper/src/slack/webApi.ts";
import type { SlackHttpFetch } from "../../../../../apps/engine-helper/src/slack/types.ts";

const origin = process.env.SLACK_PARITY_ORIGIN ?? "";
const handoffTimeoutMs = Number(process.env.SLACK_PARITY_HANDOFF_MS ?? "5000");

/** A checked Slack URL, dialed on the mock instead (the same rewrite the Rust test seam does). */
function reroute(raw: string, websocket: boolean): string {
  const url = new URL(raw);
  if (url.origin === origin) return raw;
  const base = websocket ? origin.replace(/^http:/, "ws:") : origin;
  return base + url.pathname + url.search;
}

const fetchImpl: SlackHttpFetch = (url, init) => defaultFetchImpl(reroute(url, false), init);

const ipc = createSlackIpc({
  write: (frame) => {
    process.stdout.write(JSON.stringify(frame) + "\n");
  },
  apiBaseUrl: origin + "/api",
  fetchImpl,
  webSocketFactory: (url) => defaultWebSocketFactory(reroute(url, true)),
  handoffTimeoutMs,
  sidecarOverrides: {
    reconnect: { initialDelayMs: 10, maxDelayMs: 50, multiplier: 2, jitterRatio: 0 },
  },
});

const lines = createInterface({ input: process.stdin });
lines.on("line", (line) => {
  ipc.handleLine(line);
});
lines.on("close", () => {
  void ipc.close().finally(() => process.exit(0));
});
