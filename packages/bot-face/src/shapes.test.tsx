import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { FaceGallery } from "./FaceGallery.tsx";
import { DEFAULT_FACE, faceFromId, SHAPES } from "./shapes.ts";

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
});
