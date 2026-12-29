import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, it, mock } from "node:test";
import { openWindowDate, readUpdateWindow, watchUpdateWindow } from "./updateWindow.ts";

describe("the update window in the host's settings (#7237)", () => {
  let dir = "";
  beforeEach(() => { dir = mkdtempSync(join(tmpdir(), "goat2-window-")); });
  afterEach(() => rmSync(dir, { recursive: true, force: true }));
  const read = (text: string) => {
    writeFileSync(join(dir, "settings.json"), text);
    return readUpdateWindow(dir);
  };
  const night = { startMinute: 240, endMinute: 300 };

  it("is there only with automatic app updates on", () => {
    assert.deepEqual(read(JSON.stringify({ automaticUpdateWindow: night })), night);
    assert.deepEqual(read(JSON.stringify({ automaticServerUpdates: true, automaticUpdateWindow: night })), night);
    assert.equal(read(JSON.stringify({ automaticServerUpdates: false, automaticUpdateWindow: night })), null);
  });

  it("is none without a file, a setting or a time this build can read", () => {
    assert.equal(readUpdateWindow(join(dir, "none")), null);
    for (const text of ["", "[]", "null", "{}", '{"automaticUpdateWindow":null}', '{"automaticUpdateWindow":"04:00"}']) assert.equal(read(text), null, text);
    for (const window of [{ startMinute: 240 }, { startMinute: -1, endMinute: 300 }, { startMinute: 240, endMinute: 1440 }, { startMinute: 240, endMinute: 269 }, { startMinute: 240, endMinute: 240 }, { startMinute: 1.5, endMinute: 300 }]) {
      assert.equal(read(JSON.stringify({ automaticUpdateWindow: window })), null, JSON.stringify(window));
    }
  });

  it("opens at its start and closes at its end, and a night that crosses midnight is one date", () => {
    const at = (day: number, hour: number, minute: number) => new Date(2026, 11, day, hour, minute);
    assert.equal(openWindowDate(night, at(24, 3, 59)), null);
    assert.equal(openWindowDate(night, at(24, 4, 0)), "2026-12-24");
    assert.equal(openWindowDate(night, at(24, 4, 59)), "2026-12-24");
    assert.equal(openWindowDate(night, at(24, 5, 0)), null);
    const late = { startMinute: 23 * 60 + 30, endMinute: 30 };
    assert.equal(openWindowDate(late, at(31, 23, 45)), "2026-12-31");
    assert.equal(openWindowDate(late, new Date(2027, 0, 1, 0, 15)), "2026-12-31");
    assert.equal(openWindowDate(late, new Date(2027, 0, 1, 0, 30)), null);
    assert.equal(openWindowDate(null, at(24, 4, 0)), null);
  });
});

describe("looking for the window", () => {
  beforeEach(() => mock.timers.enable({ apis: ["setInterval"] }));
  afterEach(() => mock.timers.reset());
  const minute = async () => {
    mock.timers.tick(60_000);
    await Promise.resolve();
    await Promise.resolve();
  };

  it("asks again while an install could not start, and once it was tried not before the next window or version", async () => {
    let date: string | null = null;
    let version: string | null = "1.2.0";
    let tried = false;
    const asked: string[] = [];
    const stop = watchUpdateWindow(() => date, {
      getState: () => ({ downloadedVersion: version }),
      installInWindow: async () => { asked.push(`${version} ${date}`); return tried; },
    });
    await minute();
    assert.deepEqual(asked, [], "closed");
    date = "a";
    await minute();
    await minute();
    assert.equal(asked.length, 2, "the person was still there");
    tried = true;
    await minute();
    await minute();
    assert.equal(asked.length, 3, "one attempt");
    date = "b";
    await minute();
    version = "1.3.0";
    await minute();
    assert.deepEqual(asked.slice(3), ["1.2.0 b", "1.3.0 b"]);
    version = null;
    date = "c";
    await minute();
    stop();
    version = "1.4.0";
    await minute();
    assert.equal(asked.length, 5);
  });

  it("skips reading the update window from disk when no update is downloaded", async () => {
    let openDateReads = 0;
    let version: string | null = null;
    const stop = watchUpdateWindow(
      () => {
        openDateReads += 1;
        return "2026-12-29";
      },
      {
        getState: () => ({ downloadedVersion: version }),
        installInWindow: async () => true,
      },
    );
    try {
      await minute();
      await minute();
      await minute();
      assert.equal(openDateReads, 0, "must not call openDate/readFileSync when downloadedVersion is null");
      version = "1.5.0";
      await minute();
      assert.equal(openDateReads, 1);
    } finally {
      stop();
    }
  });
});

