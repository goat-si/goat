// @vitest-environment jsdom
import { createElement } from "react";
import { afterEach, expect, it } from "vitest";
import { createTestDom } from "../test/virtualListLayout.ts";
import { AppsCatalog } from "./AppsCatalog.tsx";
import { OFFICIAL_APPS_CATALOG } from "./catalog.ts";
import type { InstalledGoatApp } from "./types.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const { cleanup, render } = createTestDom();
afterEach(cleanup);

/** Every commit that GOAT ever installed, the last one is the pin. Only add to the end, here and in catalog.ts, or people stay with an old one. */
const PINS: Record<string, readonly string[]> = {
  "goat-canvas": ["9559ecbf28202a21d410ec4f3f15d07d703df015", "11f297f1e4014e0a1c8bc4626552e32bb1e8594e"],
  "goat-novel": ["d2d4cca43c3be7733287c5f9def7b25bfa4e17ba", "f6771f11af89dc5630ec8436922c156a30ba5992"],
};

it.each(OFFICIAL_APPS_CATALOG)("offers the update of $id to everybody who has an earlier pin, and to nobody else", ({ id, formerShas, pinnedSha, manifest }) => {
  expect([...formerShas, pinnedSha]).toEqual(PINS[id]);
  const shows = (commitSha?: string) => {
    const app = { manifest, source: { commitSha } } as unknown as InstalledGoatApp;
    const card = render(createElement(AppsCatalog, { installed: new Map(commitSha ? [[id, app]] : []) })).querySelector('[data-catalog-app="' + id + '"]');
    return [...card!.querySelectorAll("button")].map((button) => button.textContent);
  };
  for (const former of formerShas) expect(shows(former)).toEqual(["Open", "Update"]);
  expect([shows(pinnedSha), shows("c".repeat(40)), shows()]).toEqual([["Open"], ["Open"], ["Install"]]);
});
