// @vitest-environment jsdom
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
const confirmDialogMock = vi.fn<(message: string, options?: unknown) => Promise<boolean>>();
vi.mock("../surfaces.ts", () => ({
  confirmDialog: (message: string, options?: unknown) => confirmDialogMock(message, options),
}));
import { AccountSection } from "./AccountSection.tsx";
import { AsideDetailsFields } from "./AsideDetailsFields.tsx";
import { ProvidersProvider } from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";
import { ModelPickerSetup } from "./ModelPickerSetup.tsx";
import { setProvidersOpener } from "./navigation.ts";
import { ProviderDetailsSection, validateOpenCodeServerUrl } from "./ProviderDetailsSection.tsx";
import { InstallCard } from "./ProviderSetupCards.tsx";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const AT = "2026-12-27T10:00:00.000Z";

function makePort(callImpl: (method: string, payload: unknown) => Promise<unknown>): HostProviderPort {
  return {
    subscribe: () => () => {},
    onRefused: () => () => {},
    watchState: () => () => {},
    call: callImpl as HostProviderPort["call"],
  } as unknown as HostProviderPort;
}

function asideEntry(
  overrides: Partial<ServerProviderEntry> = {},
  probeOverrides: Partial<ServerProviderEntry["probe"]> = {},
): ServerProviderEntry {
  return {
    instanceId: "aside",
    driver: "aside",
    enabled: true,
    config: [],
    environment: [],
    setup: { canAuthenticate: false, canInstall: false },
    probe: {
      installed: true,
      status: "ready",
      auth: { status: "authenticated", label: "Aside Free" },
      models: [],
      checkedAt: AT,
      binaryPath: "/usr/local/bin/aside-acp",
      version: "0.1.0",
      ...probeOverrides,
    },
    ...overrides,
  } as unknown as ServerProviderEntry;
}

let activeRoot: Root | null = null;
let activeHost: HTMLDivElement | null = null;

afterEach(() => {
  if (activeRoot) {
    act(() => activeRoot!.unmount());
    activeRoot = null;
  }
  if (activeHost) {
    activeHost.remove();
    activeHost = null;
  }
  setProvidersOpener(null);
  confirmDialogMock.mockReset();
  vi.restoreAllMocks();
  delete (window as { goat2Host?: unknown }).goat2Host;
});

function mount(node: ReactNode) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  activeHost = container;
  activeRoot = root;
  const render = (next: ReactNode) => {
    act(() => {
      root.render(next);
    });
  };
  render(node);
  return { container, render };
}

function setInputValue(input: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")?.set;
  setter?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function rowButton(inputOrRow: HTMLElement, label: "Set" | "Clear"): HTMLButtonElement {
  let node: HTMLElement | null = inputOrRow;
  while (node) {
    if (node.hasAttribute("data-settings-field")) {
      const button = Array.from(node.querySelectorAll("button")).find((b) => b.textContent === label);
      if (button) return button;
    }
    node = node.parentElement;
  }
  throw new Error(`${label} button not found`);
}

function rowByLabel(container: HTMLElement, label: string): HTMLElement {
  const match = Array.from(container.querySelectorAll<HTMLElement>("[data-settings-field]")).find(
    (row) => row.querySelector("[data-settings-field-label]")?.textContent === label,
  );
  if (!match) throw new Error(`Row "${label}" not found`);
  return match;
}

describe("AsideDetailsFields", () => {
  it("renders masked API token, API URL, and CLI override inputs with summary chips in ProviderDetailsSection", () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const { container } = mount(
      <ProvidersProvider port={makePort(call)}>
        <ProviderDetailsSection
          e={asideEntry({ config: ["apiToken", "apiUrl", "asideAccount", "asideProfile", "asideHost"] })}
          open={false}
          onToggle={() => {}}
        />
      </ProvidersProvider>,
    );
    const summaryText = container.textContent ?? "";
    expect(summaryText).toContain("API token");
    expect(summaryText).toContain("API URL");
    expect(summaryText).toContain("Account");
    expect(summaryText).toContain("Profile");
    expect(summaryText).toContain("Host");
  });

  it("rejects < 6 character apiToken client-side without calling host, then saves valid masked apiToken", async () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const { container } = mount(
      <ProvidersProvider port={makePort(call)}>
        <ProviderDetailsSection e={asideEntry()} open onToggle={() => {}} />
      </ProvidersProvider>,
    );
    const tokenInput = container.querySelector<HTMLInputElement>('input[aria-label="API token"]')!;
    expect(tokenInput).not.toBeNull();
    expect(tokenInput.type).toBe("password");

    act(() => {
      setInputValue(tokenInput, "12345");
    });
    await act(async () => {
      rowButton(tokenInput, "Set").click();
    });
    expect(call).not.toHaveBeenCalled();
    expect(container.textContent).toContain("API token must be at least 6 characters.");
    expect(tokenInput.getAttribute("aria-invalid")).toBe("true");

    act(() => {
      setInputValue(tokenInput, "aside_tok_123456");
    });
    expect(container.textContent).not.toContain("API token must be at least 6 characters.");

    await act(async () => {
      rowButton(tokenInput, "Set").click();
    });
    expect(tokenInput.value).toBe("");
    expect(call).toHaveBeenCalledTimes(1);
    expect(call).toHaveBeenCalledWith(
      "goat2.setProviderInstance",
      expect.objectContaining({
        instanceId: "aside",
        driver: "aside",
        config: { apiToken: "aside_tok_123456" },
      }),
    );
  });

  it("clears apiToken via { apiToken: null } when configured without echoing its value", async () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const { container } = mount(
      <ProvidersProvider port={makePort(call)}>
        <ProviderDetailsSection e={asideEntry({ config: ["apiToken"] })} open onToggle={() => {}} />
      </ProvidersProvider>,
    );
    expect(container.querySelector('input[aria-label="API token"]')).toBeNull();
    const tokenRow = rowByLabel(container, "API token");
    expect(tokenRow.textContent).toContain("Configured");

    await act(async () => {
      rowButton(tokenRow, "Clear").click();
    });
    expect(call).toHaveBeenCalledWith(
      "goat2.setProviderInstance",
      expect.objectContaining({
        instanceId: "aside",
        driver: "aside",
        config: { apiToken: null },
      }),
    );
  });

  it("validates apiUrl with validateOpenCodeServerUrl and saves valid URLs", async () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const { container } = mount(
      <ProvidersProvider port={makePort(call)}>
        <ProviderDetailsSection e={asideEntry()} open onToggle={() => {}} />
      </ProvidersProvider>,
    );
    const urlInput = container.querySelector<HTMLInputElement>('input[aria-label="API URL"]')!;
    expect(urlInput.type).toBe("text");

    act(() => {
      setInputValue(urlInput, "ftp://api.aside.com");
    });
    expect(container.textContent).toContain("Server URL must start with http:// or https://.");
    await act(async () => {
      rowButton(urlInput, "Set").click();
    });
    expect(call).not.toHaveBeenCalled();

    act(() => {
      setInputValue(urlInput, "https://user:secret@api.aside.com");
    });
    await act(async () => {
      rowButton(urlInput, "Set").click();
    });
    expect(call).not.toHaveBeenCalled();

    act(() => {
      setInputValue(urlInput, "https://api.aside.example/v1");
    });
    await act(async () => {
      rowButton(urlInput, "Set").click();
    });
    expect(urlInput.value).toBe("");
    expect(call).toHaveBeenCalledTimes(1);
    expect(call).toHaveBeenCalledWith(
      "goat2.setProviderInstance",
      expect.objectContaining({
        instanceId: "aside",
        driver: "aside",
        config: { apiUrl: "https://api.aside.example/v1" },
      }),
    );
  });

  it("saves and clears asideAccount, asideProfile, and asideHost", async () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const { container, render } = mount(
      <ProvidersProvider port={makePort(call)}>
        <ProviderDetailsSection e={asideEntry()} open onToggle={() => {}} />
      </ProvidersProvider>,
    );

    const accountInput = container.querySelector<HTMLInputElement>('input[aria-label="Account"]')!;
    const profileInput = container.querySelector<HTMLInputElement>('input[aria-label="Profile"]')!;
    const hostInput = container.querySelector<HTMLInputElement>('input[aria-label="Host"]')!;

    act(() => {
      setInputValue(accountInput, "work");
      setInputValue(profileInput, "default");
      setInputValue(hostInput, "studio.local");
    });

    await act(async () => {
      rowButton(accountInput, "Set").click();
    });
    await act(async () => {
      rowButton(profileInput, "Set").click();
    });
    await act(async () => {
      rowButton(hostInput, "Set").click();
    });

    expect(call).toHaveBeenNthCalledWith(
      1,
      "goat2.setProviderInstance",
      expect.objectContaining({ instanceId: "aside", config: { asideAccount: "work" } }),
    );
    expect(call).toHaveBeenNthCalledWith(
      2,
      "goat2.setProviderInstance",
      expect.objectContaining({ instanceId: "aside", config: { asideProfile: "default" } }),
    );
    expect(call).toHaveBeenNthCalledWith(
      3,
      "goat2.setProviderInstance",
      expect.objectContaining({ instanceId: "aside", config: { asideHost: "studio.local" } }),
    );

    render(
      <ProvidersProvider port={makePort(call)}>
        <ProviderDetailsSection
          e={asideEntry({ config: ["asideAccount", "asideProfile", "asideHost"] })}
          open
          onToggle={() => {}}
        />
      </ProvidersProvider>,
    );
    await act(async () => {
      rowButton(rowByLabel(container, "Account"), "Clear").click();
    });
    await act(async () => {
      rowButton(rowByLabel(container, "Profile"), "Clear").click();
    });
    await act(async () => {
      rowButton(rowByLabel(container, "Host"), "Clear").click();
    });
    expect(call).toHaveBeenNthCalledWith(
      4,
      "goat2.setProviderInstance",
      expect.objectContaining({ instanceId: "aside", config: { asideAccount: null } }),
    );
    expect(call).toHaveBeenNthCalledWith(
      5,
      "goat2.setProviderInstance",
      expect.objectContaining({ instanceId: "aside", config: { asideProfile: null } }),
    );
    expect(call).toHaveBeenNthCalledWith(
      6,
      "goat2.setProviderInstance",
      expect.objectContaining({ instanceId: "aside", config: { asideHost: null } }),
    );
  });

  it("shares the active thread when the host says so, and persists 'false' when turned off and 'true' when turned on", async () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const details = (entry: ServerProviderEntry, open: boolean) => (
      <ProvidersProvider port={makePort(call)}>
        <ProviderDetailsSection e={entry} open={open} onToggle={() => {}} />
      </ProvidersProvider>
    );
    const { container, render } = mount(details(asideEntry(), true));
    const toggle = () => rowByLabel(container, "Share active GOAT thread").querySelector<HTMLButtonElement>('[role="switch"]')!;
    expect(toggle().getAttribute("aria-checked")).toBe("false");
    await act(async () => toggle().click());
    expect(call).toHaveBeenLastCalledWith("goat2.setProviderInstance", expect.objectContaining({ instanceId: "aside", config: { shareActiveThreadMcp: "true" } }));

    render(details(asideEntry({ config: ["shareActiveThreadMcp"], shareActiveThreadMcp: true }), true));
    expect(toggle().getAttribute("aria-checked")).toBe("true");
    await act(async () => toggle().click());
    expect(call).toHaveBeenLastCalledWith("goat2.setProviderInstance", expect.objectContaining({ instanceId: "aside", config: { shareActiveThreadMcp: "false" } }));

    // The closed row names it only while it is on.
    render(details(asideEntry({ shareActiveThreadMcp: true }), false));
    expect(container.textContent).toContain("Share active GOAT thread");
    render(details(asideEntry(), false));
    expect(container.textContent).not.toContain("Share active GOAT thread");
  });

  it("resets drafts and validation errors when switching instanceId directly", () => {
    const patch = vi.fn().mockResolvedValue(true);
    const field = (label: string, value: string, set: (v: string) => void, placeholder: string, secret = false) => (
      <input aria-label={label} value={value} placeholder={placeholder} type={secret ? "password" : "text"} onChange={(ev) => set(ev.target.value)} />
    );
    const { container, render } = mount(
      <AsideDetailsFields
        instanceId="aside"
        config={[]}
        sharesActiveThread={false}
        busy={false}
        patch={patch}
        field={field}
        validateUrl={validateOpenCodeServerUrl}
      />,
    );
    const tokenInput = container.querySelector<HTMLInputElement>('input[aria-label="API token"]')!;
    act(() => {
      setInputValue(tokenInput, "abc");
    });
    act(() => {
      rowButton(tokenInput, "Set").click();
    });
    expect(container.textContent).toContain("API token must be at least 6 characters.");

    render(
      <AsideDetailsFields
        instanceId="aside-2"
        config={[]}
        sharesActiveThread={false}
        busy={false}
        patch={patch}
        field={field}
        validateUrl={validateOpenCodeServerUrl}
      />,
    );
    expect(container.querySelector<HTMLInputElement>('input[aria-label="API token"]')!.value).toBe("");
    expect(container.textContent).not.toContain("API token must be at least 6 characters.");
  });
});

describe("Aside setup guidance surfaces", () => {
  it("shows CLI/token guidance and host probe message in AccountSection when Aside is unauthenticated", () => {
    const probeMessage = "Aside is installed, but no active model source could be verified.";
    const { container } = mount(
      <ProvidersProvider port={makePort(vi.fn().mockResolvedValue({}))}>
        <AccountSection
          e={asideEntry({}, { status: "warning", auth: { status: "unauthenticated" }, message: probeMessage })}
          onAddAccount={null}
        />
      </ProvidersProvider>,
    );
    expect(container.textContent).toContain("aside login");
    expect(container.textContent).toContain(probeMessage);
  });

  it("shows host probe message in InstallCard when Aside is not installed and cannot auto-install", () => {
    const probeMessage = "Install the Aside desktop app and CLI from https://aside.com, or paste an Aside Remote Control API token in Settings > Providers > Aside.";
    const { container } = mount(
      <InstallCard
        e={asideEntry({}, { installed: false, status: "warning", auth: { status: "unauthenticated" }, message: probeMessage })}
        onInstall={null}
        busy={false}
      />,
    );
    expect(container.textContent).toContain(probeMessage);
  });

  it("shows host probe message in ModelPickerSetup for Aside when sign-in or install is manual", () => {
    setProvidersOpener(() => {});
    const probeMessage = "Enable Remote Control in Aside Settings > Developers and set ASIDE_API_TOKEN, or sign in via `aside login`.";
    const { container } = mount(
      <ProvidersProvider port={makePort(vi.fn().mockResolvedValue({}))}>
        <ModelPickerSetup
          entry={asideEntry({}, { status: "warning", auth: { status: "unauthenticated" }, message: probeMessage })}
          need="sign-in"
          machine={null}
          remote={false}
          onOpen={() => {}}
        />
      </ProvidersProvider>,
    );
    expect(container.querySelector("[data-needs-you-copy]")?.textContent).toBe(probeMessage);
  });
});

describe("Aside diagnostics & folder grants panel", () => {
  it("loads non-secret diagnostics, discovered selectors, and folder grants on expand, and revokes after confirmation", async () => {
    (window as { goat2Host?: { wsUrl: string; token: string } }).goat2Host = {
      wsUrl: "ws://127.0.0.1:4242/ws",
      token: "ui-test-tok",
    };
    let grants = [
      { path: "/Users/dev/goat2", grantId: "grant-1", scope: "read-write" },
      { path: "/Users/dev/docs", grantId: "grant-2", scope: "read-only" },
    ];
    const fetchSpy = vi.spyOn(globalThis, "fetch").mockImplementation(async (input, init) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      if (url.includes("/api/providers/aside/diagnostics")) {
        return new Response(
          JSON.stringify({
            instanceId: "aside-diag",
            diagnostics: {
              config: {
                apiUrl: "https://api.aside.example",
                customApiUrl: true,
                hasApiToken: true,
                account: "u0",
                accountSelectorActive: false,
                profile: "prof-a",
                host: "studio-1",
                onThisMachine: false,
                preferredTransport: "remote_control",
              },
              accounts: [
                { selector: "u0", label: "Work", active: true, subscriptionPlan: "Pro", hasSession: true },
                { selector: "u1", label: "Personal", active: false, subscriptionPlan: "Free", hasSession: false },
              ],
              hosts: [
                { id: "studio-1", label: "Mac Studio", online: true, remoteControlEnabled: true, isDefault: true, isLocal: false },
                { id: "mini-2", label: "Mac mini", online: false, remoteControlEnabled: true, isDefault: false, isLocal: false },
              ],
              profiles: [
                { profileId: "prof-a", label: "Default", connected: true },
                { profileId: "prof-b", label: "QA", connected: false },
              ],
              folderGrants: grants,
              remoteHostId: "studio-1",
              grantsAvailable: true,
            },
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      if (url.includes("/api/providers/aside/folder-grants/revoke") && init?.method === "POST") {
        const body = JSON.parse(String(init.body ?? "{}")) as { path?: string };
        grants = grants.filter((g) => g.path !== body.path);
        return new Response(JSON.stringify({ hostId: "studio-1", path: body.path, revoked: true }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      return new Response("not found", { status: 404 });
    });

    const call = vi.fn().mockResolvedValue(undefined);
    const { container } = mount(
      <ProvidersProvider port={makePort(call)}>
        <ProviderDetailsSection
          e={asideEntry({
            instanceId: "aside-diag",
            config: ["apiToken", "apiUrl", "asideAccount", "asideProfile", "asideHost"],
          })}
          open
          onToggle={() => {}}
        />
      </ProvidersProvider>,
    );

    // Silent by default: collapsed until opened.
    expect(container.querySelector("[data-aside-diag-api-url]")).toBeNull();
    expect(fetchSpy).not.toHaveBeenCalled();

    const toggle = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Diagnostics & folder grants"),
    );
    expect(toggle).toBeDefined();

    await act(async () => {
      toggle!.click();
    });

    expect(fetchSpy).toHaveBeenCalledWith(
      expect.stringContaining("/api/providers/aside/diagnostics?instanceId=aside-diag"),
      expect.objectContaining({
        method: "GET",
        headers: expect.objectContaining({ Authorization: "Bearer ui-test-tok" }),
      }),
    );
    expect(container.querySelector("[data-aside-diag-api-url]")?.textContent).toBe("https://api.aside.example");
    expect(container.querySelector("[data-aside-diag-account]")?.textContent).toBe("u0");
    expect(container.querySelector("[data-aside-diag-profile]")?.textContent).toBe("prof-a");
    expect(container.querySelector("[data-aside-diag-host]")?.textContent).toBe("studio-1");
    expect(container.querySelector('[data-aside-folder-grant="/Users/dev/goat2"]')).not.toBeNull();
    expect(container.querySelector('[data-aside-folder-grant="/Users/dev/docs"]')).not.toBeNull();

    // Quick-apply discovered non-active account selector calls patch.
    const applyAccountBtn = container.querySelector<HTMLButtonElement>('button[aria-label="Use u1"]');
    expect(applyAccountBtn).not.toBeNull();
    await act(async () => {
      applyAccountBtn!.click();
    });
    expect(call).toHaveBeenCalledWith(
      "goat2.setProviderInstance",
      expect.objectContaining({ instanceId: "aside-diag", config: { asideAccount: "u1" } }),
    );

    // Cancelling confirmation does not revoke.
    confirmDialogMock.mockResolvedValueOnce(false);
    const revokeBtn = container.querySelector<HTMLButtonElement>(
      'button[aria-label="Revoke folder grant for /Users/dev/goat2"]',
    );
    expect(revokeBtn).not.toBeNull();
    await act(async () => {
      revokeBtn!.click();
    });
    expect(confirmDialogMock).toHaveBeenCalledTimes(1);
    expect(fetchSpy).not.toHaveBeenCalledWith(
      expect.stringContaining("/api/providers/aside/folder-grants/revoke"),
      expect.anything(),
    );

    // Confirming revokes and refreshes the list.
    confirmDialogMock.mockResolvedValueOnce(true);
    await act(async () => {
      revokeBtn!.click();
    });
    expect(fetchSpy).toHaveBeenCalledWith(
      "http://127.0.0.1:4242/api/providers/aside/folder-grants/revoke",
      expect.objectContaining({
        method: "POST",
        headers: expect.objectContaining({
          Authorization: "Bearer ui-test-tok",
          "Content-Type": "application/json",
        }),
        body: JSON.stringify({
          instanceId: "aside-diag",
          path: "/Users/dev/goat2",
          grantId: "grant-1",
          hostId: "studio-1",
        }),
      }),
    );
    expect(container.querySelector('[data-aside-folder-grant="/Users/dev/goat2"]')).toBeNull();
    expect(container.querySelector('[data-aside-folder-grant="/Users/dev/docs"]')).not.toBeNull();
  });

  it("shows token guidance when Remote Control apiToken is not configured", async () => {
    (window as { goat2Host?: { wsUrl: string; token: string } }).goat2Host = {
      wsUrl: "ws://127.0.0.1:4242/ws",
      token: "ui-test-tok",
    };
    vi.spyOn(globalThis, "fetch").mockResolvedValueOnce(
      new Response(
        JSON.stringify({
          instanceId: "aside-cli-only",
          diagnostics: {
            config: {
              apiUrl: "https://api.aside.com",
              customApiUrl: false,
              hasApiToken: false,
              accountSelectorActive: false,
              onThisMachine: true,
              preferredTransport: "cli_fallback",
            },
            accounts: [],
            hosts: [],
            profiles: [],
            folderGrants: [],
            grantsAvailable: false,
          },
        }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      ),
    );

    const { container } = mount(
      <ProvidersProvider port={makePort(vi.fn().mockResolvedValue(undefined))}>
        <ProviderDetailsSection
          e={asideEntry({ instanceId: "aside-cli-only", config: [] })}
          open
          onToggle={() => {}}
        />
      </ProvidersProvider>,
    );

    const toggle = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Diagnostics & folder grants"),
    );
    await act(async () => {
      toggle!.click();
    });
    expect(container.textContent).toContain("Local CLI");
    expect(container.textContent).toContain(
      "Set an API token above to inspect and revoke Remote Control folder grants.",
    );
  });

  it("recovers cleanly when closed mid-load and reopened with an AbortSignal-honoring fetch", async () => {
    (window as { goat2Host?: { wsUrl: string; token: string } }).goat2Host = {
      wsUrl: "ws://127.0.0.1:4242/ws",
      token: "ui-test-tok",
    };
    let attempts = 0;
    vi.spyOn(globalThis, "fetch").mockImplementation((_input, init) => {
      attempts += 1;
      if (attempts === 1) {
        return new Promise<Response>((_resolve, reject) => {
          init?.signal?.addEventListener("abort", () => {
            reject(new DOMException("Aborted", "AbortError"));
          });
        });
      }
      return Promise.resolve(
        new Response(
          JSON.stringify({
            instanceId: "aside-abort",
            diagnostics: {
              config: {
                apiUrl: "https://api.aside.com",
                customApiUrl: false,
                hasApiToken: true,
                accountSelectorActive: false,
                onThisMachine: true,
                preferredTransport: "remote_control",
              },
              accounts: [],
              hosts: [],
              profiles: [],
              folderGrants: [{ path: "/Users/dev/recovered" }],
              folderGrantsOmitted: 2,
              remoteHostId: "host-1",
              grantsAvailable: true,
              discoveryErrors: [{ scope: "profiles", kind: "signed_out", message: "Aside CLI is signed out." }],
            },
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        ),
      );
    });

    const { container } = mount(
      <ProvidersProvider port={makePort(vi.fn().mockResolvedValue(undefined))}>
        <ProviderDetailsSection e={asideEntry({ instanceId: "aside-abort", config: ["apiToken"] })} open onToggle={() => {}} />
      </ProvidersProvider>,
    );

    const toggle = () =>
      Array.from(container.querySelectorAll("button")).find((b) =>
        b.textContent?.includes("Diagnostics & folder grants"),
      )!;

    // Open -> loading -> close (aborts in-flight fetch) -> reopen -> must refetch and resolve!
    await act(async () => {
      toggle().click();
    });
    expect(container.textContent).toContain("Reading Aside diagnostics");

    await act(async () => {
      toggle().click();
    });

    await act(async () => {
      toggle().click();
    });
    expect(attempts).toBe(2);
    expect(container.querySelector('[data-aside-folder-grant="/Users/dev/recovered"]')).not.toBeNull();
    expect(container.querySelector("[data-aside-folder-grants-omitted]")?.textContent).toContain("2");
    expect(container.querySelector("[data-aside-discovery-errors]")?.textContent).toContain("profiles");
  });

  it("clears revoking state and removes grant even if post-revoke refresh fails with 504", async () => {
    (window as { goat2Host?: { wsUrl: string; token: string } }).goat2Host = {
      wsUrl: "ws://127.0.0.1:4242/ws",
      token: "ui-test-tok",
    };
    let diagCalls = 0;
    vi.spyOn(globalThis, "fetch").mockImplementation(async (input, init) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      if (url.includes("/api/providers/aside/diagnostics")) {
        diagCalls += 1;
        if (diagCalls === 1) {
          return new Response(
            JSON.stringify({
              instanceId: "aside-504",
              diagnostics: {
                config: {
                  apiUrl: "https://api.aside.com",
                  customApiUrl: false,
                  hasApiToken: true,
                  accountSelectorActive: false,
                  onThisMachine: false,
                  preferredTransport: "remote_control",
                },
                accounts: [],
                hosts: [],
                profiles: [],
                folderGrants: [{ path: "/Users/dev/a" }, { path: "/Users/dev/b" }],
                remoteHostId: "host-1",
                grantsAvailable: true,
              },
            }),
            { status: 200, headers: { "Content-Type": "application/json" } },
          );
        }
        return new Response(JSON.stringify({ error: { message: "Gateway timeout" } }), {
          status: 504,
          headers: { "Content-Type": "application/json" },
        });
      }
      if (url.includes("/api/providers/aside/folder-grants/revoke") && init?.method === "POST") {
        return new Response(JSON.stringify({ hostId: "host-1", path: "/Users/dev/a", revoked: true }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      return new Response("not found", { status: 404 });
    });

    const { container } = mount(
      <ProvidersProvider port={makePort(vi.fn().mockResolvedValue(undefined))}>
        <ProviderDetailsSection e={asideEntry({ instanceId: "aside-504", config: ["apiToken"] })} open onToggle={() => {}} />
      </ProvidersProvider>,
    );

    const toggle = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Diagnostics & folder grants"),
    )!;
    await act(async () => {
      toggle.click();
    });

    confirmDialogMock.mockResolvedValueOnce(true);
    const revokeA = container.querySelector<HTMLButtonElement>('button[aria-label="Revoke folder grant for /Users/dev/a"]')!;
    await act(async () => {
      revokeA.click();
    });

    // Revoked grant removed locally, revoking lock cleared, Retry button enabled!
    expect(container.querySelector('[data-aside-folder-grant="/Users/dev/a"]')).toBeNull();
    expect(container.querySelector('[data-aside-folder-grant="/Users/dev/b"]')).not.toBeNull();
    const retryBtn = Array.from(container.querySelectorAll<HTMLButtonElement>("button")).find(
      (b) => b.textContent === "Retry",
    );
    expect(retryBtn).toBeDefined();
    expect(retryBtn!.disabled).toBe(false);
  });

  it("shows omitted grants notice instead of 'No granted folders.' when all grants were omitted", async () => {
    (window as { goat2Host?: { wsUrl: string; token: string } }).goat2Host = {
      wsUrl: "ws://127.0.0.1:4242/ws",
      token: "ui-test-tok",
    };
    vi.spyOn(globalThis, "fetch").mockResolvedValueOnce(
      new Response(
        JSON.stringify({
          instanceId: "aside-omitted-only",
          diagnostics: {
            config: {
              apiUrl: "https://api.aside.com",
              customApiUrl: false,
              hasApiToken: true,
              accountSelectorActive: false,
              onThisMachine: false,
              preferredTransport: "remote_control",
            },
            accounts: [],
            hosts: [],
            profiles: [],
            folderGrants: [],
            folderGrantsOmitted: 3,
            remoteHostId: "host-1",
            grantsAvailable: true,
          },
        }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      ),
    );

    const { container } = mount(
      <ProvidersProvider port={makePort(vi.fn().mockResolvedValue(undefined))}>
        <ProviderDetailsSection
          e={asideEntry({ instanceId: "aside-omitted-only", config: ["apiToken"] })}
          open
          onToggle={() => {}}
        />
      </ProvidersProvider>,
    );

    const toggle = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Diagnostics & folder grants"),
    )!;
    await act(async () => {
      toggle.click();
    });

    expect(container.textContent).not.toContain("No granted folders.");
    expect(container.textContent).toContain("3 granted");
    expect(container.querySelector("[data-aside-folder-grants-omitted]")?.textContent).toContain("3");
  });
});
