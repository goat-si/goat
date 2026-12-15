import "../app.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { applyHostThemeMode, __resetThemeStoreForTests } from "../hooks/useTheme";
import { updateClientSettings } from "../hooks/useSettings";
import { HostClient } from "../host/client.ts";
import { demoWorld } from "../host/demoWorld.ts";
import { FakeHost, item, line } from "../host/fakeHost.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import { memoryStorage } from "../host/outbox.ts";
import { V1Boundary } from "../V1Boundary.tsx";
import { V1SideChatSurface } from "../sideChat/V1SideChatSurface.tsx";
import { V1ThreadTimeline } from "../timeline/V1ThreadTimeline.tsx";
import { ArtifactPanelSurface } from "../rightPanel/ArtifactPanelSurface.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const at = "2026-12-15T03:00:00Z";
const prose = "$10, $5 ~ $10, $100 to $200";
const tokens = "$loop, $cxc-loop, $goat:release, $HOME, $PATH";
const board = String.raw`\lambda_{\text{board}} = \frac{12 + 5 + 5}{3} \approx \mathbf{7.3\text{턴 / 10분}} \quad (\text{PR 담당 라우팅 + 팬아웃 시 } \frac{12 + 1 + 1}{3} \approx \mathbf{4.7\text{턴 / 10분}})`;
const text = [
  String.raw`## 처리량 예측 · $12\mu$`,
  String.raw`- 동료 검토 확률 $1 - p_{\text{peer}}$
- 예상 요청 수 $48 \times 0.25 = \mathbf{12\text{건}}$`,
  String.raw`| 변화 | 비율 | 배치 크기 |
| --- | --- | --- |
| $25 \to 0\text{–}5$ | $1/B$ | $B \approx 3$ |`,
  String.raw`평균 $12\mu$ · 검산 \(12\mu\)`,
  "$$" + board + "$$",
  String.raw`\[\frac{12 + 1 + 1}{3} \approx \mathbf{4.7\text{턴 / 10분}}\]`,
  prose,
  tokens,
  "`$12\\mu$`",
  "```text\n$12\\mu$\n```",
].join("\n\n");

afterEach(() => {
  __resetThemeStoreForTests();
  vi.restoreAllMocks();
});

for (const theme of ["light", "dark"] as const) {
  it(`typesets math in the timeline and Markdown artifact preview (${theme})`, async () => {
    const warning = vi.spyOn(console, "warn");
    await page.viewport(1100, 850);
    applyHostThemeMode(theme);
    const world = demoWorld();
    const id = "t-math";
    const lines = [
      line(1, at, { type: "run.started", runId: "r", inputIds: [], generation: 1, engineRef: null }),
      line(2, at, { type: "item.completed", runId: "r", engineLocator: null,
        item: item(id, "r", "a", at, { type: "assistant_message", messageId: "a", text, streaming: false }) }),
      line(3, at, { type: "run.finished", runId: "r", outcome: "completed" }),
    ];
    world.threads[id] = { card: { ...Object.values(world.threads)[0]!.card, id, kind: "user" }, lines };
    const fake = new FakeHost(world, { connect: "open" });
    fake.enableArtifacts().seed({ artifactId: "art_math", machine: null, title: "처리량 분석", kind: "markdown", texts: [text], createdAtMs: Date.parse(at) });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: null });
    const host = document.createElement("div");
    host.style.cssText = "width:100vw;height:100vh;display:flex;flex-direction:column;background:var(--surface-well);color:var(--fg-primary)";
    document.body.append(host);
    const root = createRoot(host);
    const stop = client.watchThread(id);
    try {
      await vi.waitFor(() => expect(client.getSnapshot().state.threads[id]?.caughtUp).toBe(true));
      for (const reader of ["timeline", "artifact"]) {
        await act(async () => root.render(
          <HostProvider value={{ client, now: () => new Date(at), desktop: false, build: null }}>
            <V1Boundary style={{ display: "flex", flexDirection: "column", minHeight: 0, flex: 1 }}>
              {reader === "timeline"
                ? <V1ThreadTimeline threadId={id} lines={lines} streaming={{}} onOpenThread={vi.fn()} />
                : <ArtifactPanelSurface machine={null} artifactId="art_math" onClose={vi.fn()} />}
            </V1Boundary>
          </HostProvider>,
        ));
        const selector = reader === "timeline" ? "[data-thread-find-text]" : "[data-artifact-text]";
        await expect.poll(() => host.querySelector(selector)?.textContent).toContain("$loop");
        const view = host.querySelector<HTMLElement>(selector)!;
        await expect.poll(() => view.getBoundingClientRect().height).toBeGreaterThan(100);
        await expect.poll(() => view.checkVisibility({ opacityProperty: true, visibilityProperty: true })).toBe(true);
        const count = view.querySelectorAll("[data-markdown-math]").length;
        await expect.poll(() => view.querySelectorAll(".katex").length).toBe(count);
        await expect.poll(() => view.querySelector(".chat-markdown-shiki pre")?.textContent).toContain("$12\\mu$");
        await document.fonts.ready;
        await page.screenshot({ element: host, path: `../../../../.vitest/math/${reader}-${theme}.png` });
        expect.soft(count, reader).toBe(10);
        expect.soft(view.innerText).toContain(prose);
        expect.soft(view.innerText).toContain(tokens);
        expect.soft(view.querySelector("p code")?.textContent).toBe("$12\\mu$");
        expect.soft([...view.querySelectorAll(".katex annotation")].map((node) => node.textContent)).toEqual([
          "12\\mu", "1 - p_{\\text{peer}}", "48 \\times 0.25 = \\mathbf{12\\text{건}}",
          "25 \\to 0\\text{–}5", "1/B", "B \\approx 3", "12\\mu", "12\\mu", board,
          "\\frac{12 + 1 + 1}{3} \\approx \\mathbf{4.7\\text{턴 / 10분}}",
        ]);
        expect.soft(view.querySelector("pre")?.textContent).toContain("$12\\mu$");
        expect.soft(view.querySelectorAll(".katex-error, code .katex")).toHaveLength(0);
        expect.soft(view.querySelectorAll(":is(h1,h2,h3,h4,h5,h6) .katex")).toHaveLength(1);
        expect.soft(view.querySelectorAll("li .katex")).toHaveLength(2);
        expect.soft(view.querySelectorAll("td .katex")).toHaveLength(3);
        expect.soft(view.querySelectorAll(".katex-display")).toHaveLength(2);
        expect.soft(view.querySelectorAll(".katex-html .mfrac").length).toBeGreaterThanOrEqual(3);
        expect.soft(view.querySelector(".katex-display .katex-html")?.textContent).toContain("턴");
        expect.soft(view.querySelector("li:last-child .katex-html")?.textContent).toContain("건");
        for (const formula of view.querySelectorAll<HTMLElement>(".katex")) {
          const style = getComputedStyle(formula);
          expect(style.fontFamily).toContain("KaTeX_Main");
          expect(formula.getBoundingClientRect().width).toBeGreaterThan(0);
          expect(formula.getBoundingClientRect().height).toBeGreaterThan(0);
          expect(document.fonts.check(style.fontSize + " KaTeX_Main")).toBe(true);
        }
        await act(async () => { expect(await updateClientSettings({ mathRenderingEnabled: false })).toBe(true); });
        expect(view.querySelector("[data-markdown-math]")).toBeNull();
        expect(view.innerText).toContain("$$" + board + "$$");
        await act(async () => { expect(await updateClientSettings({ mathRenderingEnabled: true })).toBe(true); });
        await expect.poll(() => view.querySelectorAll(".katex").length).toBe(10);
      }
      const question = String.raw`확률변수 \(X\)와 확률 \(p\)는? $10 ~ $20` + " · `\\(X\\)`";
      const sideLines = [
        lines[0]!,
        line(2, at, { type: "item.completed", runId: "r", engineLocator: null,
          item: item(id, "r", "u", at, { type: "user_message", messageId: "u", text: question, createdBy: "user", creationSource: "web", inputIntent: "turn_start", attachments: [] }) }),
        line(3, at, { type: "item.completed", runId: "r", engineLocator: null,
          item: item(id, "r", "reply", at, { type: "assistant_message", messageId: "reply", text: question, streaming: false, ordinal: 1 }) }),
        line(4, at, { type: "run.finished", runId: "r", outcome: "completed" }),
      ];
      await page.viewport(420, 520);
      await act(async () => root.render(
        <HostProvider value={{ client, now: () => new Date(at), desktop: false, build: null }}>
          <V1Boundary style={{ display: "flex", flexDirection: "column", minHeight: 0, flex: 1 }}>
            <V1SideChatSurface parent={Object.values(world.threads)[0]!.card} threadId={id} cards={{ [id]: world.threads[id]!.card }}
              renderThread={(threadId) => <V1ThreadTimeline threadId={threadId} lines={sideLines} streaming={{}} onOpenThread={vi.fn()} />} />
          </V1Boundary>
        </HostProvider>,
      ));
      const side = host.querySelector<HTMLElement>("[data-side-chat-surface]")!;
      await expect.poll(() => side.querySelectorAll(".katex").length).toBe(4);
      await document.fonts.ready;
      await page.screenshot({ element: host, path: `../../../../.vitest/math/side-chat-${theme}.png` });
      for (const selector of [".user-message-markdown", ".chat-markdown:not(.user-message-markdown)"]) {
        const bubble = side.querySelector<HTMLElement>(selector)!;
        await expect.poll(() => [...bubble.querySelectorAll(".katex annotation")].map((node) => node.textContent)).toEqual(["X", "p"]);
        expect(bubble.innerText).toContain("$10 ~ $20");
        expect(bubble.querySelector("code")?.textContent).toBe("\\(X\\)");
      }
      expect([...document.fonts].some((face) => face.family === "KaTeX_Main" && face.status === "loaded")).toBe(true);
      expect(warning.mock.calls.flat().join(" ")).not.toMatch(/KaTeX|strict mode/i);
    } finally {
      await act(async () => root.unmount());
      stop();
      client.close();
      host.remove();
    }
  });
}
