import { describe, expect, it } from "vite-plus/test";
import { GIT_PULL_UNAVAILABLE_HINT, pullLatestRow } from "./gitPullAvailability";

const base = { behindCount: 2, canWriteSourceControl: true, busy: false, isRepo: true };

describe("pullLatestRow", () => {
  it("stays disabled with the web hint until the host advertises gitPull", () => {
    expect(pullLatestRow({ ...base, gitPullSupported: false })).toEqual({
      description: GIT_PULL_UNAVAILABLE_HINT,
      disabled: true,
    });
  });

  it("offers Pull with the behind count once the host serves it", () => {
    expect(pullLatestRow({ ...base, gitPullSupported: true })).toEqual({
      description: "2 commits behind upstream",
      disabled: false,
    });
    expect(pullLatestRow({ ...base, behindCount: 1, gitPullSupported: true }).description).toBe(
      "1 commit behind upstream",
    );
  });

  it("keeps the write-permission reason first", () => {
    expect(pullLatestRow({ ...base, canWriteSourceControl: false, gitPullSupported: true })).toEqual({
      description: "This connection cannot change source control.",
      disabled: true,
    });
  });
});
