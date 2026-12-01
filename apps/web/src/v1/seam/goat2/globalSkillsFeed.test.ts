// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { GlobalSkillEntry, HostSettings } from "@goat2/contracts-rs";
import { HostClient } from "../../../host/client.ts";
import { demoWorld } from "../../../host/demoWorld.ts";
import { FakeHost } from "../../../host/fakeHost.ts";
import { HostProvider } from "../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../../host/transport.ts";
import type { ClientFrame, HostFrame } from "../../../host/wire.ts";
import { DEFAULT_HOST_SETTINGS } from "./generalSettingsHost.ts";
import {
  __resetGlobalSkillsFeedForTests,
  ensureGlobalSkillsLoaded,
  getGlobalSkillsFeedSnapshot,
  rescanGlobalSkillsFeed,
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
    return () => {
      this.stateCbs.delete(cb);
    };
  }

  onFrame(cb: (f: HostFrame) => void): () => void {
    this.frameCbs.add(cb);
    return () => {
      this.frameCbs.delete(cb);
    };
  }

  close(): void {
    this.setState("closed");
  }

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

afterEach(() => {
  __resetGlobalSkillsFeedForTests();
  __resetComposerTriggerCachesForTests();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("globalSkillsFeed — shared reactive store across Settings and Composer (Web-S1)", () => {
  it("propagates Settings rescan, disable/re-enable toggles (global & built-in), and removal immediately to subscribed composers", async () => {
    const initialSkills: GlobalSkillEntry[] = [
      {
        name: "goat:review-pr",
        path: "/demo/.goat/skills/review-pr",
        scope: "goat",
        enabled: true,
        displayName: "Review PR",
        description: "Review pull request diffs",
      },
      {
        name: "goat:deploy-app",
        path: "/demo/.goat/skills/deploy-app",
        scope: "goat",
        enabled: true,
        displayName: "Deploy App",
        description: "Deploy release artifact",
      },
    ];

    let hostSkills: GlobalSkillEntry[] = [...initialSkills];
    let hostSettings: HostSettings = { ...DEFAULT_HOST_SETTINGS };
    const settingsSubs = new Set<string>();

    const transport = new ReconnectableTransport("open", (frame, emit) => {
      if (frame.type === "subscribe_settings") {
        settingsSubs.add(frame.subId);
        emit({ type: "settings", subId: frame.subId, settings: hostSettings });
        return;
      }
      if (frame.type === "rescan_global_skills") {
        const disabled = new Set(hostSettings.disabledGlobalSkills);
        emit({
          type: "command_result",
          reqId: frame.reqId,
          ok: true,
          value: {
            globalSkills: {
              globalSkillsDir: "/demo/.goat/skills",
              skills: hostSkills.map((s) => ({ ...s, enabled: !disabled.has(s.name) })),
            },
          },
        });
        return;
      }
      if (frame.type === "remove_global_skill") {
        hostSkills = hostSkills.filter((s) => s.name !== frame.name);
        const disabled = new Set(hostSettings.disabledGlobalSkills);
        emit({
          type: "command_result",
          reqId: frame.reqId,
          ok: true,
          value: {
            globalSkills: {
              globalSkillsDir: "/demo/.goat/skills",
              skills: hostSkills.map((s) => ({ ...s, enabled: !disabled.has(s.name) })),
            },
          },
        });
        return;
      }
      if (frame.type === "update_settings") {
        if (frame.disabledGlobalSkills !== undefined) {
          hostSettings = {
            ...hostSettings,
            disabledGlobalSkills: [...frame.disabledGlobalSkills],
          };
        }
        if (frame.disabledBuiltInSkills !== undefined) {
          hostSettings = {
            ...hostSettings,
            disabledBuiltInSkills: [...frame.disabledBuiltInSkills],
          };
        }
        // Intentionally do NOT re-broadcast settings frame first on one test path to prove
        // optimistic shared-feed propagation works synchronously even before host echoes settings.
        emit({ type: "command_result", reqId: frame.reqId, ok: true, value: {} });
        return;
      }
    });

    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    let settingsApi!: HostSkillsMcpState;
    let composerResult!: ComposerTriggerSourcesResult;

    function SharedHarness() {
      settingsApi = useHostSkillsMcpSettings();
      composerResult = useComposerTriggerSources({
        trigger: { kind: "skill", query: "", rangeStart: 0, rangeEnd: 1 },
        cwd: "/repo",
        threadId: "t-1",
        sideChatAvailable: false,
        canFork: false,
      });
      return null;
    }

    try {
      await act(async () => {
        root.render(
          createElement(
            HostProvider,
            {
              value: {
                client,
                now: () => new Date("2026-12-01T09:00:00.000Z"),
                desktop: false,
                build: null,
              },
              children: createElement(SharedHarness),
            },
          ),
        );
      });
      await flush();

      const skillNames = () =>
        composerResult.items
          .filter((item) => item.kind === "skill")
          .map((item) => item.name);

      expect(skillNames()).toEqual([
        "goat:deploy-app",
        "goat:review-pr",
        "goat-discipline",
        "goat-docs",
      ]);

      // 1. Add a new skill on disk and trigger Settings rescanGlobalSkills() -> composer updates immediately!
      hostSkills = [
        ...hostSkills,
        {
          name: "goat:gdrive-sync",
          path: "/demo/.goat/skills/gdrive-sync",
          scope: "goat",
          enabled: true,
          displayName: "Google Drive Sync",
          description: "구글 드라이브 동기화",
        },
      ];
      await act(async () => {
        const res = await settingsApi.rescanGlobalSkills();
        expect(res.ok).toBe(true);
      });
      expect(skillNames()).toContain("goat:gdrive-sync");

      // 2. Disable a global skill via Settings -> immediately disappears from composer!
      await act(async () => {
        const res = await settingsApi.saveSettings("disabledGlobalSkills", {
          disabledGlobalSkills: ["goat:review-pr"],
        });
        expect(res.ok).toBe(true);
      });
      expect(skillNames()).not.toContain("goat:review-pr");

      // 3. Re-enable that same global skill via Settings -> immediately reappears in composer (enabled flag updated)!
      await act(async () => {
        const res = await settingsApi.saveSettings("disabledGlobalSkills", {
          disabledGlobalSkills: [],
        });
        expect(res.ok).toBe(true);
      });
      expect(skillNames()).toContain("goat:review-pr");

      // 4. Disable built-in `goat-docs` via Settings -> immediately disappears from composer!
      await act(async () => {
        const res = await settingsApi.saveSettings("disabledBuiltInSkills", {
          disabledBuiltInSkills: ["goat-docs"],
        });
        expect(res.ok).toBe(true);
      });
      expect(skillNames()).not.toContain("goat-docs");
      expect(skillNames()).toContain("goat-discipline");

      // 5. Remove a global skill via Settings -> immediately disappears from composer!
      await act(async () => {
        const res = await settingsApi.removeGlobalSkill("goat:deploy-app");
        expect(res.ok).toBe(true);
      });
      expect(skillNames()).not.toContain("goat:deploy-app");
    } finally {
      await act(async () => {
        root.unmount();
      });
      client.close();
    }
  });

  it("invalidates cache on disconnect and automatically refreshes subscribed composers on HostClient reconnect", async () => {
    let phase = 1;
    let rescanCalls = 0;

    const transport = new ReconnectableTransport("open", (frame, emit) => {
      if (frame.type === "subscribe_settings") {
        emit({ type: "settings", subId: frame.subId, settings: { ...DEFAULT_HOST_SETTINGS } });
        return;
      }
      if (frame.type === "rescan_global_skills") {
        rescanCalls += 1;
        const skills: GlobalSkillEntry[] =
          phase === 1
            ? [
                {
                  name: "goat:before-reconnect",
                  path: "/skills/before",
                  scope: "goat",
                  enabled: true,
                  displayName: "Before Reconnect",
                },
              ]
            : [
                {
                  name: "goat:after-reconnect",
                  path: "/skills/after",
                  scope: "goat",
                  enabled: true,
                  displayName: "After Reconnect",
                },
              ];
        emit({
          type: "command_result",
          reqId: frame.reqId,
          ok: true,
          value: { globalSkills: { globalSkillsDir: "/skills", skills } },
        });
      }
    });

    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    let composerResult!: ComposerTriggerSourcesResult;

    function ComposerOnlyHarness() {
      composerResult = useComposerTriggerSources({
        trigger: { kind: "skill", query: "", rangeStart: 0, rangeEnd: 1 },
        cwd: "/repo",
        threadId: "t-1",
        sideChatAvailable: false,
        canFork: false,
      });
      return null;
    }

    try {
      await act(async () => {
        root.render(
          createElement(
            HostProvider,
            {
              value: {
                client,
                now: () => new Date("2026-12-01T09:00:00.000Z"),
                desktop: false,
                build: null,
              },
              children: createElement(ComposerOnlyHarness),
            },
          ),
        );
      });
      await flush();

      expect(composerResult.items.some((i) => i.kind === "skill" && i.name === "goat:before-reconnect")).toBe(true);
      expect(getGlobalSkillsFeedSnapshot(client).fetchedAt).not.toBeNull();
      const callsBeforeReconnect = rescanCalls;

      // Drop connection -> cache timestamp invalidated
      phase = 2;
      act(() => transport.setState("closed"));
      await flush();
      expect(getGlobalSkillsFeedSnapshot(client).fetchedAt).toBeNull();

      // Reconnect -> automatically rescans and pushes fresh skills to subscribed composer!
      act(() => transport.setState("open"));
      await flush();

      expect(rescanCalls).toBeGreaterThan(callsBeforeReconnect);
      expect(composerResult.items.some((i) => i.kind === "skill" && i.name === "goat:after-reconnect")).toBe(true);
      expect(composerResult.items.some((i) => i.kind === "skill" && i.name === "goat:before-reconnect")).toBe(false);
    } finally {
      await act(async () => {
        root.unmount();
      });
      client.close();
    }
  });

  it("never caches failed rescans and works end-to-end with FakeHost", async () => {
    const fake = new FakeHost({
      ...demoWorld(),
      globalSkillsDir: "/demo/.goat/skills",
      globalSkills: [
        {
          name: "goat:alpha",
          path: "/demo/.goat/skills/alpha",
          scope: "goat",
          enabled: true,
          displayName: "Alpha Skill",
        },
      ],
    });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    try {
      // Before FakeHost finishes connecting, rescan fails and MUST NOT poison cache (fetchedAt stays null).
      const earlyFail = await rescanGlobalSkillsFeed(client, { force: true });
      if (!earlyFail.ok) {
        expect(getGlobalSkillsFeedSnapshot(client).fetchedAt).toBeNull();
      }
      await flush();

      const res = await rescanGlobalSkillsFeed(client, { force: true });
      expect(res.ok).toBe(true);
      expect(getGlobalSkillsFeedSnapshot(client).skills.map((s) => s.name)).toEqual(["goat:alpha"]);

      // Within TTL, ensureGlobalSkillsLoaded returns null (cached hit)
      expect(ensureGlobalSkillsLoaded(client, { maxAgeMs: 60_000 })).toBeNull();
    } finally {
      client.close();
      fake.close();
    }
  });
});
