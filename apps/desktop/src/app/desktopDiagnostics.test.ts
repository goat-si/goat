import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { buildDesktopDiagnostics, readLogTail, redactForDiagnostics } from "./desktopDiagnostics.ts";

const base = {
  displayName: "GOAT 2 (Nightly)", versionLabel: "0.1.0-nightly.20261212.3", channel: "nightly", commit: "41e5670",
  platform: "darwin", osRelease: "25.2.0", arch: "arm64", versions: { electron: "45.5.0", chrome: "142", node: "24" },
  dataDir: "/Users/someone/.goat2", homeDir: "/Users/someone", hostPhase: "crash-loop",
  hostLastError: "goat2-host: port 3874 is already used by another server on this machine (Address already in use (os error 48))",
  endpointStatus: "down", crashReports: 2, logTail: "",
};

describe("Copy Diagnostics (#5631)", () => {
  it("holds versions, the host state and the log tail, with the home folder as ~", () => {
    const text = buildDesktopDiagnostics({ ...base, logTail: "2026-12-12T09:00:00Z host started" });
    assert.match(text, /^GOAT 2 \(Nightly\) 0\.1\.0-nightly\.20261212\.3 \(nightly, 41e5670\)$/m);
    assert.match(text, /^Host: crash-loop \(goat2-host: port 3874 is already used/m);
    assert.match(text, /^Data folder: ~\/\.goat2$/m);
    assert.match(text, /^Crash reports: 2$/m);
    assert.ok(!text.includes("/Users/someone"));
  });

  it("never carries a host token, a provider key or a pairing link from the log", () => {
    const token = "a".repeat(32) + "0123456789abcdef0123456789abcdef";
    const tail = [
      "GOAT2_HOST_TOKEN=" + token,
      "auth header: Authorization: Bearer " + token,
      "provider key sk-ant-api03-" + "x".repeat(40),
      "invite goat2://pair?pen=QmFzZTY0VXJsU2FmZVBheWxvYWQtc2VjcmV0",
      "opened http://127.0.0.1:3874/ws?pen=abcdef&x=1",
    ].join("\n");
    const text = buildDesktopDiagnostics({ ...base, logTail: tail });
    for (const secret of [token, "sk-ant-api03-" + "x".repeat(40), "QmFzZTY0VXJsU2FmZVBheWxvYWQtc2VjcmV0", "pen=abcdef"]) {
      assert.ok(!text.includes(secret), "leaked: " + secret.slice(0, 12));
    }
    assert.match(text, /\[pairing link removed\]/);
  });

  it("redacts a text on its own the same way", () => {
    assert.equal(redactForDiagnostics("see goat2-dev://pair?pen=abc in /Users/someone/x", "/Users/someone"), "see [pairing link removed] in ~/x");
  });

  it("masks the home folder as a whole folder name, in its escaped and forward-slash spellings too", () => {
    assert.equal(redactForDiagnostics("/home/alice/x and /home/al/y and /home/al", "/home/al"), "/home/alice/x and ~/y and ~");
    const home = "C:\\Users\\name";
    assert.equal(redactForDiagnostics('{"path":"C:\\\\Users\\\\name\\\\AppData"} C:/Users/name/x C:\\Users\\name2', home), '{"path":"~\\\\AppData"} ~/x C:\\Users\\name2');
  });
});

describe("desktop.log tail", () => {
  const file = Array.from({ length: 100 }, (_, i) => "line " + i).join("\n") + "\n";
  const read = (start: number, length: number) => file.slice(start, start + length);

  it("keeps the last lines, reading only the end of a large file", () => {
    assert.equal(readLogTail(read, file.length, { maxBytes: 64, maxLines: 3 }), "line 97\nline 98\nline 99");
    const reads: number[][] = [];
    readLogTail((s, l) => { reads.push([s, l]); return read(s, l); }, file.length, { maxBytes: 64, maxLines: 40 });
    assert.deepEqual(reads, [[file.length - 64, 64]]);
  });

  it("drops the partial first line of a cut read and says nothing for a missing log", () => {
    const tail = readLogTail(read, file.length, { maxBytes: 20, maxLines: 40 })!;
    assert.ok(tail.split("\n").every((line) => /^line \d+$/.test(line)), tail);
    assert.equal(readLogTail(read, null), null);
    assert.equal(readLogTail(() => null, 10), null);
  });
});
