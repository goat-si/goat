// @vitest-environment jsdom
import { act } from "react";
import { ProviderView, defaultInstanceConfig } from "./__tests__/providerFixtures.tsx";
import { afterEach, describe, expect, it, vi } from "vitest";
const confirmDialogMock = vi.fn<(message: string, options?: unknown) => Promise<boolean>>();
vi.mock("../surfaces.ts", () => ({
  confirmDialog: (message: string, options?: unknown) => confirmDialogMock(message, options),
}));
import { AccountSection } from "./AccountSection.tsx";
import { AsideDetailsFields } from "./AsideDetailsFields.tsx";
import { AsideGoatToolsSection } from "./AsideGoatToolsSection.tsx";
import { ProvidersProvider } from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";
import { ModelPickerSetup } from "./ModelPickerSetup.tsx";
import { setProvidersOpener } from "./navigation.ts";
import { ProviderDetailsSection, validateOpenCodeServerUrl } from "./ProviderDetailsSection.tsx";
import { InstallCard } from "./ProviderSetupCards.tsx";
import type { ServerProviderEntry } from "./wire.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const AT = "2026-12-27T10:00:00.000Z";

type ProviderCall = (method: string, payload: unknown) => Promise<unknown>;
function makePort(callImpl: ProviderCall): HostProviderPort {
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

const view = new ProviderView();

afterEach(() => {
  view.cleanup();
  setProvidersOpener(null);
  confirmDialogMock.mockReset();
  vi.restoreAllMocks();
  delete (window as { goat2Host?: unknown }).goat2Host;
});

function details(call: ProviderCall, entry = asideEntry(), open = true) {
  return (
    <ProvidersProvider port={makePort(call)}>
      <ProviderDetailsSection e={entry} open={open} onToggle={() => {}} />
    </ProvidersProvider>
  );
}

function mountDiagnostics(instanceId: string, config: ServerProviderEntry["config"] = ["apiToken"]) {
  const entry = asideEntry({ instanceId, config });
  return view.mount(details(vi.fn().mockResolvedValue(undefined), entry));
}

async function toggleDiagnostics(container: HTMLElement) {
  const toggle = [...container.querySelectorAll("button")].find((b) => b.textContent?.includes("Diagnostics & folder grants"));
  expect(toggle).toBeDefined();
  await act(async () => toggle!.click());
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
    const { container } = view.mount(details(call, asideEntry({ config: ["apiToken", "apiUrl", "asideAccount", "asideProfile", "asideHost"] }), false));
    const summaryText = container.textContent ?? "";
    expect(summaryText).toContain("API token");
    expect(summaryText).toContain("API URL");
    expect(summaryText).toContain("Account");
    expect(summaryText).toContain("Profile");
    expect(summaryText).toContain("Host");
  });

  it("rejects < 6 character apiToken client-side without calling host, then saves valid masked apiToken", async () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const { container } = view.mount(details(call));
    const tokenInput = container.querySelector<HTMLInputElement>('input[aria-label="API token"]')!;
    expect(tokenInput).not.toBeNull();
    expect(tokenInput.type).toBe("password");

    act(() => setInputValue(tokenInput, "12345"));
    await act(async () => rowButton(tokenInput, "Set").click());
    expect(call).not.toHaveBeenCalled();
    expect(container.textContent).toContain("API token must be at least 6 characters.");
    expect(tokenInput.getAttribute("aria-invalid")).toBe("true");

    act(() => setInputValue(tokenInput, "aside_tok_123456"));
    expect(container.textContent).not.toContain("API token must be at least 6 characters.");

    await act(async () => rowButton(tokenInput, "Set").click());
    expect(tokenInput.value).toBe("");
    expect(call).toHaveBeenCalledTimes(1);
    expect(call).toHaveBeenCalledWith("goat2.setProviderInstance", defaultInstanceConfig("aside", { apiToken: "aside_tok_123456" }));
  });

  it("clears apiToken via { apiToken: null } when configured without echoing its value", async () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const { container } = view.mount(details(call, asideEntry({ config: ["apiToken"] })));
    expect(container.querySelector('input[aria-label="API token"]')).toBeNull();
    const tokenRow = rowByLabel(container, "API token");
    expect(tokenRow.textContent).toContain("Configured");

    await act(async () => rowButton(tokenRow, "Clear").click());
    expect(call).toHaveBeenCalledWith("goat2.setProviderInstance", defaultInstanceConfig("aside", { apiToken: null }));
  });

  it("validates apiUrl with validateOpenCodeServerUrl and saves valid URLs", async () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const { container } = view.mount(details(call));
    const urlInput = container.querySelector<HTMLInputElement>('input[aria-label="API URL"]')!;
    expect(urlInput.type).toBe("text");

    act(() => setInputValue(urlInput, "ftp://api.aside.com"));
    expect(container.textContent).toContain("Server URL must start with http:// or https://.");
    await act(async () => rowButton(urlInput, "Set").click());
    expect(call).not.toHaveBeenCalled();

    act(() => setInputValue(urlInput, "https://user:secret@api.aside.com"));
    await act(async () => rowButton(urlInput, "Set").click());
    expect(call).not.toHaveBeenCalled();

    act(() => setInputValue(urlInput, "https://api.aside.example/v1"));
    await act(async () => rowButton(urlInput, "Set").click());
    expect(urlInput.value).toBe("");
    expect(call).toHaveBeenCalledTimes(1);
    expect(call).toHaveBeenCalledWith("goat2.setProviderInstance", defaultInstanceConfig("aside", { apiUrl: "https://api.aside.example/v1" }));
  });

  it("saves and clears asideAccount, asideProfile, and asideHost", async () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const { container, render } = view.mount(details(call));

    const fields = [
      ["Account", "asideAccount", "work"],
      ["Profile", "asideProfile", "default"],
      ["Host", "asideHost", "studio.local"],
    ] as const;
    const inputs = fields.map(([label]) => container.querySelector<HTMLInputElement>(`input[aria-label="${label}"]`)!);
    act(() => {
      fields.forEach(([, , value], index) => setInputValue(inputs[index]!, value));
    });
    for (const input of inputs) await act(async () => rowButton(input, "Set").click());
    fields.forEach(([, key, value], index) => {
      expect(call).toHaveBeenNthCalledWith(index + 1, "goat2.setProviderInstance",
        expect.objectContaining({ instanceId: "aside", config: { [key]: value } }));
    });

    render(details(call, asideEntry({ config: fields.map(([, key]) => key) })));
    for (const [label] of fields) await act(async () => rowButton(rowByLabel(container, label), "Clear").click());
    fields.forEach(([, key], index) => {
      expect(call).toHaveBeenNthCalledWith(index + 4, "goat2.setProviderInstance",
        expect.objectContaining({ instanceId: "aside", config: { [key]: null } }));
    });
  });

  it("shares the active thread when the host says so, and persists 'false' when turned off and 'true' when turned on", async () => {
    const call = vi.fn().mockResolvedValue(undefined);
    const { container, render } = view.mount(details(call));
    const toggle = () => rowByLabel(container, "Share active GOAT thread").querySelector<HTMLButtonElement>('[role="switch"]')!;
    expect(toggle().getAttribute("aria-checked")).toBe("false");
    await act(async () => toggle().click());
    expect(call).toHaveBeenLastCalledWith("goat2.setProviderInstance", expect.objectContaining({ instanceId: "aside", config: { shareActiveThreadMcp: "true" } }));

    render(details(call, asideEntry({ config: ["shareActiveThreadMcp"], shareActiveThreadMcp: true }), true));
    expect(toggle().getAttribute("aria-checked")).toBe("true");
    await act(async () => toggle().click());
    expect(call).toHaveBeenLastCalledWith("goat2.setProviderInstance", expect.objectContaining({ instanceId: "aside", config: { shareActiveThreadMcp: "false" } }));

    // The closed row names it only while it is on.
    render(details(call, asideEntry({ shareActiveThreadMcp: true }), false));
    expect(container.textContent).toContain("Share active GOAT thread");
    render(details(call, asideEntry(), false));
    expect(container.textContent).not.toContain("Share active GOAT thread");
  });

  it("resets drafts and validation errors when switching instanceId directly", () => {
    const patch = vi.fn().mockResolvedValue(true);
    const field = (label: string, value: string, set: (v: string) => void, placeholder: string, secret = false) => (
      <input aria-label={label} value={value} placeholder={placeholder} type={secret ? "password" : "text"} onChange={(ev) => set(ev.target.value)} />
    );
    const editor = (instanceId: string) => (
      <AsideDetailsFields
        instanceId={instanceId} config={[]} sharesActiveThread={false} busy={false}
        patch={patch} field={field} validateUrl={validateOpenCodeServerUrl}
      />
    );
    const { container, render } = view.mount(editor("aside"));
    const tokenInput = container.querySelector<HTMLInputElement>('input[aria-label="API token"]')!;
    act(() => setInputValue(tokenInput, "abc"));
    act(() => rowButton(tokenInput, "Set").click());
    expect(container.textContent).toContain("API token must be at least 6 characters.");

    render(editor("aside-2"));
    expect(container.querySelector<HTMLInputElement>('input[aria-label="API token"]')!.value).toBe("");
    expect(container.textContent).not.toContain("API token must be at least 6 characters.");
  });
});

describe("Aside setup guidance surfaces", () => {
  it("shows CLI/token guidance and host probe message in AccountSection when Aside is unauthenticated", () => {
    const probeMessage = "Aside is installed, but no active model source could be verified.";
    const { container } = view.mount(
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
    const { container } = view.mount(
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
    const { container } = view.mount(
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

const reply = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });

/** Diagnostics with a token and nothing found, except for what a test names. */
const report = (found: object = {}, config: object = {}) => reply({
  diagnostics: {
    config: {
      apiUrl: "https://api.aside.com", customApiUrl: false, hasApiToken: true,
      accountSelectorActive: false, onThisMachine: false, preferredTransport: "remote_control", ...config,
    },
    accounts: [], hosts: [], profiles: [], folderGrants: [], remoteHostId: "host-1", grantsAvailable: true, ...found,
  },
});

/** A host that answers for Aside. */
function serveAside(
  diagnostics: (init?: RequestInit) => Response | Promise<Response>,
  goatTools: object = { state: null },
  revoke: (path: string) => void = () => {},
) {
  (window as { goat2Host?: { wsUrl: string; token: string } }).goat2Host = { wsUrl: "ws://127.0.0.1:4242/ws", token: "ui-test-tok" };
  return vi.spyOn(globalThis, "fetch").mockImplementation(async (input, init) => {
    const url = input instanceof Request ? input.url : String(input);
    if (url.includes("/api/providers/aside/goat-tools")) return reply(goatTools);
    if (url.includes("/api/providers/aside/diagnostics")) return diagnostics(init);
    if (!url.includes("/api/providers/aside/folder-grants/revoke") || init?.method !== "POST") return reply({}, 404);
    const { path } = JSON.parse(String(init.body ?? "{}")) as { path: string };
    revoke(path);
    return reply({ hostId: "host-1", path, revoked: true });
  });
}

describe("Aside diagnostics & folder grants panel", () => {
  it("loads non-secret diagnostics, discovered selectors, and folder grants on expand, and revokes after confirmation", async () => {
    let grants = [
      { path: "/Users/dev/goat2", grantId: "grant-1", scope: "read-write" },
      { path: "/Users/dev/docs", grantId: "grant-2", scope: "read-only" },
    ];
    const fetchSpy = serveAside(() => report({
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
    }, { apiUrl: "https://api.aside.example", customApiUrl: true, account: "u0", profile: "prof-a", host: "studio-1" }), undefined, (path) => {
      grants = grants.filter((g) => g.path !== path);
    });

    const call = vi.fn().mockResolvedValue(undefined);
    const { container } = view.mount(details(call, asideEntry({
      instanceId: "aside-diag",
      config: ["apiToken", "apiUrl", "asideAccount", "asideProfile", "asideHost"],
    })));

    // Silent by default: collapsed until opened.
    expect(container.querySelector("[data-aside-diag-api-url]")).toBeNull();
    expect(fetchSpy).not.toHaveBeenCalledWith(expect.stringContaining("/aside/diagnostics"), expect.anything());

    await toggleDiagnostics(container);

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

  it("shows token guidance without an apiToken, and connects GOAT's tools without showing the key", async () => {
    const goatTools = { state: "missing", id: "k1", key: "goat_mcp_secret", address: "http://127.0.0.1:4242/mcp", canShow: true, used: true, account: "Team (u0)", keys: [] as object[] };
    const key = { id: "k1", account: "u0", isOwn: true, createdAt: AT, expiresAt: AT, lastUsedAt: null as string | null };
    const fetchSpy = serveAside(
      () => report({ grantsAvailable: false }, { hasApiToken: false, onThisMachine: true, preferredTransport: "cli_fallback" }),
      goatTools,
    );
    const clipboard = { text: "", writeText: async (text: string) => void (clipboard.text = text), readText: async () => clipboard.text };
    vi.stubGlobal("navigator", Object.assign(Object.create(navigator), { clipboard }));
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });

    const config: string[] = [];
    const page = (
      <>
        <AsideGoatToolsSection instanceId="aside-cli-only" config={config} />
        {details(vi.fn().mockResolvedValue(undefined), asideEntry({ instanceId: "aside-cli-only", config }))}
      </>
    );
    let { container } = view.mount(page);
    const tick = async (found: object) => {
      Object.assign(goatTools, found);
      await act(async () => vi.advanceTimersByTime(3_000));
      await act(async () => window.dispatchEvent(new Event("focus")));
    };
    await act(async () => {});
    const section = () => container.querySelector('section[aria-label="GOAT tools in Aside"]');
    const press = async (label: string) => {
      const button = [...(section()?.querySelectorAll("button") ?? [])].find((b) => (b.getAttribute("aria-label") ?? b.textContent) === label);
      await act(async () => button?.click());
    };
    const all = (label: string) => [...container.querySelectorAll("button")].filter((button) => button.textContent === label);
    const revoke = async () => (confirmDialogMock.mockResolvedValueOnce(true), act(async () => all("Revoke")[0]?.click()));
    expect(section()?.textContent).toContain("Aside has no entry for this GOAT");
    await press("Connect GOAT tools");
    const lines = [...(section()?.querySelectorAll("code") ?? [])].map((line) => line.textContent);
    expect(lines).toEqual(["goat", goatTools.address, "Authorization=Bearer ••••••••"]);
    expect(container.textContent).not.toContain(goatTools.key);
    await press("Copy: HTTP headers");
    expect(clipboard.text).toBe("Authorization=Bearer goat_mcp_secret");
    // The form stays when a look does not learn the name of the account, or not even which one it is.
    for (const account of ["u0", null]) {
      await tick({ account, keys: [{ ...key, isOwn: account !== null }] });
      expect([clipboard.text, section()?.textContent]).toEqual([expect.stringMatching(/secret$/), expect.stringContaining("account Team (u0).")]);
    }
    // Who leaves the page and comes back is told of the key before a new one is offered.
    view.cleanup();
    Object.assign(goatTools, { account: "Team (u0)", keys: [key] });
    ({ container } = view.mount(page));
    await act(async () => {});
    expect(section()?.textContent).toMatch(/A key is waiting for Aside to use it\. It ends at .*Make a new key$/);
    await press("Make a new key");
    // The form closes once Aside used the key, also when no entry is found.
    await tick({ state: "key_used", keys: [{ ...key, lastUsedAt: AT }] });
    expect([clipboard.text, section()?.querySelector("code"), section()?.textContent]).toEqual(["", null, expect.stringContaining("may be in another Aside account")]);
    goatTools.state = "missing";
    await revoke();
    await press("Connect GOAT tools");
    // A key for another account has no place here.
    await tick({ keys: [{ ...key, account: "provider:old", isOwn: false }] });
    expect([section()?.querySelector("code"), container.textContent]).toEqual([null, expect.stringContaining("Key from an earlier API token setup (old)")]);
    await press("Connect GOAT tools");
    goatTools.state = "key_used";
    await press("Cancel");
    expect(section()?.textContent).toContain("Aside already uses this key");
    expect(section()?.querySelector("code")).toBeNull();
    // It does not say that there is no entry, and offers a new connection only once the key is gone.
    expect(section()?.textContent).toContain("Aside has used this account's key for this GOAT.");
    expect(section()?.textContent).not.toMatch(/no entry|Connect GOAT tools/);
    goatTools.state = "missing";
    await revoke();
    expect(section()?.textContent).not.toContain("so it stays");
    await press("Connect GOAT tools");
    // An entry Aside has already only gets the new key.
    await tick({ state: "key_ends_soon", keys: [key] });
    expect([section()?.textContent, section()?.querySelectorAll("code").length]).toEqual([expect.stringContaining("Put the line below in place of the old one"), 1]);
    // Revoked in Details, the key is gone from the form and the clipboard.
    await press("Copy: HTTP headers");
    await revoke();
    expect([clipboard.text, section()?.querySelector("code")]).toEqual(["", null]);
    await press("Make a new key");
    // The entry is listed with the old key still, so that alone is no sign that it has the new one.
    await tick({ state: "connected", keys: [key] });
    await tick({ state: null, address: null });
    expect(section()?.textContent).toContain("Put the line below in place of the old one");
    // A look that takes longer than the time between two is not thrown away.
    Object.assign(goatTools, { state: "connected", keys: [{ ...key, lastUsedAt: AT }] });
    const slow = Promise.withResolvers<void>();
    const [before, answer] = [fetchSpy.mock.calls.length, fetchSpy.getMockImplementation()!];
    fetchSpy.mockImplementation(async () => slow.promise.then(() => reply(goatTools)));
    for (let passed = 0; passed < 4; passed++) await act(async () => vi.advanceTimersByTime(3_000));
    expect(fetchSpy.mock.calls.length).toBe(before + 1);
    await act(async () => (fetchSpy.mockImplementation(answer), slow.resolve()));
    await act(async () => window.dispatchEvent(new Event("focus")));
    expect(section()?.textContent).toContain("Connected. The tools are there from your next message.");
    expect(clipboard.text).toBe("");
    vi.useRealTimers();
    vi.unstubAllGlobals();
    goatTools.keys = [];
    await revoke();
    expect(fetchSpy).toHaveBeenCalledWith(expect.stringMatching(/goat-tools\/key\?.*id=k1&evenUsed=true$/), expect.objectContaining({ method: "DELETE" }));
    // A listed entry may have a key made by hand, so Details only offers a new one.
    expect([section(), all("Make a new key").length]).toEqual([null, 1]);
    fetchSpy.mockResolvedValueOnce(reply({}, 500));
    await act(async () => all("Make a new key")[0]?.click());
    expect(container.textContent).toContain("GOAT could not make a key.");
    await act(async () => all("Make a new key")[0]?.click());
    await vi.waitFor(() => expect(document.activeElement).toBe(section()?.parentElement));
    await press("Cancel");
    await toggleDiagnostics(container);
    expect(container.textContent).toContain("Local CLI");
    expect(container.textContent).toContain(
      "Set an API token above to inspect and revoke Remote Control folder grants.",
    );
  });

  it("recovers cleanly when closed mid-load and reopened with an AbortSignal-honoring fetch", async () => {
    let attempts = 0;
    serveAside((init) => {
      attempts += 1;
      if (attempts === 1) {
        return new Promise<Response>((_resolve, reject) => {
          init?.signal?.addEventListener("abort", () => reject(new DOMException("Aborted", "AbortError")));
        });
      }
      return report({
        folderGrants: [{ path: "/Users/dev/recovered" }],
        folderGrantsOmitted: 2,
        discoveryErrors: [{ scope: "profiles", kind: "signed_out", message: "Aside CLI is signed out." }],
      }, { onThisMachine: true });
    }, { state: "connected" });

    const { container } = mountDiagnostics("aside-abort");

    await toggleDiagnostics(container);
    expect(container.textContent).toContain("Reading Aside diagnostics");
    await toggleDiagnostics(container);
    await toggleDiagnostics(container);
    expect(attempts).toBe(2);
    expect(rowByLabel(container, "GOAT tools in Aside").textContent).toContain("GOAT's tools are listed");
    expect(container.querySelector('[data-aside-folder-grant="/Users/dev/recovered"]')).not.toBeNull();
    expect(container.querySelector("[data-aside-folder-grants-omitted]")?.textContent).toContain("2");
    expect(container.querySelector("[data-aside-discovery-errors]")?.textContent).toContain("profiles");
  });

  it("clears revoking state and removes grant even if post-revoke refresh fails with 504", async () => {
    let diagCalls = 0;
    serveAside(() => {
      diagCalls += 1;
      return diagCalls === 1
        ? report({ folderGrants: [{ path: "/Users/dev/a" }, { path: "/Users/dev/b" }] })
        : reply({ error: { message: "Gateway timeout" } }, 504);
    });

    const { container } = mountDiagnostics("aside-504");

    await toggleDiagnostics(container);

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
    serveAside(() => report({ folderGrantsOmitted: 3 }));

    const { container } = mountDiagnostics("aside-omitted-only");

    await toggleDiagnostics(container);

    expect(container.textContent).not.toContain("No granted folders.");
    expect(container.textContent).toContain("3 granted");
    expect(container.querySelector("[data-aside-folder-grants-omitted]")?.textContent).toContain("3");
  });
});
