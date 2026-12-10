import { describe, expect, it } from "vitest";
import { assertNever, exhaustiveDefault } from "./exhaustive.ts";

type Shape = { readonly kind: "circle"; readonly r: number } | { readonly kind: "square"; readonly side: number };

function area(shape: Shape): number {
  switch (shape.kind) {
    case "circle":
      return 3 * shape.r * shape.r;
    case "square":
      return shape.side * shape.side;
    default:
      return assertNever(shape, "shape");
  }
}

function label(kind: Shape["kind"]): string {
  switch (kind) {
    case "circle":
      return "round";
    case "square":
      return "boxy";
    default:
      return exhaustiveDefault(kind, "unknown");
  }
}

function missesSquare(shape: Shape): number {
  switch (shape.kind) {
    case "circle":
      return shape.r;
    default:
      // @ts-expect-error -- proves the helper rejects a switch that forgets "square" at typecheck time
      return assertNever(shape, "shape");
  }
}

function missesSquareLabel(kind: Shape["kind"]): string {
  switch (kind) {
    case "circle":
      return "round";
    default:
      // @ts-expect-error -- proves the fallback helper also rejects an unhandled known variant at typecheck time
      return exhaustiveDefault(kind, "unknown");
  }
}

describe("assertNever", () => {
  it("lets an exhaustive switch run every case", () => {
    expect(area({ kind: "circle", r: 1 })).toBe(3);
    expect(area({ kind: "square", side: 2 })).toBe(4);
  });

  it("throws for a value outside the union, naming only its discriminant", () => {
    const stray = { kind: "triangle", secret: "do-not-echo" } as unknown as Shape;
    expect(() => area(stray)).toThrow("Unhandled shape: an object of triangle");
    expect(() => area(stray)).not.toThrow(/do-not-echo/);
    expect(() => missesSquare({ kind: "square", side: 2 })).toThrow("Unhandled shape: an object of square");
    expect(() => assertNever("x".repeat(100) as never)).toThrow(`Unhandled value: ${"x".repeat(64)}…`);
    expect(() => assertNever(null as never)).toThrow("Unhandled value: null");
    expect(() => assertNever({} as never)).toThrow("Unhandled value: an object");
  });
});

describe("exhaustiveDefault", () => {
  it("returns the fallback for a value a newer build sent", () => {
    expect(label("circle")).toBe("round");
    expect(label("hexagon" as Shape["kind"])).toBe("unknown");
    expect(missesSquareLabel("square")).toBe("unknown");
  });
});
