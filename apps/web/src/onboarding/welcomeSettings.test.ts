import { describe, expect, it, vi } from "vitest";
import { readWelcomeSettings, setWelcomeDefault, watchWelcomeSettings, writeWelcomeSettings } from "./welcomeSettings.ts";
import type { HostClient } from "../host/client.ts";
import { observeFreshIdentity, readFreshIdentityObserved } from "./freshIdentitySignal.ts";

const client = (result: unknown) => ({ clientSettingsCommand: vi.fn().mockResolvedValue(result) }) as unknown as HostClient;
describe("welcome settings host bridge", () => {
  it("answers instead of throwing for a client without client settings or a failing command", async () => {
    await expect(readWelcomeSettings({} as unknown as HostClient)).resolves.toMatchObject({ ok: false, unsupported: true });
    await expect(writeWelcomeSettings({} as unknown as HostClient, { onboardingStartedAt: "2026-01-01T00:00:00Z" })).resolves.toMatchObject({ ok: false, unsupported: true });
    const broken = { clientSettingsCommand: vi.fn().mockRejectedValue(new Error("socket closed")) } as unknown as HostClient;
    await expect(readWelcomeSettings(broken)).resolves.toEqual({ ok: false, error: "socket closed", unsupported: false });
  });
  it("reads and confirms the explicit welcome-start marker", async () => {
    const onboardingStartedAt = "2026-01-01T00:00:00Z";
    const host = client({ ok: true, value: { onboardingStartedAt } });
    expect(await readWelcomeSettings(host)).toEqual({ ok: true, value: { onboardingStartedAt } });
    expect(await writeWelcomeSettings(host, { onboardingStartedAt })).toEqual({ ok: true, value: { onboardingStartedAt } });
    expect(await writeWelcomeSettings(client({ ok: true, value: {} }), { onboardingStartedAt })).toMatchObject({ ok: false, unsupported: false });
    expect(await readWelcomeSettings(client({ ok: true, value: { onboardingStartedAt: 3 } }))).toMatchObject({ ok: false });
  });
  it("clears a fresh observation only after the start marker is confirmed", async () => {
    const host = client({ ok: true, value: {} });
    observeFreshIdentity(host, true);
    const onboardingStartedAt = "2026-01-01T00:00:00Z";
    expect(await writeWelcomeSettings(host, { onboardingStartedAt })).toMatchObject({ ok: false });
    expect(readFreshIdentityObserved(host)).toBe(true);
    vi.mocked(host.clientSettingsCommand).mockResolvedValueOnce({ ok: true, value: { onboardingStartedAt } } as never);
    expect(await writeWelcomeSettings(host, { onboardingStartedAt })).toMatchObject({ ok: true });
    expect(readFreshIdentityObserved(host)).toBe(false);
  });
  it("reads an explicitly persisted model", async () => {
    const value = { defaultModelSelection: { instanceId: "p", model: "m" } };
    expect(await readWelcomeSettings(client({ ok: true, value }))).toEqual({ ok: true, value });
  });
  it("reports unsupported hosts and rejects a host that drops a requested field", async () => {
    expect(await readWelcomeSettings(client({ ok: false, error: { code: "unavailable", reason: "unsupported", message: "Unsupported" } }))).toMatchObject({ ok: false, unsupported: true });
    expect(await writeWelcomeSettings(client({ ok: true, value: {} }), { onboardingCompletedAt: "2026-01-01T00:00:00Z" })).toMatchObject({ ok: false });
  });
  it("notifies subscribers only after a confirmed model write and supports clearing it", async () => {
    const host = client({ ok: true, value: { defaultModelSelection: { instanceId: "p", model: "m" } } });
    const listener = vi.fn();
    const stop = watchWelcomeSettings(host, listener);
    await setWelcomeDefault(host, { instanceId: "p", model: "m" });
    expect(listener).toHaveBeenCalledWith({ defaultModelSelection: { instanceId: "p", model: "m" } });
    vi.mocked(host.clientSettingsCommand).mockResolvedValueOnce({ ok: true, value: {} } as never);
    expect(await setWelcomeDefault(host, null)).toEqual({ ok: true, value: {} });
    stop();
    expect(listener).toHaveBeenCalledTimes(2);
  });
});

describe("model selection validation", () => {
  it("accepts equivalent options regardless of order", async () => {
    const expected = { instanceId: "p", model: "m", options: [{ id: "a", value: true }, { id: "b", value: "high" }] };
    const host = client({ ok: true, value: { defaultModelSelection: { model: "m", instanceId: "p", options: [...expected.options].reverse() } } });
    expect(await setWelcomeDefault(host, expected)).toMatchObject({ ok: true });
  });
  it.each([{ options: "broken" }, { options: [{ id: "a", value: 7 }] }, { options: [{ id: 9, value: true }] }, { instanceId: "", model: "m" }])("rejects malformed model objects %#", async (malformed) => {
    const host = client({ ok: true, value: { defaultModelSelection: { instanceId: "p", model: "m", ...malformed } } });
    expect(await readWelcomeSettings(host)).toMatchObject({ ok: false, unsupported: false });
  });
});
