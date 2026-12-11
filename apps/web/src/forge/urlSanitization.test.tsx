// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PullRequestDetail, PullRequestSummary } from "@goat2/contracts-rs";
import { V1Boundary } from "../V1Boundary.tsx";
import { installForgePort } from "./forgePort.ts";
import { createTestForgePort, PR_DETAIL, PR_OPEN } from "./forgeUi.fixtures.ts";
import { PullRequestChecksList } from "./pullRequestPresentation.tsx";
import { V1PullRequestDetailSurface } from "./V1PullRequestDetailSurface.tsx";
import { V1PullRequestsRow } from "./V1PullRequestsRow.tsx";
import { V1PullRequestsSurface } from "./V1PullRequestsSurface.tsx";
import { GitBranchPrRow } from "./V1GitActionControlsParts.tsx";
import { V1PullRequestDetailMenu } from "./V1PullRequestDetailHeader.tsx";
import { openExternalUrl } from "../surfaces.ts";
import { ensureLocalApi } from "../localApi.ts";
import { PullRequestMoreReplies } from "../components/pullRequest/PullRequestMoreReplies.tsx";
import { ProviderAuthenticationSection } from "../components/settings/ProviderAuthenticationSection.tsx";
import { GOAT2_ENVIRONMENT_ID } from "../environment.ts";
import { installProviderPort, toServerProvider } from "../providerPort.ts";
import { ProviderInstanceId } from "@goat2/contracts";

const UNSAFE_URLS = [
  "javascript:alert(1)",
  "data:text/html,<script>alert(1)</script>",
  "file:///etc/passwd",
  "tel:123",
  "https://user:pass@evil.example/pr/1",
];

let container: HTMLDivElement;
let root: Root;

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  if (typeof window.matchMedia !== "function") {
    Object.defineProperty(window, "matchMedia", {
      writable: true,
      value: () => ({
        matches: false,
        media: "",
        onchange: null,
        addListener: () => {},
        removeListener: () => {},
        addEventListener: () => {},
        removeEventListener: () => {},
        dispatchEvent: () => false,
      }),
    });
  }
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(() => {
  act(() => {
    root.unmount();
  });
  container.remove();
  installForgePort(null);
});

async function flush() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

describe("forge and PR render-site URL sanitization (P1-4)", () => {
  it("blocks unsafe check URLs in PullRequestChecksList while rendering safe https links", async () => {
    const onOpenExternal = vi.fn();
    await act(async () => {
      root.render(
        <V1Boundary>
          <PullRequestChecksList
            checks={[
              ...UNSAFE_URLS.map((url, idx) => ({
                name: `bad-${idx}`,
                status: "failure" as const,
                description: null,
                url,
              })),
              {
                name: "good-check",
                status: "failure" as const,
                description: null,
                url: "https://github.com/goat-si/goat/actions/runs/1",
              },
            ]}
            onOpenExternal={onOpenExternal}
          />
        </V1Boundary>,
      );
    });
    const links = [...container.querySelectorAll<HTMLAnchorElement>("a[href]")];
    expect(links).toHaveLength(1);
    expect(links[0]?.getAttribute("href")).toBe("https://github.com/goat-si/goat/actions/runs/1");
  });

  it("omits external anchor links in V1PullRequestDetailSurface when summary.url is unsafe", async () => {
    for (const badUrl of UNSAFE_URLS) {
      const detail: PullRequestDetail = {
        ...PR_DETAIL,
        summary: { ...PR_OPEN, url: badUrl },
        checks: [],
      };
      installForgePort(createTestForgePort({ enabled: true, detail }));
      await act(async () => {
        root.render(
          <V1Boundary>
            <V1PullRequestDetailSurface
              threadId="t1"
              cwd="/repo"
              reference={{ host: "github.com", repository: "goat-si/goat", number: 7712 }}
              detailTab="summary"
              visible
              onChangeDetailTab={() => {}}
              onBackToList={() => {}}
            />
          </V1Boundary>,
        );
      });
      await flush();
      expect(
        container.querySelectorAll("a[href]"),
        `expected no <a href> rendered for unsafe PR url ${badUrl}`,
      ).toHaveLength(0);
    }
  });

  it("omits external anchor link in V1PullRequestsRow when summary.url is unsafe and renders safe https", async () => {
    const unsafeSummary: PullRequestSummary = { ...PR_OPEN, url: "javascript:alert(1)" };
    await act(async () => {
      root.render(
        <V1Boundary>
          <V1PullRequestsRow
            entry={{
              key: "github.com/goat-si/goat#7712",
              projectId: "p1",
              projectName: "goat",
              cwd: "/repo",
              summary: unsafeSummary,
              involvement: "authored",
            } as unknown as import("react").ComponentProps<typeof V1PullRequestsRow>["entry"]}
            selected={false}
            onSelect={() => {}}
            loadChecks={async () => []}
          />
        </V1Boundary>,
      );
    });
    expect(container.querySelectorAll("a[href]")).toHaveLength(0);

    await act(async () => {
      root.render(
        <V1Boundary>
          <V1PullRequestsRow
            entry={{
              key: "github.com/goat-si/goat#7712",
              projectId: "p1",
              projectName: "goat",
              cwd: "/repo",
              summary: PR_OPEN,
              involvement: "authored",
            } as unknown as import("react").ComponentProps<typeof V1PullRequestsRow>["entry"]}
            selected={false}
            onSelect={() => {}}
            loadChecks={async () => []}
          />
        </V1Boundary>,
      );
    });
    const links = [...container.querySelectorAll<HTMLAnchorElement>("a[href]")];
    expect(links).toHaveLength(1);
    expect(links[0]?.getAttribute("href")).toBe(PR_OPEN.url);
  });

  it("omits external anchor link in V1PullRequestsSurface when pr.url is unsafe", async () => {
    installForgePort(
      createTestForgePort({
        enabled: true,
        threadPr: { ...PR_OPEN, url: "javascript:alert(1)" },
      }),
    );
    await act(async () => {
      root.render(
        <V1Boundary>
          <V1PullRequestsSurface
            threadId="t1"
            cwd="/repo"
            visible
            onSelectPullRequest={() => {}}
          />
        </V1Boundary>,
      );
    });
    await flush();
    expect(container.querySelectorAll("a[href]")).toHaveLength(0);
  });

  it("blocks unsafe urls in PullRequestMoreReplies while preserving https urls", async () => {
    for (const badUrl of UNSAFE_URLS) {
      await act(async () => {
        root.render(
          <PullRequestMoreReplies moreReplies={3} hasMoreReplies url={badUrl} />,
        );
      });
      expect(container.querySelectorAll("a[href]")).toHaveLength(0);
    }
    await act(async () => {
      root.render(
        <PullRequestMoreReplies
          moreReplies={3}
          hasMoreReplies
          url="https://github.com/goat-si/goat/pull/7712#discussion_r1"
        />,
      );
    });
    expect(container.querySelector("a[href]")?.getAttribute("href")).toBe(
      "https://github.com/goat-si/goat/pull/7712#discussion_r1",
    );
  });

  it("blocks unsafe PR urls in GitBranchPrRow window.open fallback while allowing https", async () => {
    const openSpy = vi.spyOn(window, "open").mockImplementation(() => null);
    try {
      for (const badUrl of UNSAFE_URLS) {
        await act(async () => {
          root.render(
            <V1Boundary>
              <GitBranchPrRow
                pr={{ ...PR_OPEN, url: badUrl }}
                prLoading={false}
                branchToolbarShowsPr={false}
              />
            </V1Boundary>,
          );
        });
        const btn = container.querySelector<HTMLButtonElement>("[data-git-pr-row]");
        expect(btn).not.toBeNull();
        await act(async () => {
          btn?.click();
        });
      }
      expect(openSpy).not.toHaveBeenCalled();

      await act(async () => {
        root.render(
          <V1Boundary>
            <GitBranchPrRow
              pr={PR_OPEN}
              prLoading={false}
              branchToolbarShowsPr={false}
            />
          </V1Boundary>,
        );
      });
      await act(async () => {
        container.querySelector<HTMLButtonElement>("[data-git-pr-row]")?.click();
      });
      expect(openSpy).toHaveBeenCalledTimes(1);
      expect(openSpy).toHaveBeenCalledWith(PR_OPEN.url, "_blank", "noopener,noreferrer");
    } finally {
      openSpy.mockRestore();
    }
  });

  it("omits Open on host menu item in V1PullRequestDetailMenu when summary.url is unsafe", async () => {
    await act(async () => {
      root.render(
        <V1Boundary>
          <V1PullRequestDetailMenu summary={{ ...PR_OPEN, url: "https://user:pass@evil.example/pr/1" }} />
        </V1Boundary>,
      );
    });
    const trigger = container.querySelector<HTMLButtonElement>("button");
    expect(trigger).not.toBeNull();
    await act(async () => {
      trigger?.click();
    });
    await flush();
    const menuItems = [...document.body.querySelectorAll('[role="menuitem"]')].map((el) => el.textContent ?? "");
    expect(menuItems.some((text) => text.includes(PR_OPEN.host))).toBe(false);
  });

  it("rejects unsafe schemes, credentials, control chars and whitespace in openExternalUrl and localApi.shell.openExternal", async () => {
    const openSpy = vi.spyOn(window, "open").mockImplementation(() => null);
    const badList = [
      ...UNSAFE_URLS,
      "https://example.com/a\r\nb",
      "https://example.com/with space",
    ];
    try {
      for (const badUrl of badList) {
        await expect(openExternalUrl(badUrl)).rejects.toThrow();
        await expect(ensureLocalApi().shell.openExternal(badUrl)).rejects.toThrow();
      }
      expect(openSpy).not.toHaveBeenCalled();

      await openExternalUrl("https://github.com/goat-si/goat/pull/7712");
      await ensureLocalApi().shell.openExternal("https://github.com/goat-si/goat/pull/7712");
      expect(openSpy).toHaveBeenCalledTimes(2);
    } finally {
      openSpy.mockRestore();
    }
  });

  it("blocks credential-bearing and control-char URLs in ProviderAuthenticationSection openBrowser", async () => {
    const openSpy = vi.spyOn(window, "open").mockImplementation(() => null);
    let authListener: ((value: unknown) => void) | null = null;
    installProviderPort({
      subscribe: () => () => {},
      call: async () => ({}),
      watch: (_method, _input, cb) => {
        authListener = cb;
        cb({
          instanceId: "acp-demo",
          phase: "waiting",
          flowId: "flow-1",
          authorizationUrl: "https://user:pass@evil.example/auth",
          expiresAt: null,
          message: "Finish sign-in in browser",
          interaction: {
            type: "browser",
            id: "inter-1",
            url: "https://user:pass@evil.example/auth",
            requiresConsent: false,
          },
        });
        return () => {};
      },
    });
    const provider = toServerProvider({
      instanceId: "acp-demo",
      driver: "acpRegistry",
      enabled: true,
      probe: {
        installed: true,
        version: "1.0.0",
        status: "ready",
        checkedAt: "2026-12-06T00:00:00Z",
        auth: { status: "unauthenticated" },
        models: [],
      },
    });
    try {
      await act(async () => {
        root.render(
          <V1Boundary>
            <ProviderAuthenticationSection
              environmentId={GOAT2_ENVIRONMENT_ID}
              environmentLabel="Local"
              instanceId={ProviderInstanceId.make("acp-demo")}
              provider={provider}
              readOnly={false}
            />
          </V1Boundary>,
        );
      });
      await flush();
      const openBtn = [...container.querySelectorAll<HTMLButtonElement>("button")].find((b) =>
        /open browser/i.test(b.textContent ?? ""),
      );
      expect(openBtn).toBeDefined();
      await act(async () => {
        openBtn?.click();
      });
      await flush();
      expect(openSpy).not.toHaveBeenCalled();
      expect(container.textContent).toContain("not a web address");
      expect(authListener).not.toBeNull();
    } finally {
      installProviderPort(null);
      openSpy.mockRestore();
    }
  });
});
