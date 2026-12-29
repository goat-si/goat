import { describe, expect, it } from "vitest";
import { assertNever } from "./exhaustive.ts";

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

function missesSquare(shape: Shape): number {
  switch (shape.kind) {
    case "circle":
      return shape.r;
    default:
      // @ts-expect-error -- proves the helper rejects a switch that forgets "square" at typecheck time
      return assertNever(shape, "shape");
  }
}

describe("assertNever", () => {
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
