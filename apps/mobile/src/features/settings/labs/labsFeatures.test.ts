import { describe, expect, it, vi } from "vite-plus/test";

vi.mock("react-native", () => ({
  AppState: { currentState: "active", addEventListener: () => ({ remove: () => {} }) },
  Platform: { OS: "ios" },
}));

import type { Part12Flags, Part12Launch, Part12Record } from "../../../perf/part12Flags";
import {
  LABS_INCLUDED,
  LABS_NATIVE_FEEDS,
  LABS_RUST_CLIENT,
  labsNotice,
  labsResettable,
  labsSwitchRow,
  type LabsAvailability,
  type LabsSwitchFeature,
} from "./labsFeatures";

const SAFE: Part12Flags = {
  "mobile.clientCore": "rn",
  "mobile.feedThread": "rn",
  "mobile.feedBot": "rn",
  "mobile.conversationCache": "off",
};
const LINKED: LabsAvailability = { threadFeed: true, botFeed: true, conversationCache: true, clientCore: true };
const THREAD: LabsSwitchFeature = { flag: "mobile.feedThread", requires: "threadFeed" };

function record(fields: Partial<Part12Record> = {}): Part12Record {
  return { overrides: {}, killed: null, pendingLaunches: 0, trace: false, ...fields };
}

function row(
  launch: Partial<Part12Flags>,
  stored: Part12Record | null,
  availability = LINKED,
  feature = THREAD,
  launchSource: Part12Launch["source"] = "defaults",
) {
  return labsSwitchRow({ feature, launchFlags: { ...SAFE, ...launch }, launchSource, record: stored, availability });
}

describe("Labs catalog", () => {
  it("lists every Part 12 flag exactly once and lists the 4 graduated improvements", () => {
    const listed = [...LABS_NATIVE_FEEDS, ...LABS_RUST_CLIENT].map((feature) => feature.flag as string);
    expect([...listed].sort()).toEqual(Object.keys(SAFE).sort());
    expect(LABS_INCLUDED).toHaveLength(4);
  });
});

describe("Labs switch rows", () => {
  it("says whether a feature runs now and what the next launch does, on by default (Cut R4)", () => {
    const turnedOff = record({ overrides: { "mobile.feedThread": "rn" } });
    expect(row({ "mobile.feedThread": "native" }, record())).toMatchObject({
      status: "active",
      chosen: true,
      editable: true,
      switchable: true,
    });
    expect(row({ "mobile.feedThread": "native" }, turnedOff)).toMatchObject({ status: "next-off", chosen: false });
    expect(row({}, turnedOff)).toMatchObject({ status: "off", chosen: false });
    // A launch that ran safe values (an older record, a lifted kill): the default comes back at the next launch.
    expect(row({}, record())).toMatchObject({ status: "next-on", chosen: true });
    // An override equal to the default reads like no override.
    const explicit = record({ overrides: { "mobile.feedThread": "native" } });
    expect(row({ "mobile.feedThread": "native" }, explicit)).toMatchObject({ status: "active", chosen: true });
  });

  it("applies a kill to the next launch whatever was chosen, and locks the switch", () => {
    const killed = record({ overrides: { "mobile.feedThread": "native" }, killed: "crash-loop" });
    expect(row({}, killed)).toMatchObject({ status: "off", chosen: true, editable: false, switchable: true });
    // A manual kill during a launch that runs the feature: on now, off from the next launch.
    const manual = record({ overrides: { "mobile.feedThread": "native" }, killed: "manual" });
    expect(row({ "mobile.feedThread": "native" }, manual)).toMatchObject({ status: "next-off", editable: false });
  });

  it("holds the choices after a crash-loop kill the guard could not save, until Turn back on clears the streak", () => {
    // loadPart12Launch returned crash-loop but its write failed: the record is not killed and still holds the streak.
    const unsaved = record({ overrides: { "mobile.feedThread": "native" }, pendingLaunches: 2 });
    expect(row({}, unsaved, LINKED, THREAD, "crash-loop")).toMatchObject({ status: "off", chosen: true, editable: false });
    const resumed = record({ overrides: { "mobile.feedThread": "native" } });
    expect(row({}, resumed, LINKED, THREAD, "crash-loop")).toMatchObject({ status: "next-on", editable: true });
    // A launch that is merely pending (the first 10 s of an experimental launch) holds nothing.
    const pending = record({ overrides: { "mobile.feedThread": "native" }, pendingLaunches: 2 });
    expect(row({ "mobile.feedThread": "native" }, pending, LINKED, THREAD, "overrides")).toMatchObject({
      status: "active",
      editable: true,
    });
  });

  it("offers no switch where the build cannot run the feature, or is still being asked", () => {
    const missing = { ...LINKED, threadFeed: false };
    expect(row({}, record(), missing)).toMatchObject({ status: "unavailable", editable: false, switchable: false });
    const asking = { ...LINKED, conversationCache: null };
    const cache: LabsSwitchFeature = { flag: "mobile.conversationCache", requires: "conversationCache" };
    expect(row({}, record(), asking, cache)).toMatchObject({ status: "checking", switchable: false });
  });

  it("offers the Rust client core switch only when GoatPenRs is linked", () => {
    const core = LABS_RUST_CLIENT.find((feature) => feature.flag === "mobile.clientCore")!;
    const stored = record({ overrides: { "mobile.clientCore": "rust" } });
    expect(row({ "mobile.clientCore": "rust" }, stored, LINKED, core)).toMatchObject({
      status: "active",
      chosen: true,
      editable: true,
      switchable: true,
    });
    expect(row({ "mobile.clientCore": "rust" }, stored, { ...LINKED, clientCore: false }, core)).toMatchObject({
      status: "unavailable",
      chosen: true,
      editable: false,
      switchable: false,
    });
    expect(row({}, record(), { ...LINKED, clientCore: null }, core)).toMatchObject({
      status: "checking",
      switchable: false,
    });
  });

  it("locks the switches when the record cannot be read, and still says what runs now", () => {
    expect(row({ "mobile.feedThread": "native" }, null)).toMatchObject({ status: "active", editable: false });
    expect(row({}, null)).toMatchObject({ status: "off", editable: false });
  });
});

describe("Labs notice", () => {
  it("explains a crash-loop kill until Settings lifts it", () => {
    const killed = record({ killed: "crash-loop" });
    expect(labsNotice({ launchSource: "crash-loop", record: killed, lifted: null })).toBe("crash-loop");
    // The Cut R4 defaults come back after Turn back on even with no stored choice.
    expect(labsNotice({ launchSource: "crash-loop", record: record(), lifted: "resume" })).toBe("resumed");
    // Nothing left to come back once every switch is off.
    const allOff = record({ overrides: { ...SAFE } });
    expect(labsNotice({ launchSource: "crash-loop", record: allOff, lifted: "resume" })).toBeNull();
    expect(labsNotice({ launchSource: "crash-loop", record: record(), lifted: "reset" })).toBeNull();
  });

  it("keeps the crash notice when the guard could not save its kill", () => {
    // The record is not killed, but this launch ran safe values because of the crash loop.
    const unsaved = record({ overrides: { "mobile.feedBot": "native" }, pendingLaunches: 2 });
    expect(labsNotice({ launchSource: "crash-loop", record: unsaved, lifted: null })).toBe("crash-loop");
  });

  it("keeps the crash notice on every later launch while the kill holds", () => {
    const killed = record({ overrides: { "mobile.feedBot": "native" }, killed: "crash-loop" });
    expect(labsNotice({ launchSource: "crash-loop", record: killed, lifted: null })).toBe("crash-loop");
    // Even if a resume earlier in this process was undone by a new kill (perf harness), the record wins.
    expect(labsNotice({ launchSource: "overrides", record: killed, lifted: "resume" })).toBe("crash-loop");
  });

  it("tells a manual kill, a storage failure at launch and an unreadable record apart", () => {
    expect(labsNotice({ launchSource: "defaults", record: record({ killed: "manual" }), lifted: null })).toBe("paused");
    expect(labsNotice({ launchSource: "storage-error", record: record(), lifted: null })).toBe("storage-launch");
    expect(labsNotice({ launchSource: "overrides", record: null, lifted: null })).toBe("storage-read");
    expect(labsNotice({ launchSource: "defaults", record: record(), lifted: null })).toBeNull();
    expect(labsNotice({ launchSource: "overrides", record: record(), lifted: null })).toBeNull();
  });
});

describe("Reset all", () => {
  it("has something to undo only with a chosen feature or a kill", () => {
    expect(labsResettable(null)).toBe(false);
    expect(labsResettable(record())).toBe(false);
    expect(labsResettable(record({ overrides: { "mobile.feedBot": "native" } }))).toBe(true);
    expect(labsResettable(record({ killed: "crash-loop" }))).toBe(true);
  });
});
