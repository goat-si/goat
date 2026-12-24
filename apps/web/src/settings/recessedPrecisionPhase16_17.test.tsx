// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import path from "node:path";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { Badge } from "../components/ui/badge";
import { Button } from "../components/ui/button";
import { Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyTitle } from "../components/ui/empty";
import { GroupedCard } from "../components/ui/grouped-card";
import { Skeleton } from "../components/ui/skeleton";
import { SettingsGroup } from "../components/settings/SettingsGroup";
import { FONT, Row, Toggle, text } from "../providers/ui.tsx";
import { InboxDetail } from "../inbox/InboxDecisionDetail";
import { setGoat2InboxSource } from "../inbox/source";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

afterEach(() => {
  document.body.innerHTML = "";
  setGoat2InboxSource({ connected: true, waiting: [], unwatched: [], cards: {}, threads: {} });
});

describe("Recessed Precision Phase 16 & 17 invariants", () => {
  it("enforces 12px floor and semantic font/tokens in providers/ui.tsx", () => {
    expect(FONT).toContain("var(--font-sans");
    const clamped = text(11);
    expect(clamped.fontSize).toBe(12);
    expect(clamped.lineHeight).toBe("17px");

    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    act(() => {
      root.render(
        <Row label="Setting">
          <Toggle on label="Enable test" />
        </Row>,
      );
    });
    const field = host.querySelector<HTMLElement>('[data-settings-field]');
    expect(field?.style.minHeight).toBe("44px");
    const thumb = host.querySelector<HTMLElement>('[data-settings-toggle-thumb]');
    expect(thumb?.style.transform).toBe("translateX(12px)");
    expect(thumb?.style.transition).toBe("");
    act(() => root.unmount());
  });

  it("unifies GroupedCard / SettingsGroup well and removes EmptyMedia ghost tiles and Skeleton infinite loop", () => {
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    act(() => {
      root.render(
        <>
          <GroupedCard data-testid="gc">
            <div>Row 1</div>
          </GroupedCard>
          <SettingsGroup data-testid="sg">
            <div>Row 2</div>
          </SettingsGroup>
          <Empty size="compact">
            <EmptyHeader>
              <EmptyMedia variant="icon">
                <svg aria-hidden="true" />
              </EmptyMedia>
              <EmptyTitle>No items</EmptyTitle>
              <EmptyDescription>Create one to begin.</EmptyDescription>
            </EmptyHeader>
          </Empty>
          <Skeleton data-testid="sk" className="h-4 w-24" />
          <Badge size="sm" data-testid="bdg">
            Tag
          </Badge>
          <Button size="micro" data-testid="btn">
            Action
          </Button>
        </>,
      );
    });

    const gc = host.querySelector<HTMLElement>('[data-testid="gc"]');
    const sg = host.querySelector<HTMLElement>('[data-testid="sg"]');
    for (const card of [gc, sg]) {
      expect(card?.className).toContain("bg-(--surface-card)");
      expect(card?.className).toContain("rounded-(--radius-card)");
      expect(card?.className).not.toMatch(/(?:^|\s)(?:border|shadow)(?:-|\s|$)/);
    }
    expect(sg?.getAttribute("data-slot")).toBe("settings-group");

    // EmptyMedia has zero decorative rotated ghost tiles
    const media = host.querySelector<HTMLElement>('[data-slot="empty-media"]');
    expect(media?.querySelectorAll("[aria-hidden='true']").length).toBe(1); // only the <svg>
    expect(media?.innerHTML).not.toContain("rotate-10");

    // Skeleton has zero per-bar animate-skeleton infinite loop
    const sk = host.querySelector<HTMLElement>('[data-testid="sk"]');
    expect(sk?.className).not.toContain("animate-skeleton");

    // Badge sm & Button micro stay >= 12px
    const bdg = host.querySelector<HTMLElement>('[data-testid="bdg"]');
    expect(bdg?.className).toContain("text-[max(12px,0.75rem)]");
    expect(bdg?.className).not.toContain("text-[.625rem]");

    const btn = host.querySelector<HTMLElement>('[data-testid="btn"]');
    expect(btn?.className).toContain("text-[max(12px,0.75rem)]");
    expect(btn?.className).not.toContain("text-[11px]");
    expect(btn?.className).not.toContain("will-change");

    act(() => root.unmount());
  });

  it("keeps zero sub-12px font sizes in board.css and zero per-bar infinite skeleton loops in settings CSS", () => {
    const boardCss = readFileSync(path.resolve(import.meta.dirname, "../board/board.css"), "utf8");
    const sub12Matches = [...boardCss.matchAll(/font-size:\s*([0-9]+(?:\.[0-9]+)?)px/g)]
      .map((match) => Number(match[1]))
      .filter((size) => size < 12);
    expect(sub12Matches).toEqual([]);

    const settingsCss = readFileSync(path.resolve(import.meta.dirname, "./settingsChrome.css"), "utf8");
    expect(settingsCss).not.toMatch(/settings-skeleton-pulse/);

    const memoryCss = readFileSync(path.resolve(import.meta.dirname, "./memory/memoryStyles.css"), "utf8");
    expect(memoryCss).not.toMatch(/memory-skeleton-pulse/);
  });

  it("gates FleetGraph animations off when idle and eliminates 8px/10px labels and raw #0169CC hex", () => {
    const fleetGraphSrc = readFileSync(
      path.resolve(import.meta.dirname, "../components/fleet/FleetGraph.tsx"),
      "utf8",
    );
    expect(fleetGraphSrc).not.toMatch(/\btext-(?:3xs|4xs)\b/);
    expect(fleetGraphSrc).not.toContain("#0169CC");
    expect(fleetGraphSrc).toContain('live > 0 && !reduced && "fleet-orbit"');
    expect(fleetGraphSrc).toContain('live > 0 && !reduced && "fleet-spin"');
    expect(fleetGraphSrc).toContain("IntersectionObserver");
  });

  it("renders a UX-STATE-01 offline state in InboxDetail when disconnected", () => {
    setGoat2InboxSource({ connected: false, waiting: [], unwatched: [], cards: {}, threads: {} });
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    act(() => {
      root.render(
        <InboxDetail
          selectedKey={null}
          onSelectKey={() => {}}
          query=""
          filter="all"
          onOpenThread={() => {}}
        />,
      );
    });
    const offline = host.querySelector('[data-inbox-offline]');
    expect(offline).not.toBeNull();
    expect(host.querySelector('[data-inbox-empty]')).toBeNull();
    act(() => root.unmount());
  });
});
