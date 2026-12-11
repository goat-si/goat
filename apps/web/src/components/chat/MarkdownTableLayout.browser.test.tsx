// Owner report 2026-12-06: in a 4-column Korean table the first column collapsed to one syllable per line
// (슬 / 라 / 이 / 스). Hangul breaks between any two syllables under word-break: normal, and a long inline-code token or a
// thread chip kept its full width as the column floor, so the auto table layout squeezed the first column to nothing.
// Rendered by v1's ChatMarkdown in Chromium inside a real v1 boundary, measured as a person sees it: column widths, line
// counts of the visible words, and whether anything spills sideways past the lane or the right panel.
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { HostClient } from "../../host/client.ts";
import { demoWorld } from "../../host/demoWorld.ts";
import { FakeHost } from "../../host/fakeHost.ts";
import { HostProvider } from "../../host/HostProvider.tsx";
import { memoryStorage } from "../../host/outbox.ts";
import ChatMarkdown from "../ChatMarkdown";
import { GOAT2_ENVIRONMENT_ID } from "../../environment.ts";
import { V1Boundary } from "../../V1Boundary";
import { renderTablePng } from "./tablePng.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
});

async function mount(content: ReactNode): Promise<HTMLElement> {
  const box = document.createElement("div");
  document.body.append(box);
  const root = createRoot(box);
  const client = new HostClient(new FakeHost(demoWorld(), {}), { outbox: memoryStorage(), cache: null, demo: "test" });
  cleanups.push(() => {
    act(() => root.unmount());
    box.remove();
  });
  await act(async () => {
    root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>{content}</HostProvider>);
  });
  await expect.poll(() => box.querySelector("table")).not.toBeNull();
  await document.fonts.ready;
  return box;
}

function markdown(text: string, className?: string): ReactNode {
  return (
    <ChatMarkdown text={text} cwd={undefined} environmentId={GOAT2_ENVIRONMENT_ID} isStreaming={false} {...(className ? { className } : {})} />
  );
}

/** How many visual lines the text of `element` takes. */
function lineCount(element: Element): number {
  const range = document.createRange();
  range.selectNodeContents(element);
  const tops = new Set<number>();
  for (const rect of range.getClientRects()) if (rect.width > 0) tops.add(Math.round(rect.top));
  return tops.size;
}

function cellWithText(root: Element, text: string): HTMLElement {
  const cell = [...root.querySelectorAll<HTMLElement>("th, td")].find((node) => node.textContent?.trim() === text);
  if (!cell) throw new Error(`no cell "${text}"`);
  return cell;
}

function viewportOf(table: Element): HTMLElement {
  const viewport = table.closest<HTMLElement>('[data-slot="scroll-area-viewport"]');
  if (!viewport) throw new Error("table is not inside its scroll area");
  return viewport;
}

const BUG_TABLE = [
  "| 슬라이스 | 바꾸는 내용 | 파일 | 스레드 |",
  "|---|---|---|---|",
  "| 1. 차트 런타임 사이징·라벨 | 좁은 레인에서 차트 라벨이 잘리지 않고 줄바꿈되도록 런타임 크기 계산을 바꿉니다 | `apps/web/src/components/chat/liveVisualShell.ts` | [차트 런타임 사이징 레인 스레드](goat-thread://v1/thr_a41ed3194e004ccdb10f38f9e0a09749) |",
  "| 2. 표 렌더링 | 한국어 첫 열이 한 글자씩 세로로 쌓이지 않게 합니다 | `goat2_ts_markdown_table_sidebar_viz_snake_case_identifier` | [표 렌더링 레인 스레드 제목](goat-thread://v1/thr_b52fe4205f115dd1ba1f49f9b0a0abcd) |",
].join("\n");

describe("Markdown tables in a 672px chat lane", () => {
  it("keeps the Korean first column readable beside inline code and thread chips", async () => {
    const box = await mount(<V1Boundary style={{ width: 672 }}>{markdown(BUG_TABLE)}</V1Boundary>);
    const table = box.querySelector("table")!;
    const header = cellWithText(table, "슬라이스");
    const slice = cellWithText(table, "1. 차트 런타임 사이징·라벨");
    expect(header.getBoundingClientRect().width).toBeGreaterThanOrEqual(72);
    expect(slice.getBoundingClientRect().width).toBeGreaterThanOrEqual(72);
    // 슬라이스 reads as one word on one line, and the slice name wraps at its spaces, never syllable by syllable.
    expect(lineCount(header)).toBe(1);
    expect(lineCount(slice)).toBeLessThanOrEqual(3);
    // The table fits the lane: no sideways scroll for four columns.
    expect(table.getBoundingClientRect().width).toBeLessThanOrEqual(672.5);
    const viewport = viewportOf(table);
    expect(viewport.scrollWidth).toBeLessThanOrEqual(viewport.clientWidth + 1);
    // Table text is 14px, one step under prose.
    expect(getComputedStyle(table).fontSize).toBe("14px");
  });

  it("fits a plain three-column prose table without a sideways scrollbar", async () => {
    const text = [
      "| Option | What it does | Trade-off |",
      "|---|---|---|",
      "| Keep | Leaves the current layout as it is, which is the cheapest path | Long Korean cells still collapse |",
      "| Fix | Wraps cells at word boundaries and keeps a sensible floor for short columns | Slightly taller rows |",
    ].join("\n");
    const box = await mount(<V1Boundary style={{ width: 672 }}>{markdown(text)}</V1Boundary>);
    const table = box.querySelector("table")!;
    expect(table.getBoundingClientRect().width).toBeLessThanOrEqual(672.5);
    const viewport = viewportOf(table);
    expect(viewport.scrollWidth).toBeLessThanOrEqual(viewport.clientWidth + 1);
  });

  it("scrolls a wide seven-column table inside its own scroll area, never past the lane", async () => {
    const text = [
      "| 단계 | 담당 레인 | 대상 파일 | 검증 방법 | 남은 위험 | 결정 필요 | 다음 작업 |",
      "|---|---|---|---|---|---|---|",
      "| 표 렌더링 수정 | 타입스크립트 레인 | 스타일 시트 파일 | 크로미움 브라우저 테스트 | 사이드 패널 폭 | 없음 | 착륙 요청 |",
      "| 비주얼 아이디 | 타입스크립트 레인 | 마크다운 렌더러 | 단위 테스트 실행 | 캐시 재사용 | 없음 | 리뷰 요청 |",
    ].join("\n");
    const lane = await mount(
      // A timeline row pads its message by 4px (px-1) so MarkdownTable's copy bar fits; the lane clips past that.
      <V1Boundary style={{ width: 420, overflow: "hidden" }} data-testid="lane">
        <div className="px-1">{markdown(text)}</div>
      </V1Boundary>,
    );
    const table = lane.querySelector("table")!;
    for (const th of table.querySelectorAll("thead th")) {
      expect(th.getBoundingClientRect().width).toBeGreaterThanOrEqual(60);
      expect(lineCount(th)).toBeLessThanOrEqual(2);
    }
    const viewport = viewportOf(table);
    expect(viewport.scrollWidth).toBeGreaterThan(viewport.clientWidth);
    const outer = lane.querySelector<HTMLElement>('[data-testid="lane"]')!;
    expect(outer.scrollWidth).toBeLessThanOrEqual(outer.clientWidth + 1);
  });

  it("still exports the table as a non-empty PNG at full scale", async () => {
    const box = await mount(<V1Boundary style={{ width: 672 }}>{markdown(BUG_TABLE)}</V1Boundary>);
    const table = box.querySelector("table")!;
    const blob = await renderTablePng(table);
    expect(blob.type).toBe("image/png");
    const bitmap = await createImageBitmap(blob);
    expect(bitmap.width).toBeGreaterThanOrEqual(Math.floor(table.getBoundingClientRect().width));
    expect(bitmap.height).toBeGreaterThan(table.getBoundingClientRect().height);
  });

  it("renders high-resolution images inside Markdown table cells without collapsing or overflowing the lane", async () => {
    const canvas = document.createElement("canvas");
    canvas.width = 1600;
    canvas.height = 900;
    const ctx = canvas.getContext("2d")!;
    ctx.fillStyle = "#27272a";
    ctx.fillRect(0, 0, 1600, 900);
    ctx.fillStyle = "#fafafa";
    ctx.fillRect(120, 120, 1360, 660);
    const dataUrl = canvas.toDataURL("image/png");

    const tableMd = [
      "| Target | Preview | Status |",
      "|---|---|---|",
      "| Hidden dot-folder | ![Stitched Sheet](/Users/alex/.gestalt/stitched-sheet.png) | Verified |",
    ].join("\n");

    const host = new FakeHost(demoWorld(), {});
    const box = document.createElement("div");
    document.body.append(box);
    const root = createRoot(box);
    const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: "test" });
    client.workspaceAssetUrl = async () => ({
      ok: true as const,
      value: {
        assetUrl: {
          relativeUrl: dataUrl,
          expiresAt: Date.now() + 3_600_000,
          imageDimensions: { width: 1600, height: 900 },
        },
      },
    } as unknown as Awaited<ReturnType<typeof client.workspaceAssetUrl>>);
    cleanups.push(() => {
      act(() => root.unmount());
      box.remove();
    });
    await act(async () => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <V1Boundary style={{ width: 672 }}>
            <ChatMarkdown
              text={tableMd}
              cwd="/Users/alex/repo"
              threadRef={{ environmentId: GOAT2_ENVIRONMENT_ID, threadId: "thr-table-img" as never }}
              environmentId={GOAT2_ENVIRONMENT_ID}
              isStreaming={false}
            />
          </V1Boundary>
        </HostProvider>,
      );
    });
    await expect.poll(() => box.querySelector("table td img")).not.toBeNull();
    const table = box.querySelector("table")!;
    const img = table.querySelector("td img") as HTMLImageElement;
    await expect.poll(() => img.complete && img.naturalWidth > 0).toBe(true);

    const imgRect = img.getBoundingClientRect();
    expect(imgRect.width).toBeGreaterThanOrEqual(48);
    expect(imgRect.width).toBeLessThanOrEqual(290);
    expect(imgRect.height).toBeGreaterThan(0);
    expect(imgRect.height).toBeLessThanOrEqual(194);
    expect(table.getBoundingClientRect().width).toBeLessThanOrEqual(672.5);
  });
});

describe("Markdown in a 320px right panel", () => {
  it("switches to the compact pane layout and keeps everything inside the panel", async () => {
    const box = await mount(
      <V1Boundary data-right-panel-column="" style={{ display: "flex", flexDirection: "column", width: 320, height: 900 }}>
        <div className="relative flex min-h-0 min-w-0 flex-1 flex-col" data-right-panel-surface-content="">
          <div data-testid="file-scroller" style={{ overflow: "auto", minHeight: 0, flex: "1 1 0%" }}>
            {/* FileMarkdownPreview's own ChatMarkdown classes (FileMarkdownPreview.tsx:39). */}
            {markdown(BUG_TABLE, "mx-auto max-w-4xl px-6 py-5")}
          </div>
          <div data-pr-detail-body="" data-testid="pr-body" className="text-xs">
            {markdown(["# 변경 요약", "", "본문 문단입니다.", "", "| 항목 | 값 |", "|---|---|", "| 상태 | 열림 |"].join("\n"))}
          </div>
        </div>
      </V1Boundary>,
    );
    const panel = box.querySelector<HTMLElement>("[data-right-panel-column]")!;
    const panelRect = panel.getBoundingClientRect();
    const scroller = box.querySelector<HTMLElement>('[data-testid="file-scroller"]')!;
    const table = scroller.querySelector("table")!;

    // The named pane container answers, so tables take the compact type.
    expect(getComputedStyle(table).fontSize).toBe("13px");
    // The file preview's 24px side padding shrinks with the pane.
    const fileMarkdown = scroller.querySelector<HTMLElement>(".chat-markdown")!;
    expect(Number.parseFloat(getComputedStyle(fileMarkdown).paddingInlineStart)).toBeLessThan(24);
    // Nothing spills sideways: the file scroller, the panel, and the copy bar stay within 320px.
    expect(scroller.scrollWidth).toBeLessThanOrEqual(scroller.clientWidth + 1);
    expect(panel.scrollWidth).toBeLessThanOrEqual(panel.clientWidth + 1);
    const copyButton = scroller.querySelector<HTMLElement>('[aria-label="Copy table"]')!;
    expect(copyButton.getBoundingClientRect().right).toBeLessThanOrEqual(panelRect.right + 0.5);
    // Korean cells stay readable in the narrow pane.
    expect(lineCount(cellWithText(table, "슬라이스"))).toBe(1);
    expect(cellWithText(table, "1. 차트 런타임 사이징·라벨").getBoundingClientRect().width).toBeGreaterThanOrEqual(64);

    // The PR description's heading is scaled for the compact panel, under the 20px chat heading.
    const prHeading = box.querySelector<HTMLElement>('[data-testid="pr-body"] h1')!;
    expect(Number.parseFloat(getComputedStyle(prHeading).fontSize)).toBeLessThan(20);
  });
});

describe("Markdown comparison table inside a GOAT 2 thread timeline pane", () => {
  const FOUR_COL_COMPARISON = [
    "| 비교 항목 | **Platform A** | **Platform B** | **시사점** |",
    "|---|---|---|---|",
    "| **VM 기술 & 단가** | 베어메탈 + gVisor 기본 · 평균 `$0.37/월` (유휴 시 메모리 슬립 → 디스크만 유지) · 무료 `$0` (주 10h) | Firecracker microVM (`<1s` 기동 · 메모리 유지 `<1s` Pause/Resume) · 무료 `$0` (4vCPU/8GiB) · `$20/월+초당 과금` | 메모리 스냅샷 슬립으로 스타터 원가를 월 `$0.3~0.5` 수준까지 압축하고 `<1s` Wake-on-Use 달성 |",
    "| **인증 & 프록시** | Pure BYOS: 영속 볼륨 내 디바이스 인증 · `setup-token` / API 키 env | VM 내 로그인 후 Snapshot 복제 · Org Secrets HTTPS 헤더 치환 프록시 (`GH_TOKEN` 포함) | 전용 VM + E2E Seal + 역방향 프록시로 서버 토큰 0저장 유지 |",
  ].join("\n");

  for (const width of [760, 900] as const) {
    it(`wraps all four columns cleanly inside [data-goat2-timeline-root] at ${width}px without right-edge clipping`, async () => {
      const box = await mount(
        <V1Boundary style={{ width }}>
          <div data-goat2-timeline-root="" style={{ width: "100%" }}>
            <div className="messages-timeline-scroll overflow-x-hidden">
              <div className="chat-content-lane">
                <div data-timeline-row-kind="message" data-message-role="assistant">
                  <div className="px-1">{markdown(FOUR_COL_COMPARISON)}</div>
                </div>
              </div>
            </div>
          </div>
        </V1Boundary>,
      );
      const table = box.querySelector("table")!;
      const viewport = viewportOf(table);
      const headers = [...table.querySelectorAll<HTMLElement>("thead th")];
      expect(headers.length).toBe(4);
      expect(viewport.scrollWidth).toBeLessThanOrEqual(viewport.clientWidth + 1);
      expect(headers[3]!.getBoundingClientRect().right).toBeLessThanOrEqual(
        viewport.getBoundingClientRect().right + 1,
      );
    });
  }
});
