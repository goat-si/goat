import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { terminalUrlCard } from "./terminalUrlCard.ts";

const fetchSpy = vi.fn();
beforeEach(() => vi.stubGlobal("fetch", fetchSpy));
afterEach(() => { vi.unstubAllGlobals(); fetchSpy.mockReset(); });

describe("terminalUrlCard", () => {
  it("names the host that would really open", () => {
    expect(terminalUrlCard("https://docs.example.com/guide?x=1#top")).toEqual({ host: "docs.example.com", url: "https://docs.example.com/guide?x=1#top" });
    expect(terminalUrlCard("http://localhost:5733/a")?.host).toBe("localhost:5733");
    expect(terminalUrlCard("https://good.example@evil.example/login")?.host).toBe("evil.example");
  });

  it("shows a look-alike host in its encoded form and hidden characters as codes", () => {
    expect(terminalUrlCard("https://\u0430pple.com/")?.host).toBe("xn--pple-43d.com");
    const card = terminalUrlCard("https://a.example/\u202Egnp.exe");
    expect(card?.url).toBe("https://a.example/%E2%80%AEgnp.exe");
  });

  it.each(["javascript:alert(1)", "file:///etc/passwd", "ftp://a.example/", "https://", "src/app.ts:12", ""])("has no card for %s", (text) => {
    expect(terminalUrlCard(text)).toBeNull();
  });

  it("asks no server anything", () => {
    terminalUrlCard("http://169.254.169.254/latest/meta-data/");
    expect(fetchSpy).not.toHaveBeenCalled();
  });
});
