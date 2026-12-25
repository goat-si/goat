import type { HandoffTarget, RequestHandoff } from "../src/index.js";
import { isKnownHandoffTarget } from "../src/index.js";

// Lane P3-V stage 0: a known target kind needs its id; the branded unknown branch cannot stand in.
// @ts-expect-error a browser target requires tabId
const browser: HandoffTarget = { kind: "browser" };
// @ts-expect-error a desktop target requires controlId
const desktop: HandoffTarget = { kind: "desktop" };
// @ts-expect-error -- a phone target requires deviceId
const phoneless: HandoffTarget = { kind: "phone" };
// @ts-expect-error -- an mcp_sign_in target requires server
const serverless: HandoffTarget = { kind: "mcp_sign_in" };
// @ts-expect-error a browser target takes tabId, not controlId
const crossed: HandoffTarget = { kind: "browser", controlId: "control:1" };
const ok: RequestHandoff = {
  target: { kind: "browser", tabId: "tab-1" },
  title: "Finish a step in Sign in",
  location: "The agent's browser tab on this environment.",
};

// Consumers narrow through the guard, then by kind.
function describe(target: HandoffTarget): string {
  if (isKnownHandoffTarget(target)) {
    if (target.kind === "browser") {
      const tab: string = target.tabId;
      return `tab ${tab}`;
    }
    if (target.kind === "phone") {
      const device: string = target.deviceId;
      return `phone ${device}`;
    }
    if (target.kind === "mcp_sign_in") {
      const server: string = target.server;
      return `mcp ${server}`;
    }
    const control: string = target.controlId;
    return `desktop ${control}`;
  }
  // A newer build's target: shown generically.
  const kind: string = target.kind;
  return `unknown ${kind}`;
}

// An unknown kind read from JSON is a HandoffTarget and round-trips unchanged.
const parsed = JSON.parse('{"kind":"kiosk","kioskId":"kiosk-1"}') as HandoffTarget;
const again: HandoffTarget = JSON.parse(JSON.stringify(parsed)) as HandoffTarget;
void [browser, desktop, phoneless, serverless, crossed, ok, describe(ok.target), describe(again)];
