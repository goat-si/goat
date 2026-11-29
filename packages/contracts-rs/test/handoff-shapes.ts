import type { HandoffTarget, RequestHandoff } from "../src/index.js";

// Lane P3-V stage 0: a known target kind needs its id; the branded unknown branch cannot stand in.
// @ts-expect-error a browser target requires tabId
const browser: HandoffTarget = { kind: "browser" };
// @ts-expect-error a desktop target requires controlId
const desktop: HandoffTarget = { kind: "desktop" };
// @ts-expect-error a browser target takes tabId, not controlId
const crossed: HandoffTarget = { kind: "browser", controlId: "control:1" };
const ok: RequestHandoff = {
  target: { kind: "browser", tabId: "tab-1" },
  title: "Finish a step in Sign in",
  location: "The agent's browser tab on this environment.",
};
void [browser, desktop, crossed, ok];
