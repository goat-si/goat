import { describe, expect, it, vi } from "vitest";
import type { ArtifactRender } from "@goat2/contracts-rs";
import { ArtifactAiSession, MAX_WAITING_CALLS, readAiMessage, type AiMessage } from "./aiSession.ts";

const RENDER = { bridgeHandle: "secret-handle", frameGeneration: 3, capabilities: { storage: false, ai: true } } as unknown as ArtifactRender;
const STATUS = { allowed: true, paused: false, changedSinceConsent: false, callsLeftToday: 9, callsPerDay: 10, model: "m", unavailable: null };
const message = (op: string, args: Record<string, unknown> = {}, id = 1): AiMessage => ({ type: "goat.ai", id, op, args });

function host(answer: (op: string, body: Record<string, unknown>) => { status?: number; body: unknown } | Promise<{ status?: number; body: unknown }>) {
  const calls: { op: string; body: Record<string, unknown>; authorization: string | null }[] = [];
  const fetcher = (async (url: string, init: RequestInit) => {
    const op = url.split("/").at(-1)!;
    const body = JSON.parse(String(init.body)) as Record<string, unknown>;
    calls.push({ op, body, authorization: new Headers(init.headers).get("authorization") });
    const { status = 200, body: value } = await answer(op, body);
    return new Response(JSON.stringify(value), { status });
  }) as unknown as typeof fetch;
  return { calls, session: new ArtifactAiSession(fetcher, "http://host", RENDER) };
}

describe("window.goat.ai in the shell", () => {
  it("takes only the page's own calls from a frame", () => {
    for (const op of ["complete", "json", "limits"]) expect(readAiMessage({ type: "goat.ai", id: 1, op, args: {} })?.op).toBe(op);
    for (const op of ["allow", "stop", "pause", "resume", "status", "../render"]) expect(readAiMessage({ type: "goat.ai", id: 1, op, args: {} })).toBeNull();
    expect(readAiMessage({ type: "goat.storage", id: 1, op: "complete" })).toBeNull();
    expect(readAiMessage({ type: "goat.ai", id: "1", op: "complete" })).toBeNull();
  });

  it("sends the prompt with the handle and nothing else the page put in", async () => {
    const h = host((op) => ({ body: { value: op === "status" ? STATUS : "hi" } }));
    expect(await h.session.call(message("complete", { prompt: "p", schema: {}, model: "x", frameGeneration: 99 }))).toEqual({ ok: true, value: "hi" });
    expect(h.calls[0]).toEqual({ op: "complete", body: { prompt: "p", frameGeneration: 3 }, authorization: "Bearer secret-handle" });
  });

  it("asks the person once and then sends the waiting call again", async () => {
    let allowed = false;
    const h = host((op) => {
      if (op === "allow") { allowed = true; return { body: { value: STATUS } }; }
      if (op === "status") return { body: { value: { ...STATUS, allowed } } };
      return allowed ? { body: { value: "hi" } } : { status: 403, body: { code: "ai_consent_required" } };
    });
    const reply = h.session.call(message("complete", { prompt: "p" }));
    await vi.waitFor(() => expect(h.session.getSnapshot().asking).toBe(true));
    await h.session.act("allow");
    expect(await reply).toEqual({ ok: true, value: "hi" });
    expect(h.session.getSnapshot()).toMatchObject({ asking: false, status: { allowed: true } });
  });

  it("does not ask again after Not now", async () => {
    const h = host((op) => (op === "status" ? { body: { value: { ...STATUS, allowed: false } } } : { status: 403, body: { code: "ai_consent_required" } }));
    const first = h.session.call(message("complete", { prompt: "p" }));
    await vi.waitFor(() => expect(h.session.getSnapshot().asking).toBe(true));
    h.session.decline();
    expect(await first).toEqual({ ok: false, code: "ai_consent_required" });
    expect(await h.session.call(message("complete", { prompt: "p" }))).toEqual({ ok: false, code: "ai_consent_required" });
    expect(h.session.getSnapshot().asking).toBe(false);
  });

  it("runs calls one after the other and holds only a few", async () => {
    let running = 0; let most = 0;
    const h = host(async (op) => {
      if (op === "status") return { body: { value: STATUS } };
      running += 1; most = Math.max(most, running);
      await Promise.resolve();
      running -= 1;
      return { body: { value: "hi" } };
    });
    const replies = await Promise.all(Array.from({ length: MAX_WAITING_CALLS + 2 }, (_, i) => h.session.call(message("complete", { prompt: String(i) }, i))));
    expect(most).toBe(1);
    expect(replies.filter((reply) => reply.code === "busy")).toHaveLength(2);
    expect((await h.session.call(message("complete", { prompt: "after" }))).ok).toBe(true);
    const limits = await Promise.all(Array.from({ length: 50 }, (_, i) => h.session.call(message("limits", {}, i))));
    expect(limits.filter((reply) => reply.ok)).toHaveLength(MAX_WAITING_CALLS);
  });

  it("answers every waiting call when its frame goes", async () => {
    const h = host((op) => (op === "status" ? { body: { value: { ...STATUS, allowed: false } } } : { status: 403, body: { code: "ai_consent_required" } }));
    const replies = [h.session.call(message("complete", { prompt: "a" })), h.session.call(message("complete", { prompt: "b" }, 2))];
    await vi.waitFor(() => expect(h.session.getSnapshot().asking).toBe(true));
    h.session.close();
    expect((await Promise.all(replies)).map((reply) => reply.ok)).toEqual([false, false]);
    expect(h.calls.filter((call) => call.op === "complete")).toHaveLength(1);
  });
});
