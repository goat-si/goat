// The account number on a provider mark: nothing for the default account, a real cutout for every other one.
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { ProviderGlyph } from "@goat2/provider-icons";
import { Logo } from "./ui.tsx";

const html = (node: React.ReactElement) => renderToStaticMarkup(node);

describe("provider mark account number", () => {
  it.each(["codex", "claudeAgent", "antigravity", "grok", "cursor"])("draws the default %s account exactly like the plain mark", (driver) => {
    const plain = html(<ProviderGlyph driver={driver} size={13} />);
    expect(html(<ProviderGlyph driver={driver} size={13} accountIndex={1} />)).toBe(plain);
    expect(html(<ProviderGlyph driver={driver} size={13} accountIndex={undefined} />)).toBe(plain);
    expect(html(<Logo icon={{ driver }} size={13} accountIndex={1} />)).toBe(html(<Logo icon={{ driver }} size={13} />));
    expect(plain).not.toContain("<mask");
  });

  it.each([2, 3])("cuts account %i out of the mark's corner and keeps the size", (accountIndex) => {
    const out = html(<ProviderGlyph driver="codex" size={13} accountIndex={accountIndex} />);
    expect(out).toMatch(/^<svg width="13" height="13" viewBox="0 0 100 100"/);
    expect(out).toContain('<rect x="48" y="42" width="52" height="58" rx="14" fill="black">');
    expect(out).toMatch(new RegExp("<text[^>]*>" + accountIndex + "</text>"));
    const id = /<mask id="([^"]+)"/.exec(out)?.[1] ?? "";
    expect(id).toMatch(/^[a-zA-Z0-9_-]+$/);
    expect(out).toContain('mask="url(#' + id + ')"');
  });

  it("keeps the brand's own viewBox and theme colours inside the cutout", () => {
    const plain = html(<ProviderGlyph driver="grok" size={100} />);
    const viewBox = /viewBox="([^"]+)"/.exec(plain)?.[1];
    const out = html(<ProviderGlyph driver="grok" size={13} accountIndex={2} />);
    expect(out).toContain('width="100" height="100" viewBox="' + viewBox + '"');
    expect(out).toContain("--goat2-icon-dark");
  });

  it("gives logos beside each other different mask ids", () => {
    const out = html(<div><Logo icon={{ driver: "codex" }} accountIndex={2} /><Logo icon={{ driver: "codex" }} accountIndex={3} /></div>);
    const ids = [...out.matchAll(/<mask id="([^"]+)"/g)].map((m) => m[1]);
    expect(ids).toHaveLength(2);
    expect(new Set(ids).size).toBe(2);
  });

  it("shows 9+ in a wider cutout from the tenth account, and stays valid SVG for a driver without a mark", () => {
    const out = html(<ProviderGlyph driver="codex" accountIndex={12} />);
    expect(out).toContain(">9+</text>");
    expect(out).toContain('<rect x="26" y="42" width="74"');
    const unknown = html(<ProviderGlyph driver="zeta" accountIndex={2} />);
    expect(unknown).toContain(">ZE</text>");
    expect(unknown).not.toContain("<span");
  });
});
