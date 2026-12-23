import { afterEach, expect, it, vi } from "vitest";
import { noteIdleReclaimCandidate } from "../lib/idleMemoryReclaim.ts";
import {
  BROWSER_TAB_POSTER_MAX_DATA_URL_LENGTH, forgetBrowserTabPoster, MAX_BROWSER_TAB_POSTER_CHARS, MAX_BROWSER_TAB_POSTERS, readBrowserTabPoster,
  rememberBrowserTabPoster, subscribeBrowserTabPosters,
} from "./browserTabPosters.ts";

const poster = (length = 100) => ({ dataUrl: "x".repeat(length), width: 1, height: 1 });
const ids = Array.from({ length: 40 }, (_, i) => "tab-" + i);
const kept = () => ids.filter((id) => readBrowserTabPoster(id) !== null);
afterEach(() => { for (const id of ids) forgetBrowserTabPoster(id); });

it("keeps the newest posters within a count and a total size", () => {
  for (const id of ids.slice(0, MAX_BROWSER_TAB_POSTERS)) rememberBrowserTabPoster(id, poster());
  // Remembered again: the newest now.
  rememberBrowserTabPoster("tab-0", poster());
  rememberBrowserTabPoster("tab-16", poster());
  expect(kept()).toEqual(["tab-0", ...ids.slice(2, 17)]);
  for (const id of ids.slice(20, 36)) rememberBrowserTabPoster(id, poster(BROWSER_TAB_POSTER_MAX_DATA_URL_LENGTH));
  const fit = Math.floor(MAX_BROWSER_TAB_POSTER_CHARS / BROWSER_TAB_POSTER_MAX_DATA_URL_LENGTH);
  expect(fit).toBeLessThan(MAX_BROWSER_TAB_POSTERS);
  expect(kept()).toEqual(ids.slice(36 - fit, 36));
});

it("keeps the four newest while the window is hidden, none when memory runs low, and says so once", () => {
  for (const id of ids.slice(0, 6)) rememberBrowserTabPoster(id, poster());
  const heard = vi.fn();
  const stop = subscribeBrowserTabPosters(heard);
  noteIdleReclaimCandidate("thread-switch");
  expect(heard).not.toHaveBeenCalled();
  noteIdleReclaimCandidate("window-hidden");
  noteIdleReclaimCandidate("window-hidden");
  expect(kept()).toEqual(ids.slice(2, 6));
  expect(heard).toHaveBeenCalledTimes(1);
  noteIdleReclaimCandidate("memory-watchdog");
  expect(kept()).toEqual([]);
  expect(heard).toHaveBeenCalledTimes(2);
  stop();
});
