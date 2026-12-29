// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { GlobalSkillEntry, HostSettings } from "@goat2/contracts-rs";
import { HostClient } from "./host/client.ts";
import { demoWorld } from "./host/demoWorld.ts";
import { FakeHost } from "./host/fakeHost.ts";
import { HostProvider } from "./host/HostProvider.tsx";
import { memoryStorage } from "./host/outbox.ts";
import type { ConnectionState, Transport } from "./host/transport.ts";
import type { ClientFrame, HostFrame } from "./host/wire.ts";
import { DEFAULT_HOST_SETTINGS } from "./generalSettingsHost.ts";
import {
  __resetGlobalSkillsFeedForTests,
  ensureGlobalSkillsLoaded,
  getGlobalSkillsFeedSnapshot,
  notifyGlobalSkillsSettingsChanged,
  rescanGlobalSkillsFeed,
  syncGlobalSkillsSettingsFromHost,
} from "./globalSkillsFeed.ts";
import { useHostSkillsMcpSettings, type HostSkillsMcpState } from "./skillsMcpHost.ts";
import {
  __resetComposerTriggerCachesForTests,
  useComposerTriggerSources,
  type ComposerTriggerSourcesResult,
} from "./composer/useComposerTriggerSources.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

class ReconnectableTransport implements Transport {
  state: ConnectionState;
  private readonly stateCbs = new Set<(s: ConnectionState) => void>();
  private readonly frameCbs = new Set<(f: HostFrame) => void>();
  readonly sent: ClientFrame[] = [];
  private readonly onCommand: (frame: ClientFrame, emit: (f: HostFrame) => void) => void;
  constructor(
    initial: ConnectionState,
    onCommand: (frame: ClientFrame, emit: (f: HostFrame) => void) => void,
  ) {
    this.state = initial;
    this.onCommand = onCommand;
  }
  send(frame: ClientFrame): void {
    this.sent.push(frame);
    this.onCommand(frame, (reply) => this.emit(reply));
  }
  onState(cb: (s: ConnectionState) => void): () => void {
    this.stateCbs.add(cb);
    return () => this.stateCbs.delete(cb);
  }
  onFrame(cb: (f: HostFrame) => void): () => void {
    this.frameCbs.add(cb);
    return () => this.frameCbs.delete(cb);
  }
  close(): void { this.setState("closed"); }
  setState(next: ConnectionState): void {
    this.state = next;
    for (const cb of [...this.stateCbs]) cb(next);
  }
  emit(frame: HostFrame): void {
    for (const cb of [...this.frameCbs]) cb(frame);
  }
}

async function flush(ms = 25): Promise<void> {
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, ms));
  });
}

const makeSkill = (name: string, patch: Partial<GlobalSkillEntry> = {}): GlobalSkillEntry => ({
  name,
  path: `/demo/.goat/skills/${name.replace(/^goat:/, "")}`,
  scope: "goat",
  enabled: true,
  displayName: name,
  ...patch,
});

const skillsResult = (reqId: string, skills: GlobalSkillEntry[], globalSkillsDir = "/demo/.goat/skills"): HostFrame => ({
  type: "command_result",
  reqId,
  ok: true,
  value: { globalSkills: { globalSkillsDir, skills } },
});

const makeClient = (transport: Transport) => new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });

const SKILL_TRIGGER_OPTS = {
  trigger: { kind: "skill" as const, query: "", rangeStart: 0, rangeEnd: 1 },
  cwd: "/repo",
  threadId: "t-1",
  sideChatAvailable: false,
  canFork: false,
};

async function mountHarness(client: HostClient, Harness: () => null): Promise<() => Promise<void>> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(
      createElement(HostProvider, {
        value: { client, now: () => new Date("2026-12-01T09:00:00.000Z"), desktop: false, build: null },
        children: createElement(Harness),
      }),
    );
  });
  await flush();
  return async () => {
    await act(async () => root.unmount());
    client.close();
  };
}

afterEach(() => {
  __resetGlobalSkillsFeedForTests();
  __resetComposerTriggerCachesForTests();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("globalSkillsFeed — shared reactive store across Settings and Composer (Web-S1)", () => {
  it("propagates Settings rescan, disable/re-enable toggles (global & built-in), and removal immediately to subscribed composers", async () => {
    let hostSkills: GlobalSkillEntry[] = [
      makeSkill("goat:review-pr", { displayName: "Review PR", description: "Review pull request diffs" }),
      makeSkill("goat:deploy-app", { displayName: "Deploy App", description: "Deploy release artifact" }),
    ];
    let hostSettings: HostSettings = { ...DEFAULT_HOST_SETTINGS };
    const effectiveSkills = () => {
      const disabled = new Set(hostSettings.disabledGlobalSkills);
      return hostSkills.map((s) => ({ ...s, enabled: !disabled.has(s.name) }));
    };

    const transport = new ReconnectableTransport("open", (frame, emit) => {
      if (frame.type === "subscribe_settings") {
        emit({ type: "settings", subId: frame.subId, settings: hostSettings });
      } else if (frame.type === "rescan_global_skills") {
        emit(skillsResult(frame.reqId, effectiveSkills()));
      } else if (frame.type === "remove_global_skill") {
        hostSkills = hostSkills.filter((s) => s.name !== frame.name);
        emit(skillsResult(frame.reqId, effectiveSkills()));
      } else if (frame.type === "update_settings") {
        if (frame.disabledGlobalSkills !== undefined) {
          hostSettings = { ...hostSettings, disabledGlobalSkills: [...frame.disabledGlobalSkills] };
        }
        if (frame.disabledBuiltInSkills !== undefined) {
          hostSettings = { ...hostSettings, disabledBuiltInSkills: [...frame.disabledBuiltInSkills] };
        }
        // Intentionally do not echo settings frame to prove optimistic shared-feed propagation.
        emit({ type: "command_result", reqId: frame.reqId, ok: true, value: {} });
      }
    });

    let settingsApi!: HostSkillsMcpState;
    let composerResult!: ComposerTriggerSourcesResult;
    const unmount = await mountHarness(makeClient(transport), () => {
      settingsApi = useHostSkillsMcpSettings();
      composerResult = useComposerTriggerSources(SKILL_TRIGGER_OPTS);
      return null;
    });

    try {
      const skillNames = () => composerResult.items.filter((item) => item.kind === "skill").map((item) => item.name);
      expect(skillNames()).toEqual(["goat:deploy-app", "goat:review-pr", "goat-discipline", "goat-docs"]);

      hostSkills = [...hostSkills, makeSkill("goat:gdrive-sync", { displayName: "Google Drive Sync", description: "구글 드라이브 동기화" })];
      await act(async () => expect((await settingsApi.rescanGlobalSkills()).ok).toBe(true));
      expect(skillNames()).toContain("goat:gdrive-sync");

      await act(async () =>
        expect((await settingsApi.saveSettings("disabledGlobalSkills", { disabledGlobalSkills: ["goat:review-pr"] })).ok).toBe(true),
      );
      expect(skillNames()).not.toContain("goat:review-pr");

      await act(async () =>
        expect((await settingsApi.saveSettings("disabledGlobalSkills", { disabledGlobalSkills: [] })).ok).toBe(true),
      );
      expect(skillNames()).toContain("goat:review-pr");

      await act(async () =>
        expect((await settingsApi.saveSettings("disabledBuiltInSkills", { disabledBuiltInSkills: ["goat-docs"] })).ok).toBe(true),
      );
      expect(skillNames()).not.toContain("goat-docs");
      expect(skillNames()).toContain("goat-discipline");

      await act(async () => expect((await settingsApi.removeGlobalSkill("goat:deploy-app")).ok).toBe(true));
      expect(skillNames()).not.toContain("goat:deploy-app");
    } finally {
      await unmount();
    }
  });

  it("invalidates cache on disconnect and automatically refreshes subscribed composers on HostClient reconnect", async () => {
    let phase = 1;
    let rescanCalls = 0;
    const transport = new ReconnectableTransport("open", (frame, emit) => {
      if (frame.type === "subscribe_settings") {
        emit({ type: "settings", subId: frame.subId, settings: { ...DEFAULT_HOST_SETTINGS } });
      } else if (frame.type === "rescan_global_skills") {
        rescanCalls += 1;
        const skill =
          phase === 1
            ? makeSkill("goat:before-reconnect", { path: "/skills/before", displayName: "Before Reconnect" })
            : makeSkill("goat:after-reconnect", { path: "/skills/after", displayName: "After Reconnect" });
        emit(skillsResult(frame.reqId, [skill], "/skills"));
      }
    });

    const client = makeClient(transport);
    let composerResult!: ComposerTriggerSourcesResult;
    const unmount = await mountHarness(client, () => {
      composerResult = useComposerTriggerSources(SKILL_TRIGGER_OPTS);
      return null;
    });

    try {
      const hasSkill = (name: string) => composerResult.items.some((i) => i.kind === "skill" && i.name === name);
      expect(hasSkill("goat:before-reconnect")).toBe(true);
      expect(getGlobalSkillsFeedSnapshot(client).fetchedAt).not.toBeNull();
      const callsBeforeReconnect = rescanCalls;

      phase = 2;
      act(() => transport.setState("closed"));
      await flush();
      expect(getGlobalSkillsFeedSnapshot(client).fetchedAt).toBeNull();

      act(() => transport.setState("open"));
      await flush();
      expect(rescanCalls).toBeGreaterThan(callsBeforeReconnect);
      expect(hasSkill("goat:after-reconnect")).toBe(true);
      expect(hasSkill("goat:before-reconnect")).toBe(false);
    } finally {
      await unmount();
    }
  });

  it("never caches failed rescans and works end-to-end with FakeHost", async () => {
    const fake = new FakeHost({
      ...demoWorld(),
      globalSkillsDir: "/demo/.goat/skills",
      globalSkills: [makeSkill("goat:alpha", { displayName: "Alpha Skill" })],
    });
    const client = makeClient(fake);
    try {
      const earlyFail = await rescanGlobalSkillsFeed(client, { force: true });
      if (!earlyFail.ok) expect(getGlobalSkillsFeedSnapshot(client).fetchedAt).toBeNull();
      await flush();

      const res = await rescanGlobalSkillsFeed(client, { force: true });
      expect(res.ok).toBe(true);
      expect(getGlobalSkillsFeedSnapshot(client).skills.map((s) => s.name)).toEqual(["goat:alpha"]);
      expect(ensureGlobalSkillsLoaded(client, { maxAgeMs: 60_000 })).toBeNull();
    } finally {
      client.close();
      fake.close();
    }
  });

  it("P1-1: prevents a stale in-flight rescan() from overwriting a concurrent notifySettingsChanged() toggle", async () => {
    const deferredResolvers: Array<() => void> = [];
    const baseSkill = makeSkill("goat:review-pr", { path: "/skills/review-pr", displayName: "Review PR" });
    const transport = new ReconnectableTransport("open", (frame, emit) => {
      if (frame.type === "rescan_global_skills") {
        deferredResolvers.push(() => emit(skillsResult(frame.reqId, [{ ...baseSkill, enabled: true }], "/skills")));
      }
    });
    const client = makeClient(transport);

    try {
      const seedPromise = rescanGlobalSkillsFeed(client, { force: true });
      deferredResolvers.shift()?.();
      await seedPromise;
      expect(getGlobalSkillsFeedSnapshot(client).skills[0]?.enabled).toBe(true);

      const staleRescanPromise = rescanGlobalSkillsFeed(client, { force: true });
      expect(getGlobalSkillsFeedSnapshot(client).loading).toBe(true);

      notifyGlobalSkillsSettingsChanged(client, { disabledGlobalSkills: ["goat:review-pr"] });
      const midSnap = getGlobalSkillsFeedSnapshot(client);
      expect(midSnap).toMatchObject({ loading: false, fetchedAt: null, disabledGlobalSkillsPatch: ["goat:review-pr"] });
      expect(midSnap.skills[0]?.enabled).toBe(false);

      deferredResolvers.shift()?.();
      await staleRescanPromise;
      const afterStaleSnap = getGlobalSkillsFeedSnapshot(client);
      expect(afterStaleSnap.fetchedAt).toBeNull();
      expect(afterStaleSnap.skills[0]?.enabled).toBe(false);

      const postToggleRescan = rescanGlobalSkillsFeed(client, { force: true });
      deferredResolvers.shift()?.();
      await postToggleRescan;
      expect(getGlobalSkillsFeedSnapshot(client).skills[0]?.enabled).toBe(false);
    } finally {
      client.close();
    }
  });

  it("P1-2: ignores cached HostClient.watchSettings() replay of the same settings reference so an active optimistic patch is never clobbered", async () => {
    const initialSettings: HostSettings = { ...DEFAULT_HOST_SETTINGS, disabledGlobalSkills: [], disabledBuiltInSkills: [] };
    const transport = new ReconnectableTransport("open", (frame, emit) => {
      if (frame.type === "rescan_global_skills") {
        emit(skillsResult(frame.reqId, [makeSkill("goat:review-pr", { path: "/skills/review-pr", displayName: "Review PR" })], "/skills"));
      }
    });
    const client = makeClient(transport);

    try {
      await rescanGlobalSkillsFeed(client, { force: true });
      syncGlobalSkillsSettingsFromHost(client, initialSettings);

      notifyGlobalSkillsSettingsChanged(client, {
        disabledGlobalSkills: ["goat:review-pr"],
        disabledBuiltInSkills: ["goat-docs"],
      });
      const expectPatched = () => {
        const snap = getGlobalSkillsFeedSnapshot(client);
        expect(snap.disabledGlobalSkillsPatch).toEqual(["goat:review-pr"]);
        expect(snap.disabledBuiltInSkillsPatch).toEqual(["goat-docs"]);
        expect(snap.skills[0]?.enabled).toBe(false);
      };
      expectPatched();

      syncGlobalSkillsSettingsFromHost(client, initialSettings);
      expectPatched();

      syncGlobalSkillsSettingsFromHost(client, { ...initialSettings, disabledGlobalSkills: [], disabledBuiltInSkills: [] });
      const snap = getGlobalSkillsFeedSnapshot(client);
      expect(snap.disabledGlobalSkillsPatch).toBeNull();
      expect(snap.disabledBuiltInSkillsPatch).toBeNull();
      expect(snap.skills[0]?.enabled).toBe(true);
    } finally {
      client.close();
    }
  });

  it("P2-4: deduplicates reconnect rescan_global_skills RPC when SkillsMcpSettings is mounted", async () => {
    let rescanCalls = 0;
    const transport = new ReconnectableTransport("open", (frame, emit) => {
      if (frame.type === "subscribe_settings") {
        emit({ type: "settings", subId: frame.subId, settings: { ...DEFAULT_HOST_SETTINGS } });
      } else if (frame.type === "rescan_global_skills") {
        rescanCalls += 1;
        emit(skillsResult(frame.reqId, [], "/skills"));
      }
    });
    const unmount = await mountHarness(makeClient(transport), () => {
      useHostSkillsMcpSettings();
      return null;
    });

    try {
      expect(rescanCalls).toBe(1);
      act(() => transport.setState("closed"));
      await flush();
      act(() => transport.setState("open"));
      await flush();
      expect(rescanCalls).toBe(2);
    } finally {
      await unmount();
    }
  });
});
