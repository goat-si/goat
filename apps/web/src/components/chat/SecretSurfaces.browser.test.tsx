// How the secret surfaces look in both themes: one solid primary button, host facts apart from the agent's note, no status
// colours, no stripes, readable text sizes and no sideways overflow on a narrow dock.
import "../../app.css";
import "../../index.css";
import "../../lift-entry.css";
import { act, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it } from "vitest";
import { page } from "vitest/browser";
import type { MachineRef } from "@goat2/contracts-rs";
import { GOAT2_ENVIRONMENT_ID } from "../../environment.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import type { HostClient } from "../../host/client.ts";
import { V1Boundary } from "../../V1Boundary.tsx";
import { V1I18n } from "../../i18n.tsx";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import { extractIsolatedSecrets } from "../../composer/composerSecretIsolation.ts";
import { clearIsolatedSecretsForScope, isolateSecretsInScope } from "../../composer/composerSecretStore.ts";
import { closeAddSecretDialog, noteSentSecrets, openAddSecretDialog } from "../../composer/composerSecretUi.ts";
import { ComposerSecretTray } from "../../composer/ComposerSecretTray.tsx";
import { toDockSecretItem, toSecretHostFacts } from "../../dock/dockItems.ts";
import type { Goat2DockSecretEntry } from "../../dock/requests.ts";
import { SecretRequestCard } from "./SecretRequestCard.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const THREAD = "thr_visual";
const STUDIO: MachineRef = { nodeId: "studio", name: "Mac Studio" };

let cleanup: (() => void) | null = null;

beforeEach(async () => {
  window.localStorage.clear();
  await page.viewport(720, 900);
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  act(() => {
    closeAddSecretDialog();
    clearIsolatedSecretsForScope("draft:" + THREAD);
  });
  setWebLocaleForTest(null);
  document.documentElement.classList.remove("dark");
  document.documentElement.removeAttribute("data-theme");
  document.documentElement.style.colorScheme = "";
  document.body.innerHTML = "";
});

function makeClient(routeTrust: Record<string, unknown> | null, items: Record<string, unknown> = {}): HostClient {
  const status = routeTrust ? { secrets: true, remoteSecrets: true, secretIntake: true } : { secrets: true };
  return {
    getSnapshot: () => ({ connection: "open", state: { cards: {} } }),
    subscribe: () => () => {},
    setDocumentHidden: () => {},
    watchHostStatus: (cb: (status: unknown) => void) => {
      cb(status);
      return () => {};
    },
    command: async () => ({ ok: true, value: { secretIntake: { routeTrust, ...items } } }),
  } as unknown as HostClient;
}

/** Popups fade in. Pictures wait until nothing moves. */
async function settle() {
  // The fade starts on the frame after the popup is in the page.
  await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
  await Promise.all(document.getAnimations().map((animation) => animation.finished.catch(() => undefined)));
}

/** A small sign-in page, drawn here so the picture holds no real site. */
function pagePicture(): string {
  const canvas = document.createElement("canvas");
  canvas.width = 640;
  canvas.height = 280;
  const context = canvas.getContext("2d")!;
  context.fillStyle = "#ffffff";
  context.fillRect(0, 0, 640, 280);
  context.fillStyle = "#1c1d20";
  context.font = "600 22px sans-serif";
  context.fillText("Sign in to Acme Deploy", 190, 80);
  context.strokeStyle = "#b9bcc4";
  context.strokeRect(190, 110, 260, 40);
  context.strokeRect(190, 165, 260, 40);
  return canvas.toDataURL("image/png");
}

function entry(secret: Record<string, unknown> = {}): Goat2DockSecretEntry {
  return {
    request: { requestId: "req_v", kind: "secret", summary: "Needs a key", at: "2026-12-23T00:00:00.000Z" },
    secret: { kind: "secret", label: "Acme deploy key", reason: "To publish the release build.", ...secret },
  } as unknown as Goat2DockSecretEntry;
}

async function mount(theme: "light" | "dark", client: HostClient, node: React.ReactNode, width = 640) {
  document.documentElement.classList.toggle("dark", theme === "dark");
  document.documentElement.setAttribute("data-theme", theme);
  document.documentElement.style.colorScheme = theme;
  const host = document.createElement("div");
  host.className = "bg-background p-4 text-foreground";
  host.style.width = width + "px";
  document.body.appendChild(host);
  const root = createRoot(host);
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  await act(async () => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(0), desktop: false, build: null }} offline={null}>
        <V1I18n>
          <V1Boundary>{node}</V1Boundary>
        </V1I18n>
      </HostProvider>,
    );
  });
  await document.fonts.ready;
  return host;
}

function card(request: Goat2DockSecretEntry, machine?: MachineRef) {
  return (
    <SecretRequestCard
      environmentId={GOAT2_ENVIRONMENT_ID}
      item={toDockSecretItem(THREAD, request, "Secret")}
      hostFacts={toSecretHostFacts(request, machine)}
    />
  );
}

function checkDesign(host: HTMLElement) {
  expect(host.scrollWidth).toBeLessThanOrEqual(host.clientWidth);
  const primary = [...host.querySelectorAll<HTMLElement>("button")].filter((button) =>
    button.classList.contains("bg-primary"),
  );
  expect(primary).toHaveLength(1);
  expect(primary[0]!.getAttribute("type")).toBe("submit");
  for (const element of host.querySelectorAll<HTMLElement>("p, span, label, h3, button, input, figcaption")) {
    const style = getComputedStyle(element);
    expect(Number.parseFloat(style.fontSize), element.outerHTML.slice(0, 120)).toBeGreaterThanOrEqual(12);
    expect(Number.parseFloat(style.borderLeftWidth)).toBeLessThanOrEqual(1);
  }
}

for (const theme of ["light", "dark"] as const) {
  it("lays out a request with a page, saved items and saving (" + theme + ")", async () => {
    const request = entry({
      siteOrigin: "https://deploy.acme.example",
      previewImageDataUrl: pagePicture(),
      vaultChoices: [{ id: "s1", name: "ACME_DEPLOY", username: "release-bot", origin: "https://deploy.acme.example" }],
    });
    const host = await mount(
      theme,
      makeClient({ kind: "pen_relay_sealed", targetMachine: "Mac Studio", penLockEnabled: true }),
      card(request, STUDIO),
    );
    await expect.poll(() => host.querySelector("[data-secret-route]")?.getAttribute("data-secret-route")).toBe("pen_relay_sealed");
    await act(async () => host.querySelector<HTMLElement>("[data-secret-save-toggle]")!.click());
    checkDesign(host);
    await settle();
    await page.screenshot({ element: host, path: "../../../.vitest/secret-card-" + theme + ".png" });
  });

  it("says that the item is on another machine, on a narrow dock in Korean (" + theme + ")", async () => {
    const site = "https://deploy.acme.example";
    const client = {
      ...makeClient(null),
      watchHostStatus: (cb: (status: unknown) => void) => {
        cb({ secrets: true, remoteSecrets: true, secretIntake: true, remoteVault: true });
        return () => {};
      },
      command: async (body: { type: string }) => {
        const routeTrust = { kind: "pen_relay_sealed", targetMachine: "Linux B", penLockEnabled: true };
        if (body.type !== "remote_vault") return { ok: true, value: { secretIntake: { routeTrust } } };
        const item = {
          itemId: "sec_1", label: "ACME_DEPLOY", canonicalOrigin: site, kind: "secret", hostId: STUDIO.nodeId,
          hostName: STUDIO.name, updatedAt: "2026-12-24T00:00:00Z", allowCrossMachineAutoTransfer: false,
        };
        return { ok: true, value: { remoteVault: { items: [item] } } };
      },
    } as unknown as HostClient;
    const host = await mount(theme, client, card(entry({ siteOrigin: site }), { nodeId: "linux", name: "Linux B" }), 400);
    await act(async () => setWebLocaleForTest("ko"));
    await expect.poll(() => host.textContent).toContain("이 항목은 Mac Studio에 저장돼 있어요. 지금 작업은 Linux B에서 하고 있어요.");
    checkDesign(host);
    await settle();
    await page.screenshot({ element: host, path: "../../../.vitest/secret-card-other-machine-" + theme + ".png" });
  });

  it("offers the saved items of the host's connection report (" + theme + ")", async () => {
    const origin = "https://deploy.acme.example";
    const vaultChoices = [
      { id: "s1", name: "ACME_DEPLOY", origin, provider: "local_vault" },
      { id: "s2", name: "ACME_DEPLOY_STAGING", origin, provider: "local_vault" },
    ];
    const client = makeClient({ kind: "local", targetMachine: "Mac Studio" }, { vaultChoices, vaultSkip: "account_choice" });
    const host = await mount(theme, client, card(entry({ siteOrigin: origin })));
    await expect.poll(() => host.querySelectorAll("[data-secret-vault-choice]").length).toBe(2);
    checkDesign(host);
    await settle();
    await page.screenshot({ element: host, path: "../../../.vitest/secret-card-saved-" + theme + ".png" });
  });

  it("locks a hub that can read the value, on a narrow dock in Korean (" + theme + ")", async () => {
    const host = await mount(theme, makeClient(null), card(entry({ vaultSkip: "sandbox_bypass" }), STUDIO), 360);
    // The app shell applies the saved language while it mounts, so the test language comes after it.
    await act(async () => setWebLocaleForTest("ko"));
    await expect.poll(() => host.textContent).toContain("허브를 믿고 잠금 해제");
    expect(host.querySelector("[data-secret-trust-hub]")).not.toBeNull();
    checkDesign(host);
    await settle();
    await page.screenshot({ element: host, path: "../../../.vitest/secret-card-locked-" + theme + ".png" });
  });

  it("shows pasted keys, their details and the sent warning (" + theme + ")", async () => {
    isolateSecretsInScope(
      "draft:" + THREAD,
      extractIsolatedSecrets({ text: "GITHUB_TOKEN=ghp_abcdefghij1234567890klmnop\nDB_PASSWORD=not-a-real-one" }).extracted,
    );
    function Tray() {
      const [text, setText] = useState("");
      return (
        <div style={{ minHeight: 420, display: "flex", flexDirection: "column", justifyContent: "flex-end" }}>
          <ComposerSecretTray scopeKey={"draft:" + THREAD} disabled={false} onReplacePlaceholder={() => {}} onInsertText={setText} />
          <span>{text}</span>
        </div>
      );
    }
    const host = await mount(theme, makeClient(null), <Tray />);
    await act(async () => noteSentSecrets(THREAD, "ghp_abcdefghij1234567890klmnop"));
    await act(async () => host.querySelector<HTMLElement>("[data-secret-manage]")!.click());
    await expect.poll(() => document.querySelector("[data-secret-popover]")).not.toBeNull();
    expect(document.body.innerHTML).not.toContain("ghp_abcdefghij1234567890klmnop");
    expect(host.scrollWidth).toBeLessThanOrEqual(host.clientWidth);
    await settle();
    await page.screenshot({ element: host, path: "../../../.vitest/secret-chips-" + theme + ".png" });
  });

  it("shows the Add secret dialog (" + theme + ")", async () => {
    await mount(
      theme,
      makeClient(null),
      <ComposerSecretTray scopeKey={"draft:" + THREAD} disabled={false} onReplacePlaceholder={() => {}} onInsertText={() => {}} />,
    );
    await act(async () => openAddSecretDialog("draft:" + THREAD));
    await expect.poll(() => document.querySelector("[data-add-secret-dialog]")).not.toBeNull();
    await settle();
    await page.screenshot({ path: "../../../.vitest/secret-dialog-" + theme + ".png" });
  });
}
