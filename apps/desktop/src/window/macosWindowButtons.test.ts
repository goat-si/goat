import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  MACOS_WINDOW_BUTTON_RADIUS,
  MACOS_WINDOW_BUTTON_X,
  macosGenerationFromSystemVersion,
  macosWindowButtonsRightEdge,
  readMacosTitlebarMetrics,
} from "./macosWindowButtons.ts";

describe("macOS generation", () => {
  it("splits macOS 15 Sequoia (Darwin 24) from macOS 26 Tahoe (Darwin 25) and later, macOS 27 included", () => {
    assert.equal(macosGenerationFromSystemVersion("15.7.1"), "sequoia");
    assert.equal(macosGenerationFromSystemVersion("14.0"), "sequoia");
    assert.equal(macosGenerationFromSystemVersion("26.0"), "tahoe");
    assert.equal(macosGenerationFromSystemVersion("26.6.2"), "tahoe");
    assert.equal(macosGenerationFromSystemVersion("27.0"), "tahoe");
    assert.equal(macosGenerationFromSystemVersion("10.15.7"), null);
    assert.equal(macosGenerationFromSystemVersion(""), null);
    assert.equal(macosGenerationFromSystemVersion(26), null);
  });
});

describe("macOS window button geometry", () => {
  it("keeps x = 16 and the Tahoe-measured radius 7 on every generation", () => {
    assert.equal(MACOS_WINDOW_BUTTON_X, 16);
    assert.equal(MACOS_WINDOW_BUTTON_RADIUS, 7);
  });

  it("ends the green button at 76 pt on Tahoe (14 pt buttons, 9 pt gaps) and 70 pt before Tahoe", () => {
    assert.equal(macosWindowButtonsRightEdge("tahoe"), 76);
    assert.equal(macosWindowButtonsRightEdge("sequoia"), 70);
    assert.deepEqual(readMacosTitlebarMetrics("26.6.2"), { generation: "tahoe", buttonsRightEdge: 76 });
    assert.deepEqual(readMacosTitlebarMetrics("15.7"), { generation: "sequoia", buttonsRightEdge: 70 });
    assert.equal(readMacosTitlebarMetrics("not a version"), null);
  });
});
