// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import {
  __resetHostedWorkspaceStoreForTests,
  buildFakeHostedSnapshot,
} from "../hosted/hostedRuntime.ts";
import { RemoteMcpConnectBand } from "./RemoteMcpConnectBand.tsx";
import {
  __resetRemoteMcpStoreForTests,
  buildFakeRemoteMcpStatus,
  buildMcpClientJsonSnippet,
  type RemoteMcpStoreSnapshot,
} from "./remoteMcpClient.ts";

vi.mock("../surfaces.ts", async (importOriginal) => {
  const actual = await importOriginal<Record<string, unknown>>();
  return {
    ...actual,
    confirmDialog: vi.fn(async () => true),
  };
});

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const HOST_CONFIG = { baseUrl: "http://127.0.0.1:43120", token: "host-test-token" };
const cleanups: Array<() => void> = [];

beforeEach(() => {
  __resetRemoteMcpStoreForTests({ config: null });
  __resetHostedWorkspaceStoreForTests();
  setWebLocaleForTest("en");
});

afterEach(() => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  __resetRemoteMcpStoreForTests({ config: null });
  __resetHostedWorkspaceStoreForTests();
  document.body.innerHTML = "";
  setWebLocaleForTest(null);
  vi.restoreAllMocks();
});

function mountNode(node: React.ReactElement): { readonly container: HTMLDivElement } {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root: Root = createRoot(container);
  cleanups.push(() => {
    act(() => root.unmount());
    container.remove();
  });
  act(() => {
    root.render(node);
  });
  return { container };
}

function makeSnap(variant: "off" | "active"): RemoteMcpStoreSnapshot {
  return {
    phase: "ready",
    data: buildFakeRemoteMcpStatus(variant),
    error: null,
    saving: false,
    fakeMode: false,
  };
}

describe("RemoteMcpConnectBand (M5 Band 3)", () => {
  it("renders default OFF state with always-visible TLS-vs-E2EE disclosure", () => {
    const { container } = mountNode(<RemoteMcpConnectBand statusOverride={makeSnap("off")} />);
    const toggle = container.querySelector<HTMLButtonElement>("[data-remote-mcp-switch]");
    expect(toggle?.getAttribute("aria-checked")).toBe("false");
    const disclosure = container.querySelector("[data-remote-mcp-tls-note]");
    expect(disclosure?.textContent).toContain("HTTPS TLS");
    expect(disclosure?.textContent).toContain("not end-to-end encrypted");
    expect(container.querySelector("[data-remote-mcp-endpoint]")).toBeNull();
  });

  it("renders active state with endpoint URL, 3-level scope radiogroup, and active grants", () => {
    const { container } = mountNode(<RemoteMcpConnectBand statusOverride={makeSnap("active")} />);
    const toggle = container.querySelector<HTMLButtonElement>("[data-remote-mcp-switch]");
    expect(toggle?.getAttribute("aria-checked")).toBe("true");
    expect(container.querySelector("[data-remote-mcp-endpoint]")?.textContent).toContain("https://mcp.trygoat.ai/m/");
    expect(container.querySelectorAll('[role="radio"]').length).toBe(3);
    expect(container.querySelector('[data-remote-mcp-scope="mcp:read"]')?.getAttribute("aria-checked")).toBe("true");
    expect(container.querySelector('[data-remote-mcp-scope="mcp:read mcp:act"]')).not.toBeNull();
    expect(container.querySelector('[data-remote-mcp-scope="mcp:full"]')).not.toBeNull();
    expect(container.querySelectorAll("[data-remote-mcp-grant-row]").length).toBe(2);
  });

  it("requires explicit confirmation checkbox before minting a Full Autonomous token", async () => {
    const fetchMock = vi.fn(async (_input: RequestInfo | URL, _init?: RequestInit) =>
      new Response(
        JSON.stringify({
          grant: {
            grantId: "g-full",
            nodeId: "node-mbp-hub",
            label: "Auto Runner",
            scope: "mcp:full",
            tokenPrefix: "g2mcp_full",
            createdAtMs: Date.now(),
            expiresAtMs: Date.now() + 30 * 86_400_000,
            lastSeenAtMs: null,
            callCount: 0,
          },
          token: "g2mcp_full_secret_123",
        }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      ),
    );
    __resetRemoteMcpStoreForTests({ config: HOST_CONFIG, fetchImpl: fetchMock, snapshot: makeSnap("active") });

    const { container } = mountNode(<RemoteMcpConnectBand statusOverride={makeSnap("active")} />);
    const fullRadio = container.querySelector<HTMLButtonElement>('[data-remote-mcp-scope="mcp:full"]');
    expect(fullRadio).not.toBeNull();

    await act(async () => {
      fullRadio?.click();
    });
    expect(container.querySelector("[data-remote-mcp-full-caution]")).not.toBeNull();

    // Fill label, verify create button stays disabled until confirmAutonomous checkbox is checked.
    const input = container.querySelector<HTMLInputElement>("[data-remote-mcp-label-input]");
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
      setter?.call(input, "Auto Runner");
      input?.dispatchEvent(new Event("input", { bubbles: true }));
    });
    const submitBtn = container.querySelector<HTMLButtonElement>("[data-remote-mcp-create-btn]");
    expect(submitBtn?.disabled).toBe(true);
    expect(
      fetchMock.mock.calls.some(([url]) => String(url).endsWith("/api/fleet/remote-mcp/grants")),
    ).toBe(false);

    // Check confirmation box -> button enables -> submit sends confirmAutonomous: true.
    const checkbox = container.querySelector<HTMLInputElement>("[data-remote-mcp-confirm-full]");
    expect(checkbox).not.toBeNull();
    await act(async () => {
      checkbox?.click();
    });
    expect(submitBtn?.disabled).toBe(false);

    const form = container.querySelector<HTMLFormElement>("[data-remote-mcp-mint-form]");
    await act(async () => {
      form?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    });

    const postCall = fetchMock.mock.calls.find(([url]) => String(url).endsWith("/api/fleet/remote-mcp/grants"));
    expect(postCall).toBeDefined();
    expect(postCall?.[1]?.method).toBe("POST");
    expect(JSON.parse(String(postCall?.[1]?.body))).toMatchObject({
      label: "Auto Runner",
      scope: "mcp:full",
      confirmAutonomous: true,
    });
  });

  it("mints a 1-time g2mcp_ token and clears it completely from DOM on Done", async () => {
    const mintedToken = "g2mcp_live_secret_token_99999";
    const fetchMock = vi.fn(async (_input: RequestInfo | URL, _init?: RequestInit) =>
      new Response(
        JSON.stringify({
          grant: {
            grantId: "g-new",
            nodeId: "node-mbp-hub",
            label: "Claude Web Work",
            scope: "mcp:read",
            tokenPrefix: "g2mcp_live",
            createdAtMs: Date.now(),
            expiresAtMs: Date.now() + 90 * 86_400_000,
            lastSeenAtMs: null,
            callCount: 0,
          },
          token: mintedToken,
        }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      ),
    );
    __resetRemoteMcpStoreForTests({ config: HOST_CONFIG, fetchImpl: fetchMock, snapshot: makeSnap("active") });

    const { container } = mountNode(<RemoteMcpConnectBand statusOverride={makeSnap("active")} />);
    const input = container.querySelector<HTMLInputElement>("[data-remote-mcp-label-input]");
    const form = container.querySelector<HTMLFormElement>("[data-remote-mcp-mint-form]");
    expect(input).not.toBeNull();
    expect(form).not.toBeNull();

    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
      setter?.call(input, "Claude Web Work");
      input?.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => {
      form?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    });

    expect(fetchMock).toHaveBeenCalled();
    const reveal = container.querySelector("[data-remote-mcp-token-reveal]");
    expect(reveal?.textContent).toContain(mintedToken);
    expect(container.querySelector("[data-remote-mcp-copy-bearer]")).not.toBeNull();
    expect(container.querySelector("[data-remote-mcp-copy-json]")).not.toBeNull();

    const doneBtn = container.querySelector<HTMLButtonElement>("[data-remote-mcp-reveal-done]");
    await act(async () => {
      doneBtn?.click();
    });
    expect(container.querySelector("[data-remote-mcp-token-reveal]")).toBeNull();
    expect(container.textContent).not.toContain(mintedToken);
  });

  it("shows a refused token request in the interface language, in the form too", async () => {
    setWebLocaleForTest("ko");
    const fetchMock = vi.fn(async () => new Response("", { status: 500 }));
    __resetRemoteMcpStoreForTests({ config: HOST_CONFIG, fetchImpl: fetchMock, snapshot: makeSnap("active") });

    const { container } = mountNode(<RemoteMcpConnectBand statusOverride={makeSnap("active")} />);
    const input = container.querySelector<HTMLInputElement>("[data-remote-mcp-label-input]");
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
      setter?.call(input, "Claude Web Work");
      input?.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => {
      container
        .querySelector<HTMLFormElement>("[data-remote-mcp-mint-form]")
        ?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    });

    expect(fetchMock).toHaveBeenCalled();
    expect(container.querySelector("[data-remote-mcp-form-error]")?.textContent).toBe(
      "원격 MCP 요청에 실패했습니다 (HTTP 500).",
    );
  });

  it("locks all mutating controls when viewing from a remote browser session", () => {
    const { container } = mountNode(
      <RemoteMcpConnectBand statusOverride={makeSnap("active")} isRemoteSession />,
    );
    expect(container.querySelector("[data-remote-mcp-locked]")).not.toBeNull();
    expect(container.querySelector<HTMLButtonElement>("[data-remote-mcp-switch]")?.disabled).toBe(true);
    expect(container.querySelector<HTMLButtonElement>("[data-remote-mcp-create-btn]")?.disabled).toBe(true);
    expect(container.querySelector<HTMLButtonElement>("[data-remote-mcp-revoke-all]")?.disabled).toBe(true);
  });

  it("auto-locks all mutating controls when hosted workspace store is active without explicit prop", () => {
    __resetHostedWorkspaceStoreForTests(buildFakeHostedSnapshot("hosted-workspace"));
    const { container } = mountNode(<RemoteMcpConnectBand statusOverride={makeSnap("active")} />);
    expect(container.querySelector("[data-remote-mcp-locked]")).not.toBeNull();
    expect(container.querySelector<HTMLButtonElement>("[data-remote-mcp-switch]")?.disabled).toBe(true);
    expect(container.querySelector<HTMLButtonElement>("[data-remote-mcp-create-btn]")?.disabled).toBe(true);
    expect(container.querySelector<HTMLButtonElement>("[data-remote-mcp-revoke-all]")?.disabled).toBe(true);
  });

  it("invokes revoke and disconnect-revoke-all endpoints cleanly", async () => {
    const fetchMock = vi.fn(async (_input: RequestInfo | URL, _init?: RequestInit) =>
      new Response(JSON.stringify(buildFakeRemoteMcpStatus("off")), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      }),
    );
    __resetRemoteMcpStoreForTests({ config: HOST_CONFIG, fetchImpl: fetchMock, snapshot: makeSnap("active") });

    const { container } = mountNode(<RemoteMcpConnectBand statusOverride={makeSnap("active")} />);
    const revokeBtn = container.querySelector<HTMLButtonElement>("[data-remote-mcp-revoke]");
    expect(revokeBtn).not.toBeNull();
    await act(async () => {
      revokeBtn?.click();
    });
    expect(fetchMock.mock.calls.some(([url]) => String(url).endsWith("/api/fleet/remote-mcp/revoke"))).toBe(true);

    const revokeAllBtn = container.querySelector<HTMLButtonElement>("[data-remote-mcp-revoke-all]");
    await act(async () => {
      revokeAllBtn?.click();
    });
    expect(fetchMock.mock.calls.some(([url]) => String(url).endsWith("/api/fleet/remote-mcp/revoke-all"))).toBe(true);
  });

  it("builds valid MCP JSON snippet and renders natural Korean copy with zero em-dashes", () => {
    const snippet = buildMcpClientJsonSnippet("https://mcp.trygoat.ai/m/node-1/mcp", "g2mcp_abc");
    const parsed = JSON.parse(snippet) as { mcpServers: { goat2: { url: string; headers: { Authorization: string } } } };
    expect(parsed.mcpServers.goat2.url).toBe("https://mcp.trygoat.ai/m/node-1/mcp");
    expect(parsed.mcpServers.goat2.headers.Authorization).toBe("Bearer g2mcp_abc");

    setWebLocaleForTest("ko");
    const { container } = mountNode(<RemoteMcpConnectBand statusOverride={makeSnap("active")} />);
    expect(container.textContent).toContain("원격 MCP 연결");
    expect(container.textContent).not.toMatch(/[—–]/);
  });
});
