import "./app.css";
import { afterEach, expect, it } from "vitest";
import { PIERRE_TREE_UNSAFE_CSS } from "./pierre-tree-theme.ts";

afterEach(() => {
  document.documentElement.removeAttribute("data-reduced-motion");
  document.body.replaceChildren();
});

it("the file tree's loading mark turns, and rests with the app's Reduce motion switch", () => {
  const host = document.createElement("div");
  document.body.append(host);
  const tree = host.attachShadow({ mode: "open" });
  tree.innerHTML = "<style>" + PIERRE_TREE_UNSAFE_CSS + "</style><svg data-icon-name=\"goat-tree-icon-loading\"></svg>";
  const mark = tree.querySelector("svg")!;
  expect(getComputedStyle(mark).animationName).toBe("goat-tree-spin");
  expect(mark.getAnimations()).toHaveLength(1);

  document.documentElement.setAttribute("data-reduced-motion", "true");
  expect(getComputedStyle(mark).animationName).toBe("none");
  expect(mark.getAnimations()).toHaveLength(0);

  document.documentElement.removeAttribute("data-reduced-motion");
  expect(getComputedStyle(mark).animationName).toBe("goat-tree-spin");
});
