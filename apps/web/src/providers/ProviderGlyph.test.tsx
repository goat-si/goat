// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { ProviderGlyph } from "@goat2/provider-icons";
import { ACP_LOCAL_PRESETS } from "@goat2/client/provider-meta";
import { Logo } from "./ui.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const mounted: Array<{ root: Root; host: HTMLDivElement }> = [];

afterEach(() => {
  while (mounted.length > 0) {
    const entry = mounted.pop();
    if (!entry) continue;
    act(() => entry.root.unmount());
    entry.host.remove();
  }
  document.documentElement.classList.remove("dark");
  document.documentElement.removeAttribute("data-high-contrast");
});

function mount(node: React.ReactNode): HTMLDivElement {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  mounted.push({ root, host: container });
  act(() => {
    root.render(node);
  });
  return container;
}

describe("ProviderGlyph gradient uniqueness & Logo CDN fallback", () => {
  it("handles antigravity unique gradient IDs and unknown fallback cleanly", () => {
    // antigravity draws the vector mark (no raster <image>), and two marks on one page each paint with their own
    // gradients: every url(#id) resolves to a gradient inside the same <svg>, and no id repeats across the page.
    const ag = mount(
      <>
        <ProviderGlyph driver="antigravity" size={16} />
        <ProviderGlyph driver="antigravity" size={24} />
      </>,
    );
    expect(ag.querySelector("image")).toBeNull();
    const marks = [...ag.querySelectorAll("svg")];
    expect(marks).toHaveLength(2);
    const gradientIds = [...ag.querySelectorAll("linearGradient, radialGradient")].map((gradient) => gradient.id);
    expect(new Set(gradientIds).size).toBe(gradientIds.length);
    for (const mark of marks) {
      const paths = [...mark.querySelectorAll("path")];
      expect(paths.length).toBeGreaterThan(1);
      for (const pathEl of paths) {
        const id = /^url\(#(.+)\)$/.exec(pathEl.getAttribute("fill") ?? "")?.[1];
        expect(id).toBeDefined();
        expect(mark.querySelector(`[id="${id}"]`)?.tagName).toMatch(/^(linearGradient|radialGradient)$/);
      }
    }

    // unknown driver renders initials fallback
    const unknown = mount(<ProviderGlyph driver="custom" size={16} />);
    expect(unknown.textContent).toBe("CU");
  });

  it("recolors monochrome ACP registry icons in Logo to currentColor while leaving multicolor presets untouched", () => {
    // Official ACP Registry CDN icon -> recolored via local SVG feFlood filter
    const cdn = mount(
      <Logo icon={{ url: "https://cdn.agentclientprotocol.com/registry/v1/latest/gemini.svg" }} size={16} />,
    );
    const cdnWrap = cdn.querySelector<HTMLElement>('[data-registry-icon="monochrome"]');
    expect(cdnWrap).not.toBeNull();
    expect(cdnWrap?.style.color).toBe("var(--goat2-ink, #0D0D0D)");
    const cdnFilter = cdnWrap?.querySelector("filter");
    expect(cdnFilter).not.toBeNull();
    expect(cdnFilter?.querySelector("feFlood")?.getAttribute("flood-color")).toBe("currentColor");
    const cdnImg = cdnWrap?.querySelector<HTMLImageElement>("img");
    expect(cdnImg?.getAttribute("src")).toBe("https://cdn.agentclientprotocol.com/registry/v1/latest/gemini.svg");
    expect(cdnImg?.style.filter).toMatch(new RegExp(`^url\\(["']?#${cdnFilter?.id}["']?\\)$`));
    // Fallback monochrome SVG stays visible until the remote icon loads (never a blank slot)
    expect(cdnWrap?.querySelector("[data-provider-fallback-icon]")).not.toBeNull();
    act(() => {
      cdnImg?.dispatchEvent(new Event("load"));
    });
    expect(cdnWrap?.querySelector("[data-provider-fallback-icon]")).toBeNull();

    // Failed CDN icon falls back to the crisp monochrome SVG instead of leaving a blank slot
    const broken = mount(
      <Logo icon={{ url: "https://cdn.agentclientprotocol.com/registry/v1/latest/kimi-code.svg" }} size={16} />,
    );
    const brokenImg = broken.querySelector<HTMLImageElement>("img");
    expect(brokenImg).not.toBeNull();
    act(() => {
      brokenImg?.dispatchEvent(new Event("error"));
    });
    expect(broken.querySelector("img")).toBeNull();
    expect(broken.querySelector("svg[data-provider-fallback-icon]")).not.toBeNull();

    // Generic acpRegistry driver without a brand icon renders the monochrome fallback SVG (not 2-letter initials)
    const acpFallback = mount(<Logo icon={{ driver: "acpRegistry" }} size={16} />);
    expect(acpFallback.querySelector("svg[data-provider-fallback-icon]")).not.toBeNull();
    expect(acpFallback.textContent).toBe("");

    // Explicit dark override on monochrome registry icon pins filter flood color
    const cdnForced = mount(
      <Logo icon={{ url: "https://cdn.agentclientprotocol.com/registry/v1/latest/gemini.svg" }} size={16} dark={false} />,
    );
    expect(cdnForced.querySelector<HTMLElement>('[data-registry-icon="monochrome"]')?.style.color).toBe("rgb(0, 0, 0)");

    // MiniMax Code preset (inline currentColor SVG) -> recolored via local SVG feFlood filter
    const minimax = ACP_LOCAL_PRESETS.find((p) => p.id === "minimax-code");
    expect(minimax).toBeDefined();
    const mm = mount(<Logo icon={{ url: minimax!.iconUrl }} size={16} />);
    expect(mm.querySelector('[data-registry-icon="monochrome"]')).not.toBeNull();

    // Oh My Pi preset (full-color SVG with explicit #0d0d0d / #fafafa / #f97316) -> NOT monochrome-filtered
    const omp = ACP_LOCAL_PRESETS.find((p) => p.id === "omp");
    expect(omp).toBeDefined();
    const ompDom = mount(<Logo icon={{ url: omp!.iconUrl }} size={16} />);
    expect(ompDom.querySelector('[data-registry-icon="monochrome"]')).toBeNull();
    expect(ompDom.querySelector("filter")).toBeNull();
  });
});
