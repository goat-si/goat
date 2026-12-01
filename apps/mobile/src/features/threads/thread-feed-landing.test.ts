import { expect, it } from "vite-plus/test";
import {
  feedHasLanded,
  feedHeaderHidden,
  feedLoadingOverlayLabel,
  shouldAutoLoadEarlierHistory,
} from "./thread-feed-landing";

it("keeps a nonempty feed header hidden until its list is laid out", () => {
  expect(feedHeaderHidden(true, false)).toBe(true);
  expect(feedHeaderHidden(true, true)).toBe(false);
  expect(feedHeaderHidden(false, false)).toBe(false);
});

it("waits for actual end landing while allowing explicit jumps and manual scrolling", () => {
  expect(
    feedHasLanded({ loaded: true, distanceFromEnd: 500, followsEnd: true, jumping: false }),
  ).toBe(false);
  expect(
    feedHasLanded({ loaded: true, distanceFromEnd: 2, followsEnd: true, jumping: false }),
  ).toBe(true);
  expect(
    feedHasLanded({ loaded: true, distanceFromEnd: 500, followsEnd: false, jumping: false }),
  ).toBe(true);
  expect(
    feedHasLanded({ loaded: true, distanceFromEnd: 500, followsEnd: true, jumping: true }),
  ).toBe(true);
  expect(
    feedHasLanded({ loaded: false, distanceFromEnd: 0, followsEnd: true, jumping: false }),
  ).toBe(false);
});

it("does not reveal a feed before its viewport and content have been measured", () => {
  expect(
    feedHasLanded({
      loaded: true,
      distanceFromEnd: 0,
      followsEnd: true,
      jumping: false,
      measured: false,
    }),
  ).toBe(false);
});

it("shows a loading overlay instead of a blank screen during loading or settling", () => {
  expect(
    feedLoadingOverlayLabel({
      presentationKind: "loading",
      queuedCount: 0,
      settling: false,
    }),
  ).toBe("Loading messages…");
  expect(
    feedLoadingOverlayLabel({
      presentationKind: "ready",
      queuedCount: 0,
      settling: true,
    }),
  ).toBe("Loading messages…");
  expect(
    feedLoadingOverlayLabel({
      presentationKind: "ready",
      queuedCount: 0,
      settling: false,
    }),
  ).toBeNull();
  expect(
    feedLoadingOverlayLabel({
      presentationKind: "loading",
      queuedCount: 1,
      settling: false,
    }),
  ).toBeNull();
});

it("auto-loads earlier history only after landing when the user scrolls near the top", () => {
  expect(
    shouldAutoLoadEarlierHistory({
      settling: false,
      listLoaded: true,
      followsEnd: false,
      hasMoreHistory: true,
      loading: false,
      hasError: false,
      distanceFromTop: 120,
      contentLength: 1800,
      scrollLength: 800,
    }),
  ).toBe(true);
  // Never fires during initial settling or while following the bottom
  expect(
    shouldAutoLoadEarlierHistory({
      settling: true,
      listLoaded: true,
      followsEnd: false,
      hasMoreHistory: true,
      loading: false,
      hasError: false,
      distanceFromTop: 0,
      contentLength: 1800,
      scrollLength: 800,
    }),
  ).toBe(false);
  expect(
    shouldAutoLoadEarlierHistory({
      settling: false,
      listLoaded: true,
      followsEnd: true,
      hasMoreHistory: true,
      loading: false,
      hasError: false,
      distanceFromTop: 0,
      contentLength: 1800,
      scrollLength: 800,
    }),
  ).toBe(false);
  // Pauses on error or in-flight load
  expect(
    shouldAutoLoadEarlierHistory({
      settling: false,
      listLoaded: true,
      followsEnd: false,
      hasMoreHistory: true,
      loading: false,
      hasError: true,
      distanceFromTop: 0,
      contentLength: 1800,
      scrollLength: 800,
    }),
  ).toBe(false);
});
