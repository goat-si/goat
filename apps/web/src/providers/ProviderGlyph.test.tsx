// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import path from "node:path";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import {
  AvatarWithChip,
  ProviderChip,
  ProviderGlyph,
  asideIcon,
  cursorIcon,
  devinCloudIcon,
  fxIcon,
  grokIcon,
  museIcon,
  omoIcon,
  opencodeIcon,
  piIcon,
  type ProviderIcon,
} from "@goat2/provider-icons";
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

const DEF_DRIVERS: ReadonlyArray<readonly [string, ProviderIcon]> = [
  ["aside", asideIcon],
  ["cursor", cursorIcon],
  ["cursorCloud", cursorIcon],
  ["opencode", opencodeIcon],
  ["pi", piIcon],
  ["omo", omoIcon],
  ["grok", grokIcon],
  ["fx", fxIcon],
  ["muse", museIcon],
  ["devinCloud", devinCloudIcon],
];

describe("ProviderGlyph automatic theme-aware fills & explicit dark overrides", () => {
  it("emits theme-aware --goat2-icon-light / --goat2-icon-dark and per-path CSS vars for every DefIcon driver when dark is omitted", () => {
    for (const [driver, def] of DEF_DRIVERS) {
      const container = mount(<ProviderGlyph driver={driver} size={16} />);
      const svg = container.querySelector("svg");
      expect(svg, `${driver} should render an <svg>`).not.toBeNull();
      expect(svg?.hasAttribute("data-goat2-provider-icon"), `${driver} should opt into auto theme CSS`).toBe(true);
      expect(svg?.getAttribute("fill")).toBe(def.fill.light);
      expect(svg?.style.getPropertyValue("--goat2-icon-light")).toBe(def.fill.light);
      expect(svg?.style.getPropertyValue("--goat2-icon-dark")).toBe(def.fill.dark);

      const paths = [...(svg?.querySelectorAll("path") ?? [])];
      expect(paths.length).toBe(def.paths.length);
      def.paths.forEach((pathDef, index) => {
        const pathEl = paths[index]!;
        if (pathDef.gradient) {
          expect(pathEl.hasAttribute("data-goat2-provider-path")).toBe(false);
          expect(pathEl.getAttribute("fill")).toMatch(/^url\(#.+\)$/);
        } else if (pathDef.fill) {
          expect(pathEl.hasAttribute("data-goat2-provider-path")).toBe(true);
          expect(pathEl.getAttribute("fill")).toBe(pathDef.fill.light);
          expect(pathEl.style.getPropertyValue("--goat2-path-light")).toBe(pathDef.fill.light);
          expect(pathEl.style.getPropertyValue("--goat2-path-dark")).toBe(pathDef.fill.dark);
        } else {
          expect(pathEl.hasAttribute("data-goat2-provider-path")).toBe(false);
          expect(pathEl.getAttribute("fill")).toBeNull();
        }
      });
    }
  });

  it("honors explicit dark={true} and dark={false} overrides on every DefIcon driver without auto theme attributes", () => {
    for (const [driver, def] of DEF_DRIVERS) {
      for (const dark of [false, true]) {
        const container = mount(<ProviderGlyph driver={driver} size={16} dark={dark} />);
        const svg = container.querySelector("svg");
        expect(svg).not.toBeNull();
        expect(svg?.hasAttribute("data-goat2-provider-icon")).toBe(false);

        const paths = [...(svg?.querySelectorAll("path") ?? [])];
        expect(paths.length).toBe(def.paths.length);
        def.paths.forEach((pathDef, index) => {
          const pathEl = paths[index]!;
          expect(pathEl.hasAttribute("data-goat2-provider-path")).toBe(false);
          if (pathDef.gradient) {
            expect(pathEl.getAttribute("fill")).toMatch(/^url\(#.+\)$/);
          } else {
            const expected = (dark ? pathDef.fill?.dark : pathDef.fill?.light) ?? (dark ? def.fill.dark : def.fill.light);
            expect(pathEl.getAttribute("fill")).toBe(expected);
          }
        });
      }
    }
  });

  it("handles codex (OpenAI), claude variants, antigravity, and unknown fallback cleanly", () => {
    // codex auto mode
    const codexAuto = mount(<ProviderGlyph driver="codex" size={16} />);
    const codexSvg = codexAuto.querySelector("svg");
    expect(codexSvg?.hasAttribute("data-goat2-provider-icon")).toBe(true);
    expect(codexSvg?.getAttribute("fill")).toBe("#000");
    expect(codexSvg?.style.getPropertyValue("--goat2-icon-light")).toBe("#000");
    expect(codexSvg?.style.getPropertyValue("--goat2-icon-dark")).toBe("#fff");

    // codex explicit dark={true}
    const codexDark = mount(<ProviderGlyph driver="codex" size={16} dark={true} />);
    const codexDarkSvg = codexDark.querySelector("svg");
    expect(codexDarkSvg?.hasAttribute("data-goat2-provider-icon")).toBe(false);
    expect(codexDarkSvg?.getAttribute("fill")).toBe("#fff");
    expect(codexDarkSvg?.style.fill).toBe("rgb(255, 255, 255)");

    // codex explicit dark={false}
    const codexLight = mount(<ProviderGlyph driver="codex" size={16} dark={false} />);
    const codexLightSvg = codexLight.querySelector("svg");
    expect(codexLightSvg?.hasAttribute("data-goat2-provider-icon")).toBe(false);
    expect(codexLightSvg?.getAttribute("fill")).toBe("#000");
    expect(codexLightSvg?.style.fill).toBe("rgb(0, 0, 0)");

    // claude variants keep brand fill
    for (const driver of ["claude", "claudeAgent", "claudeCloud"]) {
      const container = mount(<ProviderGlyph driver={driver} size={16} />);
      const svg = container.querySelector("svg");
      expect(svg?.getAttribute("fill")).toBe("#d97757");
      expect(svg?.hasAttribute("data-goat2-provider-icon")).toBe(false);
    }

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

    // unknown driver renders initials fallback (auto inherits, explicit dark pins color)
    const unknown = mount(<ProviderGlyph driver="custom" size={16} />);
    expect(unknown.textContent).toBe("CU");
    expect((unknown.firstElementChild as HTMLElement | null)?.style.color).toBe("");
    const unknownLight = mount(<ProviderGlyph driver="custom" size={16} dark={false} />);
    expect((unknownLight.firstElementChild as HTMLElement | null)?.style.color).toBe("rgb(0, 0, 0)");
    const unknownDark = mount(<ProviderGlyph driver="custom" size={16} dark={true} />);
    expect((unknownDark.firstElementChild as HTMLElement | null)?.style.color).toBe("rgb(255, 255, 255)");
  });

  it("defines non-!important light & html.dark provider icon fill rules in app.css", () => {
    const appCss = readFileSync(path.resolve(import.meta.dirname, "../app.css"), "utf8");
    expect(appCss).toMatch(/\[data-goat2-provider-icon\]\s*\{\s*fill:\s*var\(--goat2-icon-light\);?\s*\}/);
    expect(appCss).toMatch(/html\.dark\s+\[data-goat2-provider-icon\]\s*\{\s*fill:\s*var\(--goat2-icon-dark\);?\s*\}/);
    expect(appCss).toMatch(/\[data-goat2-provider-path\]\s*\{\s*fill:\s*var\(--goat2-path-light\);?\s*\}/);
    expect(appCss).toMatch(/html\.dark\s+\[data-goat2-provider-path\]\s*\{\s*fill:\s*var\(--goat2-path-dark\);?\s*\}/);
    expect(appCss).toContain("--goat2-popover-selected: #E0E4EB;");
    expect(appCss).toContain("--goat2-popover-selected: #3C3E44;");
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

  it("uses a theme token default ringColor in ProviderChip / AvatarWithChip and forwards explicit dark override", () => {
    const chipAuto = mount(<ProviderChip driver="cursor" />);
    const outer = chipAuto.firstElementChild as HTMLElement | null;
    expect(outer?.style.background).toContain("var(--goat2-surface-subtle, #F7F7F8)");
    expect(chipAuto.querySelector("svg")?.hasAttribute("data-goat2-provider-icon")).toBe(true);

    const avatarForced = mount(
      <AvatarWithChip driver="pi" ringColor="#FFFFFF" dark={false}>
        <span />
      </AvatarWithChip>,
    );
    const piSvg = avatarForced.querySelector("svg");
    expect(piSvg?.hasAttribute("data-goat2-provider-icon")).toBe(false);
    expect(piSvg?.querySelector("path")?.getAttribute("fill")).toBe("#0F0F0F");
  });
});
