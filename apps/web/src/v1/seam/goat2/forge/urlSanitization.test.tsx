// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { PullRequestDetail, PullRequestSummary } from "@goat2/contracts-rs";
import { V1Boundary } from "../../V1Boundary.tsx";
import { installForgePort } from "./forgePort.ts";
import { createTestForgePort, PR_DETAIL, PR_OPEN } from "./forgeUi.fixtures.ts";
import { PullRequestChecksList } from "./pullRequestPresentation.tsx";
import { V1PullRequestDetailSurface } from "./V1PullRequestDetailSurface.tsx";
import { V1PullRequestsRow } from "./V1PullRequestsRow.tsx";
import { V1PullRequestsSurface } from "./V1PullRequestsSurface.tsx";
import { PullRequestMoreReplies } from "../../../components/pullRequest/PullRequestMoreReplies.tsx";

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
            }}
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
            }}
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
});
