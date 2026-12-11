// Screenshots of the GitHub App sign-in card (forge lane L2) in light and dark, with the app's tokens.
import "./app.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { page } from "vitest/browser";
import type { ForgeGithubAppStatus } from "@goat2/contracts-rs";
import { HostClient } from "./host/client";
import { HostProvider } from "./host/HostProvider";
import type { OutboxEntry } from "./host/outbox";
import type { ConnectionState, Transport } from "./host/transport";
import type { ClientFrame, HostFrame } from "./host/wire";
import { GithubAppSignInCard } from "./settings/GithubAppSignInCard";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

/** Answers every forge_github_app frame with one fixed status or a transient error. */
class AnsweringTransport implements Transport {
  private readonly status: ForgeGithubAppStatus | null;
  private readonly errorMessage: string | null;
  state: ConnectionState = "open";
  private frames = new Set<(f: HostFrame) => void>();
  constructor(status: ForgeGithubAppStatus | null, errorMessage: string | null = null) {
    this.status = status;
    this.errorMessage = errorMessage;
  }
  send(f: ClientFrame) {
    if (f.type !== "forge_github_app") return;
    queueMicrotask(() => {
      for (const cb of this.frames) {
        if (this.errorMessage !== null) {
          cb({
            type: "command_result",
            reqId: f.reqId,
            ok: false,
            error: { code: "unavailable", reason: "disconnected", message: this.errorMessage, retryable: true },
          });
        } else {
          cb({ type: "command_result", reqId: f.reqId, ok: true, value: { forgeGithubApp: this.status! } });
        }
      }
    });
  }
  onFrame(cb: (f: HostFrame) => void) {
    this.frames.add(cb);
    return () => this.frames.delete(cb);
  }
  onState(cb: (s: ConnectionState) => void) {
    cb("open");
    return () => {};
  }
  close() {}
}

const memoryOutbox = () => {
  let entries: OutboxEntry[] = [];
  return { load: () => entries, save: (next: OutboxEntry[]) => void (entries = next) };
};

const in15 = Date.now() + 15 * 60_000;
const SCENES: ReadonlyArray<{
  readonly name: string;
  readonly expectText: string;
  readonly status: ForgeGithubAppStatus | null;
  readonly errorMessage?: string;
}> = [
  {
    name: "pending",
    expectText: "WDJB-MJHT",
    status: {
      configured: true,
      appName: "GOAT for GitHub",
      installUrl: "https://github.com/apps/goat-for-github/installations/new",
      hosts: [{ host: "github.com", state: "pending", prompt: { userCode: "WDJB-MJHT", verificationUri: "https://github.com/login/device", expiresAt: in15 } }],
    },
  },
  {
    name: "signed-in",
    expectText: "as octocat",
    status: {
      configured: true,
      appName: "GOAT for GitHub",
      hosts: [
        {
          host: "github.com",
          state: "signedIn",
          account: "octocat",
          accessExpiresAt: Date.now() + 8 * 3_600_000,
          lastResult: { outcome: "signedIn", message: "Signed in to github.com as octocat." },
        },
      ],
    },
  },
  {
    name: "not-configured",
    expectText: "not set up",
    status: {
      configured: false,
      unavailableReason: "To turn it on, add the GitHub App's clientId to github-app.json in the GOAT data folder.",
      hosts: [],
    },
  },
  {
    name: "error-retry",
    expectText: "Retry",
    status: null,
    errorMessage: "Host disconnected while checking GitHub App sign-in status.",
  },
];

for (const theme of ["light", "dark"] as const) {
  for (const scene of SCENES) {
    it(theme + ": " + scene.name, async () => {
      await page.viewport(900, 520);
      document.documentElement.classList.toggle("dark", theme === "dark");
      document.documentElement.style.colorScheme = theme;
      const client = new HostClient(new AnsweringTransport(scene.status, scene.errorMessage ?? null), { outbox: memoryOutbox(), cache: null, demo: null });
      const host = document.createElement("div");
      host.style.cssText = "width:720px;padding:24px;background:var(--goat2-canvas)";
      document.body.append(host);
      const root = createRoot(host);
      try {
        await act(async () =>
          root.render(
            <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
              <GithubAppSignInCard isRemoteScope={false} targetLabel="This Mac" />
            </HostProvider>,
          ),
        );
        await expect.poll(() => host.textContent).toContain(scene.expectText);
        await page.screenshot({ element: host, path: "../../../.vitest/github-app-" + scene.name + "-" + theme + ".png" });
      } finally {
        act(() => root.unmount());
        host.remove();
        client.close();
      }
    });
  }
}
