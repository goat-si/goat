// @vitest-environment jsdom
import { createElement } from "react";
import { afterEach, expect, it } from "vitest";
import { createTestDom } from "../test/virtualListLayout.ts";
import official from "../../../../crates/goat2-host-ports/src/apps/official_apps.json";
import { AppsCatalog } from "./AppsCatalog.tsx";
import { OFFICIAL_APPS_CATALOG } from "./catalog.ts";
import type { InstalledGoatApp } from "./types.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const { cleanup, render } = createTestDom();
afterEach(cleanup);

it.each(OFFICIAL_APPS_CATALOG)("offers the update of $id to everybody who has an earlier pin, and to nobody else", ({ id, formerShas, pinnedSha, manifest, repoUrl }) => {
  // The host offers releases to the same commits. Only add to the end, here and there, or people stay with an old one.
  expect(official.find((app) => app.id === id)).toEqual({ id, repo: repoUrl.replace("https://github.com/", ""), commits: [...formerShas, pinnedSha] });
  const shows = (commitSha?: string, other: object = {}) => {
    const app = { manifest, source: { commitSha, repoUrl }, ...other } as unknown as InstalledGoatApp;
    const card = render(createElement(AppsCatalog, { installed: new Map(commitSha ? [[id, app]] : []) })).querySelector('[data-catalog-app="' + id + '"]');
    return [...card!.querySelectorAll("button")].map((button) => button.textContent);
  };
  for (const former of formerShas) {
    expect(shows(former)).toEqual(["Open", "Update"]);
    // The person's own files would win over the new ones, and a fork may not have the commit.
    expect(shows(former, { remix: { modifiedFiles: ["dist/index.html"] } })).toEqual(["Open"]);
    expect(shows(former, { source: { commitSha: former, repoUrl: "https://github.com/somebody/fork" } })).toEqual(["Open"]);
  }
  expect([shows(pinnedSha), shows("c".repeat(40)), shows()]).toEqual([["Open"], ["Open"], ["Install"]]);
});
