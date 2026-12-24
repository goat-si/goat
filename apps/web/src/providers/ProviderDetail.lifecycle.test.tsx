// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { requestSignInReconcile } from "../auth/signInReconcile.ts";
import { demoProviderEntries } from "../host/fakeProviders.ts";
import { ProvidersProvider } from "./context.tsx";
import type { HostProviderPort } from "./hostProviderPort.ts";
import { ProviderDetail } from "./ProviderDetail.tsx";
import type { ServerProviderEntry } from "./wire.ts";

const confirmDialogMock = vi.fn<(message: string, options?: unknown) => Promise<boolean>>();
const toastMock = vi.fn<(type: string, title: string, description?: string) => void>();

vi.mock("../surfaces.ts", () => ({
  confirmDialog: (message: string, options?: unknown) => confirmDialogMock(message, options),
  projectSettingsToast: (type: string, title: string, description?: string) => toastMock(type, title, description),
}));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const NOW = Date.parse("2026-11-30T12:00:00.000Z");
const AT = "2026-11-30T11:55:00.000Z";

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
  confirmDialogMock.mockReset();
  toastMock.mockReset();
});

function makePort(
  callImpl: (method: string, payload: unknown) => Promise<unknown> = async () => ({}),
): HostProviderPort {
  return {
    subscribe: () => () => {},
    onRefused: () => () => {},
    watchState: () => () => {},
    call: callImpl as HostProviderPort["call"],
  } as unknown as HostProviderPort;
}

function mountDetail(
  entry: ServerProviderEntry,
  port: HostProviderPort,
  options?: { openDetails?: boolean; onDeleted?: (instanceId: string) => void },
) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  activeHost = container;
  activeRoot = root;
  act(() => {
    root.render(
      <ProvidersProvider port={port}>
        <ProviderDetail
          entry={entry}
          now={NOW}
          onKeptOff={() => {}}
          onRemoved={() => {}}
          {...(options?.onDeleted ? { onDeleted: options.onDeleted } : {})}
          onSelect={() => {}}
        />
      </ProvidersProvider>,
    );
  });
  if (options?.openDetails) {
    const detailsButton = Array.from(container.querySelectorAll("button")).find((btn) =>
      btn.textContent?.includes("Details"),
    )!;
    act(() => {
      detailsButton.click();
    });
  }
  return container;
}

function baseEntry(instanceId: string): ServerProviderEntry {
  return demoProviderEntries(AT).find((entry) => entry.instanceId === instanceId)!;
}

describe("ProviderDetail CLI lifecycle & contract-backed states (U-28)", () => {
  it("Refresh models sends server.refreshProviders with { instanceId, refreshModels: true } and surfaces errors", async () => {
    const call = vi.fn().mockResolvedValueOnce({ providers: [] }).mockRejectedValueOnce(new Error("Catalog refresh failed"));
    const codex = baseEntry("codex");
    const container = mountDetail(codex, makePort(call));

    const refreshBtn = container.querySelector<HTMLButtonElement>('[data-provider-action="refresh-models"]');
    expect(refreshBtn).not.toBeNull();
    expect(refreshBtn!.textContent).toBe("Refresh models");

    await act(async () => {
      refreshBtn!.click();
      await Promise.resolve();
    });

    expect(call).toHaveBeenCalledWith("server.refreshProviders", {
      instanceId: "codex",
      refreshModels: true,
    });

    await act(async () => {
      refreshBtn!.click();
      await Promise.resolve();
    });

    expect(container.textContent).toContain("Catalog refresh failed");
  });

  it("hides Refresh models when provider is disabled or not installed", () => {
    const call = vi.fn().mockResolvedValue({});
    const codexDisabled: ServerProviderEntry = { ...baseEntry("codex"), enabled: false };
    const domDisabled = mountDetail(codexDisabled, makePort(call));
    expect(domDisabled.querySelector('[data-provider-action="refresh-models"]')).toBeNull();

    act(() => activeRoot!.unmount());
    activeRoot = null;
    activeHost!.remove();
    activeHost = null;

    const notInstalled: ServerProviderEntry = {
      ...baseEntry("grok"),
      enabled: true,
      probe: { ...baseEntry("grok").probe, installed: false },
    };
    const domNotInstalled = mountDetail(notInstalled, makePort(call));
    expect(domNotInstalled.querySelector('[data-provider-action="refresh-models"]')).toBeNull();
  });

  it("runs Update CLI and Reinstall through the installer in Details when the machine can install the provider", async () => {
    const call = vi.fn().mockResolvedValue({});
    const codex: ServerProviderEntry = {
      ...baseEntry("codex"),
      setup: { canAuthenticate: true, canInstall: true },
    };
    const container = mountDetail(codex, makePort(call), { openDetails: true });

    expect(container.textContent).not.toContain("GOAT cannot update this provider's CLI.");
    const updateBtn = container.querySelector<HTMLButtonElement>('[data-provider-action="update-cli"]');
    expect(updateBtn).not.toBeNull();
    expect(updateBtn!.textContent).toBe("Update CLI");
    await act(async () => {
      updateBtn!.click();
      await Promise.resolve();
    });
    expect(call).toHaveBeenCalledWith("server.updateProvider", { instanceId: "codex", provider: "codex" });
    call.mockClear();

    const reinstallBtn = container.querySelector<HTMLButtonElement>('[data-provider-action="reinstall"]');
    expect(reinstallBtn).not.toBeNull();
    expect(reinstallBtn!.textContent).toBe("Reinstall");

    await act(async () => {
      reinstallBtn!.click();
      await Promise.resolve();
    });

    expect(call).toHaveBeenCalledTimes(1);
    expect(call).toHaveBeenCalledWith("providerInstall.start", { instanceId: "codex" });
  });

  it("hides Reinstall while an install is already running or when setup.canInstall is false", () => {
    const call = vi.fn().mockResolvedValue({});
    const installingCodex: ServerProviderEntry = {
      ...baseEntry("codex"),
      setup: { canAuthenticate: true, canInstall: true },
      install: {
        driver: "codex",
        operationId: "op-1",
        phase: "downloading",
        downloadedBytes: 50,
        totalBytes: 100,
        version: "0.168.0",
        installedVersion: "0.167.0",
        canRemove: false,
        message: null,
      },
    };
    const domInstalling = mountDetail(installingCodex, makePort(call), { openDetails: true });
    expect(domInstalling.querySelector('[data-provider-action="reinstall"]')).toBeNull();
    expect(domInstalling.querySelector('[data-provider-action="update-cli"]')).toBeNull();
    expect(domInstalling.querySelector("button[disabled][aria-disabled]")).toBeNull();
  });

  it("says where to update a CLI GOAT cannot update, with no dead button", () => {
    const call = vi.fn().mockResolvedValue({});
    const grok: ServerProviderEntry = { ...baseEntry("grok"), setup: { canAuthenticate: true, canInstall: false } };
    const dom = mountDetail(grok, makePort(call), { openDetails: true });
    expect(dom.querySelector('[data-provider-action="update-cli"]')).toBeNull();
    expect(dom.textContent).toContain("GOAT cannot update this provider's CLI. Update it the way it was installed.");
  });

  it("deletes a registry agent, then asks the host to uninstall its downloaded binary (GOAT 1), warning when that fails", async () => {
    confirmDialogMock.mockResolvedValue(true);
    const call = vi.fn().mockResolvedValue({});
    const onDeleted = vi.fn<(instanceId: string) => void>();
    const kimi = baseEntry("acp-kimi-code");
    const container = mountDetail(kimi, makePort(call), { openDetails: true, onDeleted });
    expect(container.textContent).not.toContain("Uninstall binary");
    expect(container.querySelector('[data-provider-action="remove-cli"]')).toBeNull();

    const deleteAgentBtn = container.querySelector<HTMLButtonElement>('[data-provider-action="delete"]');
    expect(deleteAgentBtn!.textContent).toBe("Delete agent");
    await act(async () => {
      deleteAgentBtn!.click();
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(confirmDialogMock).toHaveBeenCalledTimes(1);
    expect(call.mock.calls.map(([method]) => method)).toEqual(["goat2.deleteProviderInstance", "server.uninstallAcpRegistryManagedBinary"]);
    expect(call).toHaveBeenCalledWith("goat2.deleteProviderInstance", { instanceId: "acp-kimi-code" });
    expect(call).toHaveBeenCalledWith("server.uninstallAcpRegistryManagedBinary", { agentId: kimi.acpAgentId });
    expect(onDeleted).toHaveBeenCalledWith("acp-kimi-code");
    expect(toastMock).not.toHaveBeenCalled();

    act(() => activeRoot!.unmount());
    activeRoot = null;
    activeHost!.remove();
    activeHost = null;

    const failing = vi.fn().mockImplementation(async (method: string) => {
      if (method === "server.uninstallAcpRegistryManagedBinary") throw new Error("disk is read-only");
      return {};
    });
    const dom = mountDetail(kimi, makePort(failing), { onDeleted });
    await act(async () => {
      dom.querySelector<HTMLButtonElement>('[data-provider-action="delete"]')!.click();
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(toastMock).toHaveBeenCalledWith("warning", "Agent deleted, but its downloaded program is still on this machine.", "disk is read-only");
    expect(onDeleted).toHaveBeenCalledTimes(2);
  });

  it("offers Remove CLI only for a CLI the host installed itself (install.canRemove) and removes it after confirming", async () => {
    const call = vi.fn().mockResolvedValue({});
    const unmanagedDom = mountDetail(baseEntry("codex"), makePort(call), { openDetails: true });
    expect(unmanagedDom.querySelector('[data-provider-action="remove-cli"]')).toBeNull();

    act(() => activeRoot!.unmount());
    activeRoot = null;
    activeHost!.remove();
    activeHost = null;

    const managedCodex: ServerProviderEntry = {
      ...baseEntry("codex"),
      install: {
        driver: "codex",
        operationId: null,
        phase: "idle",
        downloadedBytes: 0,
        totalBytes: null,
        version: null,
        installedVersion: "0.167.0",
        source: "managed",
        canRemove: true,
        message: null,
      },
    };
    const dom = mountDetail(managedCodex, makePort(call), { openDetails: true });
    const removeBtn = dom.querySelector<HTMLButtonElement>('[data-provider-action="remove-cli"]');
    expect(removeBtn).not.toBeNull();
    expect(removeBtn!.textContent).toBe("Remove CLI");
    expect(removeBtn!.disabled).toBe(false);
    expect(dom.textContent).toContain("GOAT installed this CLI with npm on this machine.");

    confirmDialogMock.mockResolvedValueOnce(false);
    await act(async () => {
      removeBtn!.click();
      await Promise.resolve();
    });
    expect(call).not.toHaveBeenCalledWith("providerInstall.remove", expect.anything());

    confirmDialogMock.mockResolvedValueOnce(true);
    await act(async () => {
      removeBtn!.click();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(confirmDialogMock.mock.calls.at(-1)![0]).toContain("Remove the Codex CLI from this machine?");
    expect(call).toHaveBeenCalledWith("providerInstall.remove", { instanceId: "codex" });

    act(() => activeRoot!.unmount());
    activeRoot = null;
    activeHost!.remove();
    activeHost = null;

    // A managed source the host does not offer to remove (canRemove false) shows nothing.
    const notRemovable: ServerProviderEntry = { ...managedCodex, install: { ...managedCodex.install!, canRemove: false } };
    expect(mountDetail(notRemovable, makePort(call), { openDetails: true }).querySelector('[data-provider-action="remove-cli"]')).toBeNull();
  });

  it("finishes a waiting browser sign-in that acceptsCallback with the pasted address", async () => {
    const call = vi.fn().mockResolvedValue({});
    const antigravity = baseEntry("antigravity");
    const waitingEntry: ServerProviderEntry = {
      ...antigravity,
      authFlow: {
        instanceId: "antigravity",
        phase: "waiting",
        flowId: "flow-1",
        authorizationUrl: "https://accounts.google.com/o/oauth2/v2/auth",
        expiresAt: null,
        message: null,
        interaction: {
          type: "browser",
          id: "step-1",
          url: "https://accounts.google.com/o/oauth2/v2/auth",
          requiresConsent: false,
          acceptsCallback: true,
        },
      },
    };
    const dom = mountDetail(waitingEntry, makePort(call));
    const pasteArea = dom.querySelector<HTMLDivElement>("[data-provider-callback]");
    expect(pasteArea).not.toBeNull();
    expect(pasteArea!.textContent).toContain("copy the whole address it shows and paste it here");
    const finish = dom.querySelector<HTMLButtonElement>('[data-provider-action="complete-sign-in"]')!;
    expect(finish.disabled).toBe(true);
    const input = pasteArea!.querySelector<HTMLInputElement>("input")!;
    expect(input.type).toBe("password");
    const callbackUrl = "http://localhost:51121/oauth-callback?code=c1&state=s1";
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
      setter.call(input, callbackUrl);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => {
      dom.querySelector<HTMLButtonElement>('[data-provider-action="complete-sign-in"]')!.click();
      await Promise.resolve();
    });
    expect(call).toHaveBeenCalledWith("providerAuth.complete", { instanceId: "antigravity", flowId: "flow-1", callbackUrl });
    // The address (it holds the sign-in code) is not kept in the field.
    expect(input.value).toBe("");

    act(() => activeRoot!.unmount());
    activeRoot = null;
    activeHost!.remove();
    activeHost = null;

    const verifyingEntry: ServerProviderEntry = {
      ...waitingEntry,
      authFlow: {
        ...waitingEntry.authFlow!,
        phase: "verifying",
      },
    };
    const verifyingDom = mountDetail(verifyingEntry, makePort(call));
    expect(verifyingDom.querySelector("[data-provider-callback]")).toBeNull();
  });

  it("refreshes a recently started provider on focus and throttles repeat focus", async () => {
    const base = demoProviderEntries(AT).find((item) => item.setup?.canAuthenticate !== false && item.probe.installed)!;
    const entry: ServerProviderEntry = { ...base, instanceId: "focus-provider", probe: { ...base.probe, auth: { status: "unknown" } } };
    const call = vi.fn(async (method: string) => method === "providerAuth.start" ? { flowId: "started" } : {});
    const dom = mountDetail(entry, makePort(call));
    const button = Array.from(dom.querySelectorAll("button")).find((b) => b.textContent?.trim() === "Sign in")!;
    await act(async () => { button.click(); await Promise.resolve(); });
    window.dispatchEvent(new Event("focus"));
    await vi.waitFor(() => expect(call).toHaveBeenCalledWith("server.refreshProviders", { instanceId: "focus-provider" }));
    window.dispatchEvent(new Event("focus"));
    // discipline-allow: test-fixed-sleep negative window over the coordinator's in-memory 150 ms debounce: no second probe may follow.
    await new Promise((resolve) => setTimeout(resolve, 250));
    expect(call.mock.calls.filter(([method]) => method === "server.refreshProviders")).toHaveLength(1);
  });

  it("does not probe while a sign-in flow is running, even on an explicit request", async () => {
    const base = demoProviderEntries(AT).find((item) => item.setup?.canAuthenticate !== false && item.probe.installed)!;
    const entry: ServerProviderEntry = { ...base, instanceId: "running-provider", probe: { ...base.probe, auth: { status: "unknown" } }, authFlow: { instanceId: "running-provider", phase: "waiting", flowId: "flow", authorizationUrl: null, expiresAt: null, message: null } };
    const call = vi.fn().mockResolvedValue({});
    mountDetail(entry, makePort(call));
    requestSignInReconcile("provider");
    // discipline-allow: test-fixed-sleep negative window over the coordinator's in-memory 150 ms debounce: no probe may follow.
    await new Promise((resolve) => setTimeout(resolve, 250));
    expect(call).not.toHaveBeenCalledWith("server.refreshProviders", expect.anything());
  });

  it("shows confirming and failed flows without a misleading sign-in action", () => {
    const base = demoProviderEntries(AT).find((item) => item.setup?.canAuthenticate !== false && item.probe.installed)!;
    const entry: ServerProviderEntry = {
      ...base,
      // What the host publishes with a finished sign-in: the re-probe is still running.
      probe: { ...base.probe, status: "warning", message: "Checking status…", auth: { status: "unknown" } },
      authFlow: { instanceId: base.instanceId, phase: "succeeded", flowId: "flow-1", authorizationUrl: null, expiresAt: null, message: null },
    };
    const dom = mountDetail(entry, makePort());
    expect(dom.querySelector('[role="status"]')?.textContent).toContain("Signed in. Loading your account");
    expect(Array.from(dom.querySelectorAll("button")).some((b) => b.textContent?.trim() === "Sign in")).toBe(false);
    act(() => activeRoot!.unmount()); activeRoot = null; activeHost!.remove(); activeHost = null;
    const failed = mountDetail({ ...entry, authFlow: { ...entry.authFlow!, phase: "failed", message: "Provider declined" } }, makePort());
    expect(failed.textContent).toContain("Sign-in didn’t finish");
    expect(failed.textContent).toContain("Provider declined");
    expect(Array.from(failed.querySelectorAll("button")).some((b) => b.textContent?.trim() === "Try again")).toBe(true);
  });

  it("never stays on confirming once the re-probe has answered", () => {
    const base = demoProviderEntries(AT).find((item) => item.setup?.canAuthenticate !== false && item.probe.installed)!;
    const succeeded = { instanceId: base.instanceId, phase: "succeeded" as const, flowId: "flow-1", authorizationUrl: null, expiresAt: null, message: null };
    const { message: _checking, ...done } = base.probe;
    // The probe then reports the provider signed out: the person can sign in again.
    const signedOut = mountDetail({ ...base, probe: { ...done, status: "ready", auth: { status: "unauthenticated" } }, authFlow: succeeded }, makePort());
    expect(signedOut.textContent).not.toContain("Signed in. Loading your account");
    expect(Array.from(signedOut.querySelectorAll("button")).some((b) => b.textContent?.trim() === "Sign in")).toBe(true);
    act(() => activeRoot!.unmount()); activeRoot = null; activeHost!.remove(); activeHost = null;
    // A probe that cannot tell the account: the finished sign-in shows as signed in, not as loading forever.
    const unknown = mountDetail({ ...base, probe: { ...done, status: "ready", auth: { status: "unknown" } }, authFlow: succeeded }, makePort());
    expect(unknown.textContent).not.toContain("Signed in. Loading your account");
    expect(unknown.textContent).toContain("Signed in");
  });

  it("keeps the Sign in button visible for installed Antigravity when auth status is unknown", () => {
    const call = vi.fn().mockResolvedValue({});
    const antigravity = baseEntry("antigravity");
    const unknownEntry: ServerProviderEntry = {
      ...antigravity,
      probe: {
        ...antigravity.probe,
        installed: true,
        status: "warning",
        message: "Antigravity is installed. Google account access is not checked yet.",
        auth: {
          status: "unknown",
        },
      },
    };
    const dom = mountDetail(unknownEntry, makePort(call));
    const buttons = Array.from(dom.querySelectorAll("button")).map((b) => b.textContent?.trim());
    expect(buttons).toContain("Sign in");
    expect(dom.textContent).not.toContain("Uses its own sign-in");

    act(() => activeRoot!.unmount());
    activeRoot = null;
    activeHost!.remove();
    activeHost = null;

    const erroredEntry: ServerProviderEntry = {
      ...unknownEntry,
      probe: {
        ...unknownEntry.probe,
        status: "error",
        message: "API key required.",
      },
    };
    const erroredDom = mountDetail(erroredEntry, makePort(call));
    const erroredButtons = Array.from(erroredDom.querySelectorAll("button")).map((b) => b.textContent?.trim());
    expect(erroredButtons).not.toContain("Sign in");
  });
});

describe("ProviderDetail browser sign-in with a terminal fallback (Claude)", () => {
  const LINK = "https://claude.com/cai/oauth/authorize?code=true&redirect_uri=http%3A%2F%2Flocalhost%3A54545%2Fcallback";
  const MANUAL = "https://claude.com/cai/oauth/authorize?code=true&redirect_uri=https%3A%2F%2Fplatform.claude.com%2Foauth%2Fcode%2Fcallback";
  // What Claude Code prints: an OSC 8 hyperlink to the manual page, then the prompt.
  const PRINTED = `If the browser didn't open, visit: \u001b]8;;${MANUAL}\u0007${MANUAL}\u001b]8;;\u0007\r\nPaste code here if prompted > `;
  const terminalFlow = (authorizationUrl: string | null): ServerProviderEntry => ({
    ...baseEntry("claudeAgent"),
    authFlow: {
      instanceId: "claudeAgent",
      phase: "waiting",
      flowId: "claude-auth-1",
      authorizationUrl,
      expiresAt: null,
      message: "Complete sign-in to continue.",
      interaction: { type: "terminal", id: "terminal", output: PRINTED, outputOffset: PRINTED.length },
    },
  });

  it("offers the sign-in page as buttons and keeps the terminal for a pasted code", async () => {
    const call = vi.fn().mockResolvedValue({});
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    const dom = mountDetail(terminalFlow(LINK), makePort(call));
    const buttons = Array.from(dom.querySelectorAll("button"));
    const labels = buttons.map((b) => b.textContent?.trim());
    expect(dom.textContent).toContain("Finish signing in in your browser.");
    expect(dom.textContent).not.toContain("Finish signing in in the provider’s terminal.");
    expect(labels).toEqual(expect.arrayContaining(["Open browser", "Copy sign-in link", "Send", "Cancel"]));
    expect(dom.textContent).toContain("If the page shows a code instead of finishing, or this window is on another device, open the link below and paste the code here.");
    expect(dom.textContent).toContain("Paste code here if prompted >");
    expect(dom.textContent).not.toContain("\u001b");
    // The printed manual link is a usable link (a browser on another device opens it and gets a code to paste).
    const open = vi.spyOn(window, "open").mockReturnValue(null);
    const manual = Array.from(dom.querySelectorAll("pre a")) as HTMLAnchorElement[];
    expect(manual.map((a) => a.textContent)).toEqual([MANUAL]);
    await act(async () => manual[0]!.click());
    expect(open).toHaveBeenCalledWith(MANUAL, "_blank", "noopener,noreferrer");
    open.mockRestore();
    await act(async () => {
      buttons.find((b) => b.textContent?.trim() === "Copy sign-in link")!.click();
    });
    expect(writeText).toHaveBeenCalledWith(LINK);
    const input = dom.querySelector<HTMLInputElement>('input[type="password"]')!;
    expect(input).not.toBeNull();
    await act(async () => {
      const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!;
      setter.call(input, "pasted-code");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => {
      buttons.find((b) => b.textContent?.trim() === "Send")!.click();
    });
    expect(call).toHaveBeenCalledWith("providerAuth.respond", {
      instanceId: "claudeAgent",
      flowId: "claude-auth-1",
      interactionId: "terminal",
      response: { type: "terminal", data: "pasted-code\r" },
    });
  });

  it("stays a terminal step when no sign-in page is known", () => {
    const dom = mountDetail(terminalFlow(null), makePort(vi.fn().mockResolvedValue({})));
    const labels = Array.from(dom.querySelectorAll("button")).map((b) => b.textContent?.trim());
    expect(dom.textContent).toContain("Finish signing in in the provider’s terminal.");
    expect(labels).not.toContain("Open browser");
    expect(labels).toEqual(expect.arrayContaining(["Send", "Cancel"]));
  });

  it("shows Antigravity agy CLI login sync toggle, honest note, and Change account for the default instance", async () => {
    const call = vi.fn().mockResolvedValue({});
    const agy: ServerProviderEntry = {
      ...baseEntry("antigravity"),
      enabled: true,
      config: ["useSystemLogin"],
      probe: {
        ...baseEntry("antigravity").probe,
        installed: true,
        status: "ready",
        auth: {
          status: "authenticated",
          type: "oauth-personal",
          label: "Google AI Pro",
          email: "alice@example.com",
          canLogout: true,
        },
      },
    };
    const dom = mountDetail(agy, makePort(call), { openDetails: true });
    expect(dom.textContent).toContain("a•••@example.com · Google AI Pro");
    expect(dom.textContent).toContain("Shared with your system agy CLI login.");
    expect(dom.textContent).toContain("The Antigravity desktop app uses a separate sign-in.");
    expect(dom.textContent).toContain("Change account");

    const toggle = dom.querySelector<HTMLButtonElement>('button[role="switch"][aria-label="Sync with system agy CLI login"]');
    expect(toggle).not.toBeNull();
    expect(toggle!.getAttribute("aria-checked")).toBe("true");
    await act(async () => {
      toggle!.click();
      await Promise.resolve();
    });
    expect(call).toHaveBeenCalledWith(
      "goat2.setProviderInstance",
      expect.objectContaining({
        instanceId: "antigravity",
        driver: "antigravity",
        config: { useSystemLogin: "false" },
      }),
    );

    // Added Antigravity account hides the system-CLI sync toggle and isolated note.
    act(() => activeRoot!.unmount());
    activeRoot = null;
    activeHost!.remove();
    activeHost = null;
    const extraAgy: ServerProviderEntry = { ...agy, instanceId: "antigravity-2", config: [] };
    const extraDom = mountDetail(extraAgy, makePort(call), { openDetails: true });
    expect(extraDom.querySelector('button[role="switch"][aria-label="Sync with system agy CLI login"]')).toBeNull();
    expect(extraDom.textContent).not.toContain("Shared with your system agy CLI login.");
  });

  it("does not suggest reinstalling when probe fails with a shadow-home materialization or private-home error (#6803)", () => {
    const call = vi.fn().mockResolvedValue({});
    const brokenCodex: ServerProviderEntry = {
      ...baseEntry("codex"),
      instanceId: "codex-2",
      enabled: true,
      setup: { canAuthenticate: true, canInstall: true },
      probe: {
        ...baseEntry("codex").probe,
        installed: true,
        status: "error",
        auth: { status: "unknown" },
        message: "Failed to materialize the Codex shadow home: 'config.toml' already exists in the instance home and is not a symlink.",
      },
    };
    const dom = mountDetail(brokenCodex, makePort(call));
    const repair = dom.querySelector('[role="group"][aria-label="Needs repair"]');
    expect(repair).not.toBeNull();
    expect(repair!.textContent).toContain("failed to materialize the Codex shadow home");
    expect(repair!.textContent).not.toContain("Reinstalling keeps your settings and account");
    const repairButtons = Array.from(repair!.querySelectorAll("button")).map((b) => b.textContent?.trim());
    expect(repairButtons).not.toContain("Reinstall");

    // Genuine CLI launch errors still offer the Reinstall action in RepairCard.
    act(() => activeRoot!.unmount());
    activeRoot = null;
    activeHost!.remove();
    activeHost = null;
    const cliBroken: ServerProviderEntry = {
      ...brokenCodex,
      probe: {
        ...brokenCodex.probe,
        message: "Codex app-server provider probe failed: unexpected EOF.",
      },
    };
    const cliDom = mountDetail(cliBroken, makePort(call));
    const cliRepair = cliDom.querySelector('[role="group"][aria-label="Needs repair"]');
    expect(cliRepair).not.toBeNull();
    expect(cliRepair!.textContent).toContain("Reinstalling keeps your settings and account");
    const cliButtons = Array.from(cliRepair!.querySelectorAll("button")).map((b) => b.textContent?.trim());
    expect(cliButtons).toContain("Reinstall");
  });
});

describe("ProviderDetail environment variable names", () => {
  const nameInput = (dom: HTMLElement) => dom.querySelector<HTMLInputElement>('input[aria-label="Variable name"]')!;
  const type = (input: HTMLInputElement, value: string) => act(() => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  const add = (dom: HTMLElement) => Array.from(dom.querySelector("[data-var-name-row]")!.querySelectorAll("button")).find((b) => b.textContent === "Add")!;
  const hint = (dom: HTMLElement) => dom.querySelector<HTMLElement>("[data-var-name-hint]");

  it.each(["API-KEY", "123_KEY", "MY KEY", "키"])("says which names are valid for %s, and keeps Add off", (name) => {
    const dom = mountDetail(baseEntry("codex"), makePort(), { openDetails: true });
    expect(hint(dom)).toBeNull();
    type(nameInput(dom), name);
    expect(hint(dom)?.textContent).toBe("Use only letters A–Z, numbers and underscores, and don't start with a number.");
    expect(nameInput(dom).getAttribute("aria-invalid")).toBe("true");
    expect(nameInput(dom).getAttribute("aria-describedby")).toBe(hint(dom)!.id);
    expect(add(dom).disabled).toBe(true);
  });

  it("shows nothing for a valid or an empty name", async () => {
    const call = vi.fn().mockResolvedValue({});
    const dom = mountDetail(baseEntry("codex"), makePort(call), { openDetails: true });
    type(nameInput(dom), "1KEY");
    type(nameInput(dom), "_API_KEY2");
    expect(hint(dom)).toBeNull();
    expect(nameInput(dom).hasAttribute("aria-invalid")).toBe(false);
    expect(add(dom).disabled).toBe(false);
    await act(async () => { add(dom).click(); });
    expect(call).toHaveBeenCalledWith("goat2.setProviderInstance", expect.objectContaining({ environment: [{ name: "_API_KEY2", value: "", sensitive: true }] }));
    type(nameInput(dom), "");
    expect(hint(dom)).toBeNull();
    expect(add(dom).disabled).toBe(true);
  });
});
