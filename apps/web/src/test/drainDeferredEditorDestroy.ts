import { afterAll, vi } from "vitest";

// jsdom lacks Element.prototype.getAnimations, which Base UI's ScrollArea calls on a deferred timer
// (getFiniteAnimations) after mount/scroll. Install the standard no-op polyfill once for jsdom unit tests.
if (typeof Element !== "undefined" && typeof Element.prototype.getAnimations !== "function") {
  Element.prototype.getAnimations = () => [];
}
// With getAnimations defined, Base UI's useAnimationsFinished waits a frame plus a promise before it unmounts a
// closing popup (Menu, Popover, Dialog, Tooltip), so tests that assert right after close saw the popup still
// mounted with data-ending-style. jsdom runs no CSS animations; Base UI's own switch restores the immediate unmount
// it did before the polyfill. ScrollArea's direct getAnimations call still gets the polyfill above.
(globalThis as typeof globalThis & { BASE_UI_ANIMATIONS_DISABLED?: boolean }).BASE_UI_ANIMATIONS_DISABLED = true;

// @tiptap/react destroys an unmounted editor on a 1 ms timer (EditorInstanceManager.scheduleDestroy). When a jsdom
// file's last step unmounts a composer, that timer can fire after vitest has torn the jsdom environment down, and
// Editor.destroy() throws "document is not defined" as an unhandled error that fails the run (CI Web & Desktop on
// goat2 22627f5b4d8, composerContextRecords.test.ts). Timers with the same delay fire in the order they were set, so
// one 1 ms timer set after the file's own tests and hooks lets every pending deferred destroy run while the document
// still exists. Setup-file hooks run after the test file's own after-hooks. Fake timers never fire after teardown, so
// a file that leaves them installed has nothing to drain.
afterAll(async () => {
  if (typeof document === "undefined" || vi.isFakeTimers()) return;
  await new Promise<void>((resolve) => {
    setTimeout(resolve, 1);
  });
});
