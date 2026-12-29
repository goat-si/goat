// @vitest-environment jsdom
import { act, createElement, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  ClientFrame,
  FleetSnapshot,
  GlobalSkillEntry,
  HostFrame,
  HostSettingsReadIssue,
  MachineRef,
  McpServerConfig,
} from "@goat2/contracts-rs";
import { registerSignInReconciler } from "./auth/signInReconcile.ts";
import { HostClient } from "./host/client.ts";
import { demoWorld } from "./host/demoWorld.ts";
import { FakeHost } from "./host/fakeHost.ts";
import { HostProvider } from "./host/HostProvider.tsx";
import { memoryStorage } from "./host/outbox.ts";
import type { ConnectionState, Transport } from "./host/transport.ts";
import { SETTINGS_INTEGRATIONS_PATH } from "./settings/SettingsMode.tsx";
import { SETTINGS_GROUPS, settingsSection } from "./settings/SettingsNav.tsx";
import { DEFAULT_HOST_SETTINGS } from "./settings/scopedHostSettings.ts";
import { SettingsScopeProvider } from "./settings/settingsScope.tsx";
import { setWebLocaleForTest } from "./i18n/index.ts";
import { setGoat2Location } from "./npm-shims/tanstack-react-router";
import { V1I18n } from "./i18n.tsx";
import { useHostSkillsMcpSettings, type HostSkillsMcpState } from "./skillsMcpHost.ts";
import { SkillsMcpSettingsScreen } from "./SkillsMcpSettingsScreen.tsx";
import {
  GOAT_MCP_SERVER_SUPPORT,
  RESERVED_MCP_SERVER_NAME_ERROR,
  SECRET_REDACTED,
  draftFor,
  inputFromDraft,
  isValidMcpServerUrl,
  supportedProviders,
  supportedSdkBadges,
  toggleConfigToInput,
  validateMcpServerName,
} from "./skillsMcpLogic.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function flushMicrotasks(): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, 20));
}

function setNativeValue(el: HTMLInputElement | HTMLTextAreaElement, value: string): void {
  const proto =
    el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
  const setter = Object.getOwnPropertyDescriptor(proto, "value")?.set;
  setter?.call(el, value);
  el.dispatchEvent(new Event("input", { bubbles: true }));
  el.dispatchEvent(new Event("change", { bubbles: true }));
}

describe("skillsMcpLogic", () => {
  it("rejects reserved 'goat' name case-insensitively and enforces v1 name/URL rules", () => {
    for (const name of ["goat", "GOAT", "GoAt"]) {
      expect(validateMcpServerName(name)).toBe(RESERVED_MCP_SERVER_NAME_ERROR);
      const res = inputFromDraft(
        {
          name,
          transport: "stdio",
          command: "npx",
          args: "",
          url: "",
          entries: [],
          enabled: true,
        },
        new Set(),
      );
      expect(res).toEqual({ error: RESERVED_MCP_SERVER_NAME_ERROR });
    }
    expect(validateMcpServerName("linear")).toBeNull();
    expect(validateMcpServerName("goat-docs")).toBeNull();
    expect(validateMcpServerName("-bad")).not.toBeNull();
    expect(validateMcpServerName("BadName")).not.toBeNull();

    expect(isValidMcpServerUrl("https://mcp.linear.app/sse")).toBe(true);
    expect(isValidMcpServerUrl("http://localhost:8080/mcp")).toBe(true);
    expect(isValidMcpServerUrl("http://127.0.0.1:3000/sse")).toBe(true);
    expect(isValidMcpServerUrl("http://[::1]:3000/sse")).toBe(true);
    expect(isValidMcpServerUrl("http://example.com/sse")).toBe(false);
    expect(isValidMcpServerUrl("https://user:pass@mcp.example.com/sse")).toBe(false);
    expect(isValidMcpServerUrl("https://mcp.example.com/sse?token=1")).toBe(false);
    expect(isValidMcpServerUrl("https://mcp.example.com/sse#frag")).toBe(false);
    expect(isValidMcpServerUrl(" https://mcp.example.com/sse")).toBe(false);
    expect(isValidMcpServerUrl("https://mcp.example.com/sse\n")).toBe(false);

    // Rejects control chars / surrounding whitespace in stdio command and >128-char EnvKey
    expect(
      "error" in
        inputFromDraft(
          {
            name: "cmd-test",
            transport: "stdio",
            command: " npx",
            args: "",
            url: "",
            entries: [],
            enabled: true,
          },
          new Set(),
        ),
    ).toBe(true);
    expect(
      "error" in
        inputFromDraft(
          {
            name: "key-test",
            transport: "stdio",
            command: "npx",
            args: "",
            url: "",
            entries: [{ id: "1", key: "A".repeat(129), value: "v", existing: false }],
            enabled: true,
          },
          new Set(),
        ),
    ).toBe(true);
  });

  it("rejects case variants of an HTTP header while preserving case-sensitive stdio keys", () => {
    const draft = {
      ...draftFor("header-test"),
      command: "mcp-server",
      url: "https://mcp.example.test/",
      entries: [
        { id: "1", key: "X-Probe", value: "fixture-one", existing: false },
        { id: "2", key: "x-probe", value: "fixture-two", existing: false },
      ],
    };
    expect(inputFromDraft({ ...draft, transport: "http" }, new Set(), undefined, "en"))
      .toEqual({ error: "Each key must be unique." });
    expect(inputFromDraft({
      ...draft,
      transport: "stdio",
      entries: draft.entries.map((entry) => ({ ...entry, key: entry.key.replace("-", "_") })),
    }, new Set())).toMatchObject({
      server: { transport: "stdio", env: { X_Probe: { kind: "value" }, x_probe: { kind: "value" } } },
    });
  });

  it("preserves existing secret sentinel as { kind: 'keep' } and rejects sentinel for brand-new keys", () => {
    const draft = draftFor("linear", {
      transport: "http",
      enabled: true,
      url: "https://mcp.linear.app/sse",
      headers: {
        Authorization: { hasValue: true, source: "stored" },
      },
    });
    expect(draft.entries).toEqual([
      { id: "Authorization", key: "Authorization", value: SECRET_REDACTED, existing: true },
    ]);

    const parsed = inputFromDraft(draft, new Set(["linear"]), "linear");
    expect(parsed).toEqual({
      name: "linear",
      server: {
        transport: "http",
        enabled: true,
        url: "https://mcp.linear.app/sse",
        headers: {
          Authorization: { kind: "keep" },
        },
      },
    });

    const newKeyWithSentinel = inputFromDraft(
      {
        ...draft,
        entries: [
          ...draft.entries,
          { id: "new-1", key: "X-Api-Key", value: SECRET_REDACTED, existing: false },
        ],
      },
      new Set(["linear"]),
      "linear",
    );
    expect("error" in newKeyWithSentinel).toBe(true);

    const toggled = toggleConfigToInput(
      {
        transport: "stdio",
        enabled: true,
        command: "npx",
        args: ["-y", "server"],
        env: { API_KEY: { hasValue: true, source: "stored" } },
      },
      false,
    );
    expect(toggled).toEqual({
      transport: "stdio",
      enabled: false,
      command: "npx",
      args: ["-y", "server"],
      env: { API_KEY: { kind: "keep" } },
    });
  });

  it("reports SDK compatibility badges for stdio vs http including opencode, muse, pi, omo, and mhc with localization", () => {
    expect(GOAT_MCP_SERVER_SUPPORT.opencode).toEqual(["stdio", "http"]);
    expect(GOAT_MCP_SERVER_SUPPORT.muse).toEqual(["stdio", "http"]);
    expect(GOAT_MCP_SERVER_SUPPORT.pi).toEqual(["stdio", "http"]);
    expect(GOAT_MCP_SERVER_SUPPORT.omo).toEqual(["stdio", "http"]);

    const stdioEn = supportedSdkBadges("stdio", "en");
    expect(stdioEn.map((b) => b.id)).toEqual([
      "codex",
      "claudeAgent",
      "opencode",
      "muse",
      "pi",
      "omo",
      "mhc",
      "acp",
    ]);
    expect(stdioEn.map((b) => b.label)).toEqual([
      "Codex",
      "Agent SDK",
      "OpenCode",
      "Muse",
      "Pi",
      "OMO",
      "mhc",
      "ACP agents",
    ]);

    const httpEn = supportedSdkBadges("http", "en");
    expect(httpEn.map((b) => b.id)).toEqual([
      "codex",
      "claudeAgent",
      "opencode",
      "muse",
      "pi",
      "omo",
      "mhc",
    ]);
    expect(httpEn.map((b) => b.label)).toEqual([
      "Codex",
      "Agent SDK",
      "OpenCode",
      "Muse",
      "Pi",
      "OMO",
      "mhc",
    ]);

    expect(supportedProviders("stdio", "ko")).toBe(
      "Codex, Agent SDK, OpenCode, Muse, Pi, OMO, mhc, ACP 에이전트",
    );
    expect(supportedProviders("http", "ko")).toBe(
      "Codex, Agent SDK, OpenCode, Muse, Pi, OMO, mhc",
    );

    expect(validateMcpServerName("goat", "ko")).toBe(
      "'goat' 이름은 GOAT 기본 MCP 서버에 예약돼 있어요.",
    );
  });

  it("marks Settings › Skills & MCP as live in SettingsNav", () => {
    expect(SETTINGS_INTEGRATIONS_PATH).toBe("/settings/integrations");
    const entry = settingsSection(SETTINGS_INTEGRATIONS_PATH);
    expect(entry).not.toBeNull();
    expect(entry?.path).toBe("/settings/skills-mcp");
    expect(entry?.label).toBe("Skills & MCP");
    expect(entry?.live).toBe(true);
    expect(
      SETTINGS_GROUPS.flatMap((g) => g.sections).some(
        (s) => s.path === entry?.path && s.live,
      ),
    ).toBe(true);
  });
});

describe("SkillsMcpSettingsScreen", () => {
  let container: HTMLDivElement;

  beforeEach(() => {
    setWebLocaleForTest("en");
    setGoat2Location({ pathname: SETTINGS_INTEGRATIONS_PATH, hash: "", search: {}, state: {} });
    container = document.createElement("div");
    document.body.appendChild(container);
  });

  afterEach(() => {
    setWebLocaleForTest(null);
    container.remove();
    vi.restoreAllMocks();
  });

  it("renders unavailable notice when disconnected (no HostClient)", async () => {
    const root = createRoot(container);
    await act(async () => {
      root.render(createElement(V1I18n, null, createElement(SkillsMcpSettingsScreen)));
      await flushMicrotasks();
    });
    expect(container.textContent).toContain("Connect to the GOAT host to manage Skills & MCP settings.");
    expect(container.querySelectorAll("[data-mcp-injection-notice]")).toHaveLength(0);
    expect(container.textContent).not.toContain("Slice 2");
    await act(async () => {
      root.unmount();
    });
  });

  it("hides the injection unavailable notice when the connected host advertises externalMcpInjectionEnabled", async () => {
    const fake = new FakeHost(demoWorld());
    const transport: Transport = {
      get state() {
        return fake.state;
      },
      send: (frame) => fake.send(frame),
      onState: (cb) => fake.onState(cb),
      onFrame: (cb) =>
        fake.onFrame((frame) => {
          cb(frame.type === "settings" ? { ...frame, externalMcpInjectionEnabled: true } : frame);
        }),
      close: () => fake.close(),
    };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
    const root = createRoot(container);
    try {
      await act(async () => {
        root.render(
          createElement(
            HostProvider,
            {
              value: {
                client,
                now: () => new Date("2026-11-30T09:00:00.000Z"),
                desktop: false,
                build: null,
              },
              children: createElement(V1I18n, null, createElement(SkillsMcpSettingsScreen)),
            },
          ),
        );
        await flushMicrotasks();
      });
      expect(container.querySelectorAll("[data-mcp-injection-notice]")).toHaveLength(0);
      expect(container.textContent).not.toContain("Slice 2");
      expect(container.textContent).not.toContain("Engine injection unavailable");
    } finally {
      await act(async () => {
        root.unmount();
      });
      client.close();
      fake.close();
    }
  });

  // #5720: a host whose settings file was not read as written says so (settingsReadIssue on the settings frame). The
  // screen names the MCP entries it could not read beside the servers it could, or says the whole file is unread,
  // and never claims "No external MCP servers configured" for a file it could not read.
  it("#5720 shows what of the settings file the host could not read instead of an empty server list", async () => {
    const cases: ReadonlyArray<{
      readonly issue: HostSettingsReadIssue;
      readonly servers: Record<string, McpServerConfig>;
      readonly expected: readonly string[];
    }> = [
      {
        issue: { kind: "mcp_servers", mcpServers: ["bad"] },
        servers: { good: { transport: "stdio", enabled: true, command: "npx", args: [], env: {} } },
        expected: ["good", "bad"],
      },
      { issue: { kind: "unreadable" }, servers: {}, expected: ["settings.json"] },
      { issue: { kind: "newer" }, servers: {}, expected: ["newer version of GOAT"] },
    ];
    for (const { issue, servers, expected } of cases) {
      const fake = new FakeHost(demoWorld());
      const transport: Transport = {
        get state() {
          return fake.state;
        },
        send: (frame) => fake.send(frame),
        onState: (cb) => fake.onState(cb),
        onFrame: (cb) =>
          fake.onFrame((frame) => {
            cb(
              frame.type === "settings"
                ? {
                    ...frame,
                    externalMcpInjectionEnabled: true,
                    settings: { ...frame.settings, mcpServers: servers },
                    settingsReadIssue: issue,
                  }
                : frame,
            );
          }),
        close: () => fake.close(),
      };
      const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
      const root = createRoot(container);
      try {
        await act(async () => {
          root.render(
            createElement(HostProvider, {
              value: { client, now: () => new Date("2026-11-30T09:00:00.000Z"), desktop: false, build: null },
              children: createElement(V1I18n, null, createElement(SkillsMcpSettingsScreen)),
            }),
          );
          await flushMicrotasks();
        });
        const notice = container.querySelector<HTMLElement>("[data-mcp-settings-read-issue]");
        expect(notice, JSON.stringify(issue)).not.toBeNull();
        for (const text of expected) expect(container.textContent).toContain(text);
        expect(container.textContent).not.toContain("No external MCP servers configured");
        const add = [...container.querySelectorAll<HTMLButtonElement>("button")].find(
          (button) => button.textContent === "Add server",
        );
        expect(add?.disabled, JSON.stringify(issue)).toBe(true);
        // The host refuses every change while it has not read the file whole, so no server write is offered either.
        for (const label of Object.keys(servers).length > 0 ? ["Edit", "Remove"] : []) {
          const button = [...container.querySelectorAll<HTMLButtonElement>("button")].find(
            (candidate) => candidate.textContent === label,
          );
          expect(button?.disabled, label).toBe(true);
        }
        const themeSwitch = container.querySelector<HTMLElement>('[aria-label="Agent theme changes"]');
        expect(themeSwitch?.getAttribute("aria-disabled") ?? String((themeSwitch as HTMLButtonElement | null)?.disabled), "Agent theme changes").toBe("true");
      } finally {
        await act(async () => {
          root.unmount();
        });
        client.close();
        fake.close();
      }
    }
  });

  it("supports AgentTools toggles, MCP server CRUD with reserved 'goat' inline rejection and secret sentinel preservation, and GlobalSkills rescan/toggle/remove", async () => {
    const initialSkills: GlobalSkillEntry[] = [
      {
        name: "goat:code-review",
        path: "/demo/.goat/skills/code-review",
        scope: "goat",
        enabled: true,
        displayName: "Code Review",
        description: "Review diffs carefully.",
      },
    ];
    const fake = new FakeHost({
      ...demoWorld(),
      globalSkillsDir: "/demo/.goat/skills",
      globalSkills: initialSkills,
    });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    const root = createRoot(container);

    try {
      await act(async () => {
        root.render(
          createElement(
            HostProvider,
            {
              value: {
                client,
                now: () => new Date("2026-11-30T09:00:00.000Z"),
                desktop: false,
                build: null,
              },
              children: createElement(V1I18n, null, createElement(SkillsMcpSettingsScreen)),
            },
          ),
        );
        await flushMicrotasks();
      });

      // 1. Honest runtime injection status & honest 0600 secret-store copy (never claims encryption or stale Slice 2 roadmap jargon)
      expect(container.querySelectorAll("[data-mcp-injection-notice]")).toHaveLength(2);
      // The state is text with a dot (DESIGN.md §2.3), never a box, and so is the machine the connectors belong to.
      expect(container.querySelector("[data-mcp-injection-notice] [data-slot=badge], [data-connectors-machine-scope][data-slot=badge]")).toBeNull();
      expect(container.textContent).toContain("Saved on host · Engine injection unavailable");
      expect(container.textContent).toContain(
        "the connected host does not currently enable external MCP server injection into new agent sessions",
      );
      expect(container.textContent).not.toContain("Slice 2");
      expect(container.textContent).toContain("owner-only host secret store");
      expect(container.textContent?.toLowerCase()).not.toContain("encrypted");
      expect(container.textContent).toContain("/demo/.goat/skills");
      expect(container.textContent).toContain("Code Review (goat:code-review)");

      // 2. Toggle AgentTools switch (enableAgentThemeWrites) -> update_settings sent.
      const themeSwitch = container.querySelector<HTMLElement>(
        '[aria-label="Agent theme changes"]',
      );
      expect(themeSwitch).not.toBeNull();
      await act(async () => {
        themeSwitch!.click();
        await flushMicrotasks();
      });
      expect(
        fake.received.some(
          (f) => f.type === "update_settings" && f.enableAgentThemeWrites === true,
        ),
      ).toBe(true);

      // 3. Toggle built-in skill off (goat-docs) -> update_settings includes disabledBuiltInSkills.
      const goatDocsSwitch = container.querySelector<HTMLElement>(
        '[aria-label="Enable GOAT Docs"]',
      );
      expect(goatDocsSwitch).not.toBeNull();
      await act(async () => {
        goatDocsSwitch!.click();
        await flushMicrotasks();
      });
      expect(
        fake.received.some(
          (f) =>
            f.type === "update_settings" &&
            Array.isArray(f.disabledBuiltInSkills) &&
            f.disabledBuiltInSkills.includes("goat-docs"),
        ),
      ).toBe(true);

      // 4. Open Add MCP server dialog and verify reserved "goat" is rejected inline.
      const addButton = Array.from(container.querySelectorAll("button")).find(
        (b) => b.textContent?.trim() === "Add server",
      );
      expect(addButton).toBeDefined();
      await act(async () => {
        addButton!.click();
        await flushMicrotasks();
      });

      const nameInput = document.body.querySelector<HTMLInputElement>("#mcp-name");
      const cmdInput = document.body.querySelector<HTMLInputElement>("#mcp-command");
      expect(nameInput).not.toBeNull();
      expect(cmdInput).not.toBeNull();

      await act(async () => {
        setNativeValue(nameInput!, "goat");
        setNativeValue(cmdInput!, "npx");
        await flushMicrotasks();
      });
      const saveBtn = Array.from(document.body.querySelectorAll("button")).find(
        (b) => b.textContent?.trim() === "Save",
      );
      expect(saveBtn).toBeDefined();
      await act(async () => {
        saveBtn!.click();
        await flushMicrotasks();
      });
      expect(document.body.textContent).toContain(RESERVED_MCP_SERVER_NAME_ERROR);
      expect(fake.received.some((f) => f.type === "upsert_mcp_server")).toBe(false);

      // 5. Save a valid stdio server with a secret env var -> persisted without leaking secret in FakeHost.received.
      const addKeyBtn = Array.from(document.body.querySelectorAll("button")).find(
        (b) => b.textContent?.trim() === "Add key",
      );
      await act(async () => {
        setNativeValue(nameInput!, "filesystem");
        addKeyBtn!.click();
        await flushMicrotasks();
      });
      const keyInput = document.body.querySelector<HTMLInputElement>('[aria-label="Key 1"]');
      const valInput = document.body.querySelector<HTMLInputElement>('[aria-label="Value 1"]');
      await act(async () => {
        setNativeValue(keyInput!, "API_KEY");
        setNativeValue(valInput!, "super-secret-ui-canary");
        saveBtn!.click();
        await flushMicrotasks();
      });
      expect(container.textContent).toContain("filesystem");
      expect(container.textContent).toContain("Agents see it as filesystem_goat");
      expect(container.textContent).toContain("1 env secret stored");
      expect(JSON.stringify(fake.received)).not.toContain("super-secret-ui-canary");
      // SDK compatibility tags and raw command stay collapsed until Details is expanded.
      expect(container.querySelectorAll('[data-mcp-sdk-badges="stdio"] [data-mcp-sdk-badge]')).toHaveLength(0);
      const fsDetailsBtn = container.querySelector<HTMLButtonElement>(
        '[data-mcp-server-details-toggle="filesystem"]',
      );
      expect(fsDetailsBtn?.getAttribute("aria-expanded")).toBe("false");
      await act(async () => {
        fsDetailsBtn!.click();
        await flushMicrotasks();
      });
      expect(fsDetailsBtn?.getAttribute("aria-expanded")).toBe("true");
      const stdioBadges = Array.from(
        container.querySelectorAll('[data-mcp-sdk-badges="stdio"] [data-mcp-sdk-badge]'),
      ).map((el) => el.textContent?.trim());
      expect(stdioBadges).toEqual([
        "Codex",
        "Agent SDK",
          "OpenCode",
        "Muse",
        "Pi",
        "OMO",
        "mhc",
        "ACP agents",
      ]);
      await act(async () => {
        fsDetailsBtn!.click();
        await flushMicrotasks();
      });
      expect(fsDetailsBtn?.getAttribute("aria-expanded")).toBe("false");
      expect(container.querySelectorAll('[data-mcp-sdk-badges="stdio"] [data-mcp-sdk-badge]')).toHaveLength(0);

      // Stdio servers start on demand by default (Perf-R5); turning it off lists the server as eager.
      const lazySwitch = container.querySelector<HTMLElement>('[aria-label="Start on demand — filesystem"]');
      expect(lazySwitch).not.toBeNull();
      expect(lazySwitch!.getAttribute("aria-checked")).toBe("true");
      await act(async () => {
        lazySwitch!.click();
        await flushMicrotasks();
      });
      expect(fake.received.some((f) => f.type === "update_settings" &&
        JSON.stringify(f.mcpEagerServers) === JSON.stringify(["filesystem"]) &&
        JSON.stringify(f.mcpLazyStartServers) === JSON.stringify([]))).toBe(true);

      // 6. Edit server -> key input is disabled with sentinel "••••••", saving preserves existing secret.
      const editBtn = Array.from(container.querySelectorAll("button")).find(
        (b) => b.textContent?.trim() === "Edit",
      );
      await act(async () => {
        editBtn!.click();
        await flushMicrotasks();
      });
      const editKeyInput = document.body.querySelector<HTMLInputElement>('[aria-label="Key 1"]');
      const editValInput = document.body.querySelector<HTMLInputElement>('[aria-label="Value 1"]');
      expect(editKeyInput?.disabled).toBe(true);
      expect(editValInput?.value).toBe(SECRET_REDACTED);
      const editSaveBtn = Array.from(document.body.querySelectorAll("button")).find(
        (b) => b.textContent?.trim() === "Save",
      );
      await act(async () => {
        editSaveBtn!.click();
        await flushMicrotasks();
      });

      // 7. Toggle Global Skill off -> update_settings includes disabledGlobalSkills.
      const skillSwitch = container.querySelector<HTMLElement>(
        '[aria-label="Enable goat:code-review"]',
      );
      expect(skillSwitch).not.toBeNull();
      await act(async () => {
        skillSwitch!.click();
        await flushMicrotasks();
      });
      expect(
        fake.received.some(
          (f) =>
            f.type === "update_settings" &&
            Array.isArray(f.disabledGlobalSkills) &&
            f.disabledGlobalSkills.includes("goat:code-review"),
        ),
      ).toBe(true);

      // 8. Rescan global skills button triggers rescan_global_skills.
      const rescanCountBefore = fake.received.filter(
        (f) => f.type === "rescan_global_skills",
      ).length;
      const rescanBtn = Array.from(container.querySelectorAll("button")).find(
        (b) => b.textContent?.trim() === "Rescan",
      );
      await act(async () => {
        rescanBtn!.click();
        await flushMicrotasks();
      });
      expect(
        fake.received.filter((f) => f.type === "rescan_global_skills").length,
      ).toBeGreaterThan(rescanCountBefore);
    } finally {
      await act(async () => {
        root.unmount();
      });
      client.close();
      fake.close();
    }
  });

  it("renders HTTP vs stdio SDK badges and switches all visible Skills & MCP copy to Korean", async () => {
    const fake = new FakeHost({
      ...demoWorld(),
      globalSkillsDir: "/demo/.goat/skills",
      globalSkills: [],
    });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    const root = createRoot(container);

    try {
      await act(async () => {
        root.render(
          createElement(
            HostProvider,
            {
              value: {
                client,
                now: () => new Date("2026-11-30T09:00:00.000Z"),
                desktop: false,
                build: null,
              },
              children: createElement(V1I18n, null, createElement(SkillsMcpSettingsScreen)),
            },
          ),
        );
        await flushMicrotasks();
      });

      // Add an HTTP server to verify Pi is included alongside opencode/muse/omo while ACP agents remain stdio-only.
      const addButton = Array.from(container.querySelectorAll("button")).find(
        (b) => b.textContent?.trim() === "Add server",
      );
      await act(async () => {
        addButton!.click();
        await flushMicrotasks();
      });

      const httpRadio = Array.from(
        document.body.querySelectorAll<HTMLInputElement>('input[name="mcp-transport"]'),
      )[1];
      await act(async () => {
        httpRadio!.click();
        await flushMicrotasks();
      });

      const nameInput = document.body.querySelector<HTMLInputElement>("#mcp-name");
      const urlInput = document.body.querySelector<HTMLInputElement>("#mcp-url");
      const saveBtn = Array.from(document.body.querySelectorAll("button")).find(
        (b) => b.textContent?.trim() === "Save",
      );
      await act(async () => {
        setNativeValue(nameInput!, "linear");
        setNativeValue(urlInput!, "https://mcp.linear.app/sse");
        saveBtn!.click();
        await flushMicrotasks();
      });

      expect(container.querySelector('[aria-label="Start on demand — linear"]')).toBeNull();
      expect(container.querySelectorAll('[data-mcp-sdk-badges="http"] [data-mcp-sdk-badge]')).toHaveLength(0);
      const linearDetailsBtn = container.querySelector<HTMLButtonElement>(
        '[data-mcp-server-details-toggle="linear"]',
      );
      expect(linearDetailsBtn?.getAttribute("aria-expanded")).toBe("false");
      await act(async () => {
        linearDetailsBtn!.click();
        await flushMicrotasks();
      });
      expect(linearDetailsBtn?.getAttribute("aria-expanded")).toBe("true");
      const httpBadges = Array.from(
        container.querySelectorAll('[data-mcp-sdk-badges="http"] [data-mcp-sdk-badge]'),
      ).map((el) => el.textContent?.trim());
      expect(httpBadges).toEqual(["Codex", "Agent SDK", "OpenCode", "Muse", "Pi", "OMO", "mhc"]);

      // Switch locale to Korean and verify all sections & labels translate cleanly.
      await act(async () => {
        setWebLocaleForTest("ko");
        await flushMicrotasks();
      });

      expect(container.textContent).toContain("에이전트 도구");
      expect(container.textContent).toContain("에이전트 도구 노출 범위");
      expect(container.textContent).toContain("에이전트 테마 변경");
      expect(container.textContent).toContain("개발 규율");
      expect(container.textContent).toContain("MCP 서버");
      expect(container.textContent).toContain("서버 관리");
      expect(container.textContent).toContain("서버 추가");
      expect(container.textContent).toContain("에이전트 표시 이름: linear_goat");
      expect(container.textContent).toContain("전역 스킬");
      expect(container.textContent).toContain("스킬 폴더");
      expect(container.textContent).toContain("다시 스캔");
      expect(container.textContent).toContain("아직 GOAT 스킬이 없어요");
    } finally {
      await act(async () => {
        root.unmount();
      });
      client.close();
      fake.close();
    }
  });

  it("asks before Escape throws away an entered server, and not when nothing was entered", async () => {
    const fake = new FakeHost(demoWorld(), { connect: "open", now: () => "2026-12-01T10:00:00.000Z" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "mcp" });
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const confirm = vi.fn(() => false);
    vi.stubGlobal("confirm", confirm);
    const run = (step: () => void) => act(async () => { step(); await flushMicrotasks(); });
    const name = () => document.body.querySelector<HTMLInputElement>("#mcp-name");
    const add = () => run(() => [...container.querySelectorAll("button")].find((b) => b.textContent?.trim() === "Add server")!.click());
    const escape = () => run(() => { name()!.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); });
    try {
      await run(() => root.render(createElement(HostProvider, { value: { client, now: () => new Date(), desktop: false, build: null }, children: createElement(V1I18n, null, createElement(SkillsMcpSettingsScreen)) })));
      await add();
      await escape();
      expect(name()).toBeNull();
      expect(confirm).not.toHaveBeenCalled();
      await add();
      await run(() => setNativeValue(name()!, "linear"));
      await escape();
      expect(confirm).toHaveBeenCalledWith("Discard what you entered for this server?");
      expect(name()?.value).toBe("linear");
      confirm.mockReturnValue(true);
      await escape();
      expect(name()).toBeNull();
    } finally {
      await act(async () => root.unmount());
      vi.unstubAllGlobals();
      client.close();
      fake.close();
    }
  });

  it("P2 regression: local upsertMcpServer completing after switching to a remote machine does not mutate remote displayed settings", async () => {
    const macA: MachineRef = { nodeId: "node-mac-a", name: "Mac A" };
    const macB: MachineRef = { nodeId: "node-mac-b", name: "Mac B" };
    const fleet: FleetSnapshot = {
      machines: [
        { status: { machine: macA, state: "online", path: null, directRoute: null, lastSeenAt: null }, cached: false },
        { status: { machine: macB, state: "online", path: "direct", directRoute: null, lastSeenAt: "2026-12-04T00:00:00.000Z" }, cached: false },
      ],
    };
    const upsertControl: { resolve: (() => void) | null } = { resolve: null };
    const frameCbs = new Set<(frame: HostFrame) => void>();
    const stateCbs = new Set<(state: ConnectionState) => void>();
    const emit = (frame: HostFrame) => {
      for (const cb of frameCbs) cb(frame);
    };
    const transport: Transport = {
      state: "open",
      onFrame(cb) {
        frameCbs.add(cb);
        return () => frameCbs.delete(cb);
      },
      onState(cb) {
        stateCbs.add(cb);
        return () => stateCbs.delete(cb);
      },
      close() {
        for (const cb of stateCbs) cb("closed");
      },
      send(frame: ClientFrame) {
        if (frame.type === "subscribe_host_status") {
          queueMicrotask(() =>
            emit({
              type: "host_status",
              subId: frame.subId,
              pressure: { level: "ok", since: "2026-12-04T00:00:00.000Z", reasons: [] },
              disk: { level: "ok", availableBytes: 100_000_000_000, totalBytes: 500_000_000_000 },
              admission: { running: 0, waiting: 0, maxRuns: null },
              remoteSettings: true,
              keepAwakeWhileAgentsWork: true,
            } as unknown as HostFrame),
          );
          return;
        }
        if (frame.type === "subscribe_fleet_summary") {
          queueMicrotask(() => emit({ type: "error", subId: frame.subId, code: "unknown_frame", message: "unknown variant `subscribe_fleet_summary`" } as unknown as HostFrame));
          return;
        }
        if (frame.type === "subscribe_fleet") {
          queueMicrotask(() => emit({ type: "fleet", subId: frame.subId, snapshot: fleet }));
          return;
        }
        if (frame.type === "subscribe_settings") {
          queueMicrotask(() =>
            emit({
              type: "settings",
              subId: frame.subId,
              settings: { ...DEFAULT_HOST_SETTINGS, mcpServers: {} },
              externalMcpInjectionEnabled: true,
            }),
          );
          return;
        }
        if (frame.type === "upsert_mcp_server") {
          const reqId = frame.reqId;
          upsertControl.resolve = () => {
            emit({
              type: "command_result",
              reqId,
              ok: true,
              value: {
                mcpServer: {
                  transport: "stdio",
                  command: "npx",
                  args: ["local-only-server"],
                  env: {},
                  enabled: true,
                },
              },
            });
          };
        }
      },
    };
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: "test" });
    const probeRef: { current: HostSkillsMcpState | null } = { current: null };
    const scopeControl: { set: (next: string | null) => void } = { set: () => {} };

    function Probe() {
      probeRef.current = useHostSkillsMcpSettings();
      return null;
    }

    function Harness() {
      const [selected, setSelected] = useState<string | null>(macA.nodeId);
      scopeControl.set = setSelected;
      return createElement(
        HostProvider,
        {
          value: {
            client,
            now: () => new Date("2026-12-04T00:00:00.000Z"),
            send: (frame: ClientFrame) => transport.send(frame),
            transport,
            rawTransport: transport,
          },
        } as unknown as Parameters<typeof HostProvider>[0],
        createElement(
          SettingsScopeProvider,
          {
            pathname: SETTINGS_INTEGRATIONS_PATH,
            selectedMachineId: selected,
            onSelectMachine: setSelected,
            children: createElement(Probe),
          },
        ),
      );
    }

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    const oauthReconcile = vi.fn();
    const unregisterOAuthReconcile = registerSignInReconciler("mcpOAuth", oauthReconcile, () => false);
    try {
      await act(async () => {
        root.render(createElement(Harness));
        await flushMicrotasks();
      });

      const pending = probeRef.current?.upsertMcpServer("local-srv", {
        transport: "stdio",
        command: "npx",
        args: ["local-only-server"],
        env: {},
        enabled: true,
      });
      await act(async () => {
        await flushMicrotasks();
      });
      expect(upsertControl.resolve).not.toBeNull();

      await act(async () => {
        scopeControl.set(macB.nodeId);
        await flushMicrotasks();
      });

      await act(async () => {
        upsertControl.resolve?.();
        await pending;
        await flushMicrotasks();
      });

      expect(probeRef.current?.isRemoteScope).toBe(true);
      expect(Object.keys(probeRef.current?.settings.mcpServers ?? {})).toEqual([]);

      // #5801: a successful MCP mutation re-reads OAuth connection state even when the settings
      // scope changed before the mutation answered.
      await act(async () => {
        await new Promise((resolve) => setTimeout(resolve, 220));
      });
      expect(oauthReconcile).toHaveBeenCalled();
    } finally {
      unregisterOAuthReconcile();
      await act(async () => {
        root.unmount();
      });
      container.remove();
      client.close();
    }
  });
});
