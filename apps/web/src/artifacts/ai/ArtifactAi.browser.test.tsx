// An artifact's window.goat.ai from its own page to a person's answer, in a real Chromium: the hosted frame page, the
// host's own bootstrap, and a host that answers as goat2-host's AI route does.
import "../../app.css";
import "../../index.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import type { HostClient } from "../../host/client.ts";
import { setHostedHttpSource } from "../../hosted/hostedHttp.ts";
import { ArtifactFrame } from "../ArtifactFrame.tsx";
import { hostBootstrap } from "../testing/hostBootstrapTestHarness.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const PAGE = "<!doctype html><button>Summarize</button><p id='out'></p><script>var out=document.getElementById('out');document.querySelector('button').onclick=function(){out.textContent='asking';window.goat.ai.complete('Summarize').then(function(v){out.textContent=v;parent.postMessage({page:v},'*');},function(e){out.textContent=e.message;parent.postMessage({page:e.message},'*');});};document.querySelector('button').click();</script>";
const cleanup: Array<() => void> = [];
afterEach(async () => { for (const fn of cleanup.splice(0)) await act(async () => fn()); setHostedHttpSource(null); });

function host(unavailable: string | null = null) {
  const state = { allowed: false, paused: false, left: 100, asked: [] as string[] };
  const status = () => ({ allowed: state.allowed, paused: state.paused, changedSinceConsent: false, callsLeftToday: state.left, callsPerDay: 100, model: unavailable ? null : "small-model", unavailable });
  const answer = (value: unknown, code = 200) => new Response(JSON.stringify(value), { status: code });
  const fetcher = (async (url: string) => {
    if (url.includes("/render/")) return new Response(PAGE.replace("<!doctype html>", "<!doctype html>" + hostBootstrap(window.location.origin, ["ai"])), { headers: { "content-type": "text/html" } });
    const op = url.split("/").at(-1)!;
    state.asked.push(op);
    if (op === "allow") state.allowed = true;
    if (op === "stop") state.allowed = false;
    if (op === "pause" || op === "resume") state.paused = op === "pause";
    if (op !== "complete") return answer({ value: status() });
    if (!state.allowed) return answer({ code: "ai_consent_required" }, 403);
    if (unavailable) return answer({ code: unavailable }, 403);
    state.left -= 1;
    return answer({ value: "Three open questions." });
  }) as unknown as typeof fetch;
  setHostedHttpSource(() => fetcher);
  const client = {
    command: async (body: { capabilities?: unknown }) => {
      expect(body.capabilities).toEqual({ storage: false, ai: true });
      return { ok: true, value: { artifactRender: { renderUrl: "/api/artifacts/render/t/index.html", expiresAt: 0, artifactId: "a", version: 1, versionId: "v", contentSha256: "x", frameGeneration: 1, capabilities: { storage: false, ai: true }, bridgeHandle: "handle" } } };
    },
  } as unknown as HostClient;
  return { state, client };
}

const bar = () => document.querySelector<HTMLElement>("[data-artifact-ai]");
const until = (state: string) => vi.waitFor(async () => { await act(async () => {}); expect(bar()?.dataset.artifactAi).toBe(state); }, { timeout: 10_000 });
const press = (op: string) => act(async () => { document.querySelector<HTMLButtonElement>(`[data-artifact-ai-action="${op}"]`)!.click(); });
const pageSays = () => new Promise<string>((resolve) => {
  const on = (event: MessageEvent) => { if (event.data && typeof event.data.page === "string") { window.removeEventListener("message", on); resolve(event.data.page); } };
  window.addEventListener("message", on);
});

async function mount(unavailable: string | null = null) {
  const h = host(unavailable);
  const element = document.body.appendChild(document.createElement("div"));
  element.style.cssText = "display:flex;flex-direction:column;height:360px;width:720px";
  const root = createRoot(element);
  cleanup.push(() => { root.unmount(); element.remove(); });
  const said = pageSays();
  await act(async () => root.render(<ArtifactFrame client={h.client} artifact={{ artifactId: "a", machine: null }} version={1} title="Notes" storage={false} ai />));
  return { ...h, said };
}

it("waits for the person, answers after Allow, and can be paused and turned off", async () => {
  const { state, said } = await mount();
  await until("asking");
  expect(bar()!.textContent).toContain("small-model");
  expect(bar()!.getAttribute("role")).toBe("alert");
  await press("allow");
  expect(await said).toBe("Three open questions.");
  await until("on");
  expect(bar()!.textContent).toContain("99");
  await press("pause");
  await until("paused");
  await press("resume");
  await until("on");
  await press("stop");
  await until("off");
  expect(state.asked.filter((op) => op === "complete")).toHaveLength(2);
});

it("ends the page's call when the person says Not now", async () => {
  const { state, said } = await mount();
  await until("asking");
  await press("decline");
  expect(await said).toBe("ai_consent_required");
  await until("off");
  expect(state.allowed).toBe(false);
});

it("says that the model may not receive Google Workspace data, and offers nothing to allow", async () => {
  const { state } = await mount("google_ai_transfer_blocked");
  await until("unavailable");
  expect(bar()!.textContent).toContain("Google Workspace");
  expect(bar()!.querySelector("[data-artifact-ai-action]")).toBeNull();
  expect(state.allowed).toBe(false);
});
