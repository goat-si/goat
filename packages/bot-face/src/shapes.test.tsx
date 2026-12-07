import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { FaceGallery } from "./FaceGallery.tsx";
import { COLORS, DEFAULT_FACE, faceFromId, resolveFaceColorHex, resolveFaceColorKey, SHAPES } from "./shapes.ts";

describe("bot-face shapes", () => {
  it("every shape is a body with two eyes and no GOAT parts (owner FACE FINAL: no horns, tuft or snout)", () => {
    for (const [name, shape] of Object.entries(SHAPES)) {
      expect(shape.body.length, name).toBeGreaterThan(0);
      expect(shape.eyes, name).toHaveLength(2);
      expect(Object.keys(shape).sort(), name).toEqual(["body", "eyes"]);
    }
  });
  it("new faces are plain, and a bot id always gives the same face", () => {
    expect(DEFAULT_FACE.goat).toBe(false);
    expect(faceFromId("a bot")).toEqual(faceFromId("a bot"));
    expect(faceFromId("a bot").goat).toBe(false);
    expect(Object.keys(SHAPES)).toContain(faceFromId("a bot").shape);
  });
  it("the gallery draws every face through the app's face engine", () => {
    const drawn: string[] = [];
    renderToStaticMarkup(<FaceGallery renderFace={(face, size, state) => { drawn.push(`${face.main ? "goat" : face.shape}:${state}`); return <i data-size={size} />; }} />);
    expect(drawn).toContain("goat:idle");
    expect(drawn).toContain("squircle:waiting");
    for (const shape of Object.keys(SHAPES)) expect(drawn).toContain(`${shape}:idle`);
  });
  it("resolves named colors, 3/6-digit CSS hex strings, and falls back to zinc for invalid input", () => {
    expect(resolveFaceColorHex("wheat")).toBe(COLORS.wheat.hex);
    expect(resolveFaceColorHex("  WHEAT ")).toBe(COLORS.wheat.hex);
    expect(resolveFaceColorHex("#D6A23F")).toBe("#D6A23F");
    expect(resolveFaceColorHex(" #d6a23f ")).toBe("#D6A23F");
    expect(resolveFaceColorHex("#12ab34")).toBe("#12AB34");
    expect(resolveFaceColorHex(" #f0a ")).toBe("#F0A");
    expect(resolveFaceColorHex("")).toBe(COLORS.zinc.hex);
    expect(resolveFaceColorHex("unknown")).toBe(COLORS.zinc.hex);
    expect(resolveFaceColorHex("#12345")).toBe(COLORS.zinc.hex);
    expect(resolveFaceColorHex("toString")).toBe(COLORS.zinc.hex);
  });
  it("maps named keys and matching palette hex strings back to COLORS keys", () => {
    expect(resolveFaceColorKey("wheat")).toBe("wheat");
    expect(resolveFaceColorKey("  Ember ")).toBe("ember");
    expect(resolveFaceColorKey("#D6A23F")).toBe("wheat");
    expect(resolveFaceColorKey("#d6a23f")).toBe("wheat");
    expect(resolveFaceColorKey(" #e9782f ")).toBe("ember");
    expect(resolveFaceColorKey("#123456")).toBeNull();
    expect(resolveFaceColorKey("unknown")).toBeNull();
    expect(resolveFaceColorKey("toString")).toBeNull();
  });
});
