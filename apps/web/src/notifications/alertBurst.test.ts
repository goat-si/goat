// @vitest-environment jsdom
import { beforeEach, describe, expect, it } from "vitest";
import { ALERT_BURST_COUNT, AlertBursts, MUTE_MS, mutedAlertStore, parseMutedAlerts } from "./alertBurst.ts";

const KEY = "goat2.notifications.muted.v1";
const scout = { key: "bot:scout", name: "Scout" };
const other = { key: "bot:other", name: "Other" };
beforeEach(() => {
  localStorage.removeItem(KEY);
  window.dispatchEvent(new StorageEvent("storage", { key: KEY, newValue: null }));
});

describe("alert bursts", () => {
  it("offers the mute at the tenth alert within 60 seconds, not at the ninth", () => {
    const bursts = new AlertBursts();
    expect(ALERT_BURST_COUNT).toBe(10);
    for (let i = 0; i < 9; i++) bursts.record(scout, i * 6_000);
    expect(bursts.get()).toBeNull();
    bursts.record(scout, 59_999);
    expect(bursts.get()).toEqual({ source: scout, mutedUntil: null });
  });

  it("does not add up alerts that are spread out, or alerts of different sources", () => {
    const bursts = new AlertBursts();
    for (let i = 0; i < 30; i++) bursts.record(scout, i * 7_000);
    expect(bursts.get()).toBeNull();
    for (let i = 0; i < 9; i++) { bursts.record(scout, 500_000 + i); bursts.record(other, 500_000 + i); }
    expect(bursts.get()).toBeNull();
  });

  it("mutes for an hour, says until when, and unmutes", () => {
    const bursts = new AlertBursts();
    for (let i = 0; i < 10; i++) bursts.record(scout, 1_000);
    bursts.mute(scout, 2_000);
    expect(bursts.get()).toEqual({ source: scout, mutedUntil: 2_000 + MUTE_MS });
    expect(bursts.isMuted(scout.key, 2_000 + MUTE_MS - 1)).toBe(true);
    expect(bursts.isMuted(other.key, 3_000)).toBe(false);
    expect(bursts.isMuted(scout.key, 2_000 + MUTE_MS)).toBe(false);
    bursts.unmute(scout.key);
    expect(bursts.isMuted(scout.key, 3_000)).toBe(false);
    expect(bursts.get()).toBeNull();
    expect(mutedAlertStore.get()).toEqual({});
  });

  it("stays quiet about a dismissed source for ten minutes, and about no other", () => {
    const bursts = new AlertBursts();
    const burst = (source: typeof scout, at: number) => { for (let i = 0; i < 10; i++) bursts.record(source, at); };
    burst(scout, 1_000);
    bursts.dismiss(1_000);
    burst(scout, 300_000);
    expect(bursts.get()).toBeNull();
    burst(other, 300_000);
    expect(bursts.get()?.source).toEqual(other);
    bursts.dismiss(300_000);
    burst(scout, 700_000);
    expect(bursts.get()?.source).toEqual(scout);
  });

  it("reads only well-formed mutes, and never one longer than an hour ahead", () => {
    expect(parseMutedAlerts({ a: { name: "A", until: 5 }, b: { name: 1, until: 5 }, c: { name: "C", until: "x" }, d: null })).toEqual({ a: { name: "A", until: 5 } });
    localStorage.setItem(KEY, JSON.stringify({ [scout.key]: { name: "Scout", until: Number.MAX_SAFE_INTEGER } }));
    window.dispatchEvent(new StorageEvent("storage", { key: KEY, newValue: "x" }));
    expect(new AlertBursts().isMuted(scout.key, 1_000)).toBe(false);
  });
});
