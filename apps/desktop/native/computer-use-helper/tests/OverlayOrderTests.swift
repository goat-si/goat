// Pure checks of OverlayOrder.swift (z-ordering, border tokens, hide sync, line framing),
// compiled and run by scripts/test-computer-use-helper.sh on macOS.

import CoreGraphics
import Darwin
import Foundation

@main
struct OverlayOrderTests {
  static func main() {
    var failures = 0
    func check(_ name: String, _ ok: Bool) {
      print((ok ? "ok   " : "FAIL ") + name)
      if !ok { failures += 1 }
    }
    func window(_ id: CGWindowID, pid: Int, layer: Int = 0, size: CGFloat = 400)
      -> OverlayListedWindow
    {
      OverlayListedWindow(windowId: id, pid: pid, layer: layer, width: size, height: size)
    }
    check("cursor point accepts window fractions", OverlayCursorProtocol.point(["x": 0.25, "y": 1.0]) == CGPoint(x: 0.25, y: 1))
    check("cursor point rejects missing coordinates", OverlayCursorProtocol.point(["x": 0.5]) == nil)
    check("cursor point rejects out of bounds", OverlayCursorProtocol.point(["x": -0.1, "y": 0.5]) == nil)
    check("cursor point rejects nonfinite values", OverlayCursorProtocol.point(["x": Double.nan, "y": 0.5]) == nil)
    check("cursor point rejects boolean coordinates", OverlayCursorProtocol.point(["x": true, "y": 0.5]) == nil)
    check("cursor null clears", OverlayCursorProtocol.point(NSNull()) == nil)
    let cursorRect = CGRect(x: 12, y: 12, width: 200, height: 100)
    check("cursor top left maps to Cocoa top left", OverlayCursorProtocol.location(CGPoint(x: 0, y: 0), in: cursorRect) == CGPoint(x: 12, y: 112))
    check("cursor bottom right maps to Cocoa bottom right", OverlayCursorProtocol.location(CGPoint(x: 1, y: 1), in: cursorRect) == CGPoint(x: 212, y: 12))
    check("cursor follows target dimensions", OverlayCursorProtocol.location(CGPoint(x: 0.25, y: 0.75), in: cursorRect) == CGPoint(x: 62, y: 37))
    let own = 99
    func raises(_ target: CGWindowID, frontmost: Int?, _ windows: [OverlayListedWindow]) -> Bool {
      OverlayOrder.raisesToFront(target: target, frontmostPid: frontmost, ownPid: own, windows: windows)
    }

    check(
      "a target behind another app's window is not raised, so that window keeps covering it",
      !raises(2, frontmost: 10, [window(1, pid: 10), window(2, pid: 20)]))
    check(
      "a target in an app that is not frontmost is not raised",
      !raises(2, frontmost: 10, [window(2, pid: 20), window(1, pid: 10)]))
    check(
      "the frontmost app's front window is raised",
      raises(1, frontmost: 10, [window(1, pid: 10), window(2, pid: 20)]))
    check(
      "a frontmost app's window behind one of its own windows is not raised",
      !raises(2, frontmost: 10, [window(1, pid: 10), window(2, pid: 10)]))
    check(
      "the overlay's own window in front does not count",
      raises(1, frontmost: 10, [window(7, pid: own), window(1, pid: 10)]))
    check(
      "menu bar, Dock and floating windows (layer above 0) in front do not count",
      raises(1, frontmost: 10, [window(5, pid: 10, layer: 25), window(1, pid: 10)]))
    check(
      "a tiny window of the same app in front does not count",
      raises(1, frontmost: 10, [window(5, pid: 10, size: 1), window(1, pid: 10)]))
    check(
      "a floating (non-zero layer) target is never raised",
      !raises(1, frontmost: 10, [window(1, pid: 10, layer: 3)]))
    check("a target missing from the list is not raised", !raises(3, frontmost: 10, [window(1, pid: 10)]))
    check("no frontmost app means no raise", !raises(1, frontmost: nil, [window(1, pid: 10)]))

    func stacked(_ windows: [OverlayListedWindow]) -> Bool {
      OverlayOrder.isStacked(overlay: 7, target: 1, ownPid: own, windows: windows)
    }
    check(
      "an overlay directly in front of its target needs no reordering",
      stacked([window(2, pid: 20), window(7, pid: own), window(1, pid: 10)]))
    check(
      "an overlay behind its target is reordered",
      !stacked([window(1, pid: 10), window(7, pid: own)]))
    check(
      "another app's window between the overlay and its target is reordered",
      !stacked([window(7, pid: own), window(2, pid: 20), window(1, pid: 10)]))
    check(
      "tiny or floating windows between the overlay and its target do not count",
      stacked([
        window(7, pid: own), window(3, pid: 20, size: 1), window(4, pid: 20, layer: 3),
        window(1, pid: 10),
      ]))
    check(
      "an overlay missing from the list (ordered out) is reordered",
      !stacked([window(1, pid: 10)]))

    // Native window border tokens (goat.default).
    let activeStyle = OverlayBorderStyle.resolve(phase: "acting", needsYou: false, showBorder: true)
    check(
      "active border uses #0D0D0D 2px at 0.35 opacity",
      activeStyle.visible
        && activeStyle.widthPx == 2
        && abs(activeStyle.red - (13.0 / 255.0)) < 1e-6
        && abs(activeStyle.green - (13.0 / 255.0)) < 1e-6
        && abs(activeStyle.blue - (13.0 / 255.0)) < 1e-6
        && abs(activeStyle.opacity - 0.35) < 1e-6
        && !activeStyle.needsYou)

    let idleStyle = OverlayBorderStyle.resolve(phase: "resting", needsYou: false, showBorder: true)
    check(
      "idle border uses #0D0D0D 2px at 0.15 opacity",
      idleStyle.visible
        && idleStyle.widthPx == 2
        && abs(idleStyle.red - (13.0 / 255.0)) < 1e-6
        && abs(idleStyle.opacity - 0.15) < 1e-6
        && !idleStyle.needsYou)

    let waitingStyle = OverlayBorderStyle.resolve(phase: "resting", needsYou: true, showBorder: true)
    check(
      "needsYou border switches to #0169CC 2px at active opacity",
      waitingStyle.visible
        && waitingStyle.widthPx == 2
        && abs(waitingStyle.red - (1.0 / 255.0)) < 1e-6
        && abs(waitingStyle.green - (105.0 / 255.0)) < 1e-6
        && abs(waitingStyle.blue - (204.0 / 255.0)) < 1e-6
        && abs(waitingStyle.opacity - 0.35) < 1e-6
        && waitingStyle.needsYou)

    let disabledStyle = OverlayBorderStyle.resolve(phase: "acting", needsYou: false, showBorder: false)
    check("showBorder=false hides the border", !disabledStyle.visible && disabledStyle.opacity == 0)

    let hiddenPhase = OverlayBorderStyle.resolve(phase: "hidden", needsYou: false, showBorder: true)
    let yieldedPhase = OverlayBorderStyle.resolve(phase: "yielded", needsYou: false, showBorder: true)
    check("hidden and yielded phases suppress the border", !hiddenPhase.visible && !yieldedPhase.visible)

    // Hide sync confirmation checks.
    do {
      var sleeps = 0
      let immediate = OverlayHideSync.waitUntilHidden(
        isStillVisible: { false },
        maxPolls: 5,
        sleep: { _ in sleeps += 1 })
      check("hide sync returns immediately when window is already hidden", immediate && sleeps == 0)
    }
    do {
      var checks = 0
      var sleeps = 0
      let delayed = OverlayHideSync.waitUntilHidden(
        isStillVisible: {
          checks += 1
          return checks < 3
        },
        maxPolls: 5,
        sleep: { _ in sleeps += 1 })
      check("hide sync polls until window server removes the panel", delayed && sleeps == 2)
    }
    do {
      var sleeps = 0
      let timedOut = OverlayHideSync.waitUntilHidden(
        isStillVisible: { true },
        maxPolls: 4,
        sleep: { _ in sleeps += 1 })
      check("hide sync stops after bounded polls if panel stays visible", !timedOut && sleeps == 4)
    }
    do {
      let unknown: Bool? = nil
      let confirmed = OverlayHideSync.waitUntilHidden(
        isStillVisible: { unknown ?? true }, maxPolls: 4, sleep: { _ in })
      check("persistent unknown visibility never confirms hiding", !confirmed)
    }
    do {
      var generation: UInt64 = 1
      let hideGen = generation
      var polls = 0
      let confirmed = OverlayHideSync.waitUntilHidden(
        isStillVisible: {
          polls += 1
          if polls == 1 {
            // A newer show command superseded this hide before the next poll confirmed it hidden.
            generation += 1
            return true
          }
          return false
        },
        maxPolls: 4,
        shouldCancel: { generation != hideGen },
        sleep: { _ in })
      check("superseded hide never confirms hidden even if window server briefly reports offscreen", !confirmed)
    }
    do {
      var sleeps = 0
      let cancelled = OverlayHideSync.waitUntilHidden(
        isStillVisible: { true },
        maxPolls: 4,
        shouldCancel: { true },
        sleep: { _ in sleeps += 1 })
      check("hide sync fails closed immediately when cancelled without sleeping", !cancelled && sleeps == 0)
    }
    do {
      let okAck = OverlayHideSync.ackLine(seq: 7, hiddenConfirmed: true)
      let failAck = OverlayHideSync.ackLine(seq: 7, hiddenConfirmed: false)
      let okObj = try? JSONSerialization.jsonObject(with: Data(okAck.utf8)) as? [String: Any]
      let failObj = try? JSONSerialization.jsonObject(with: Data(failAck.utf8)) as? [String: Any]
      check(
        "hide sync ackLine emits ok=true when confirmed and fails closed with hide_unconfirmed otherwise",
        okAck.hasSuffix("\n")
          && (okObj?["ack"] as? Int) == 7
          && (okObj?["ok"] as? Bool) == true
          && okObj?["reason"] == nil
          && failAck.hasSuffix("\n")
          && (failObj?["ack"] as? Int) == 7
          && (failObj?["ok"] as? Bool) == false
          && (failObj?["reason"] as? String) == "hide_unconfirmed")
    }

    check("overlay line buffer default cap is 1 MiB", OverlayLineBuffer.maxBytes == 1_048_576)

    do {
      var buffer = OverlayLineBuffer(limit: 8)
      let first = Array("abc\nde".utf8)
      let second = Array("f\n12345678\n".utf8)
      let lines1 = buffer.append(first[...])
      let lines2 = buffer.append(second[...])
      check(
        "overlay line buffer splits multi-line and cross-chunk frames up to the limit",
        lines1 == [Data("abc".utf8)]
          && lines2 == [Data("def".utf8), Data("12345678".utf8)]
          && buffer.bytes.isEmpty)
    }

    do {
      var buffer = OverlayLineBuffer(limit: 8)
      let part1 = Array("12345678".utf8)
      let part2 = Array("9".utf8)
      let lines1 = buffer.append(part1[...])
      let lines2 = buffer.append(part2[...])
      check(
        "overlay line buffer clears and rejects an unterminated line exceeding the cap",
        lines1 == [] && lines2 == nil && buffer.bytes.isEmpty)
    }

    do {
      var buffer = OverlayLineBuffer(limit: 8)
      let oversized = Array("123456789\n".utf8)
      let lines = buffer.append(oversized[...])
      check(
        "overlay line buffer clears and rejects a terminated line exceeding the cap",
        lines == nil && buffer.bytes.isEmpty)
    }

    do {
      let payload = Data("{\"ack\":42}\n".utf8)
      var captured: [UInt8] = []
      var step = 0
      var currentError: Int32 = 0
      let outcome = writeAllBytes(
        payload,
        writeChunk: { ptr, len in
          step += 1
          if step == 2 {
            currentError = EINTR
            return -1
          }
          let take = min(len, 3)
          let slice = UnsafeRawBufferPointer(start: ptr, count: take)
          captured.append(contentsOf: slice)
          return take
        },
        lastError: { currentError })
      check(
        "writeAllBytes retries EINTR and finishes partial writes in order",
        outcome.ok && outcome.errorCode == 0 && captured == Array(payload))
    }

    do {
      let payload = Data("{\"ack\":1}\n".utf8)
      let outcome = writeAllBytes(
        payload,
        writeChunk: { _, _ in -1 },
        lastError: { EPIPE })
      check(
        "writeAllBytes returns EPIPE without looping forever",
        !outcome.ok && outcome.errorCode == EPIPE)
    }

    do {
      let payload = Data("x".utf8)
      let zeroOutcome = writeAllBytes(
        payload,
        writeChunk: { _, _ in 0 },
        lastError: { 0 })
      let emptyOutcome = writeAllBytes(
        Data(),
        writeChunk: { _, _ in -1 },
        lastError: { EPIPE })
      check(
        "writeAllBytes fails on zero-byte write and succeeds on empty payload",
        !zeroOutcome.ok && zeroOutcome.errorCode == EPIPE && emptyOutcome.ok
          && emptyOutcome.errorCode == 0)
    }

    // Explicit overlay fd CLI argument resolution (--overlay-fd <n> / --overlay-fd=<n>).
    check(
      "overlay fd defaults to legacy fd 3 when --overlay-fd is absent",
      OverlayChannelFd.resolve(arguments: ["--mcp", "--capability-manifest", "/tmp/m.yaml"]) == 3)
    check(
      "overlay fd parses explicit --overlay-fd <n>",
      OverlayChannelFd.resolve(
        arguments: ["--mcp", "--capability-manifest", "/tmp/m.yaml", "--overlay-fd", "14"]) == 14)
    check(
      "overlay fd parses explicit --overlay-fd=<n>",
      OverlayChannelFd.resolve(arguments: ["--mcp", "--overlay-fd=9"]) == 9)
    check(
      "overlay fd accepts explicit fd 3",
      OverlayChannelFd.resolve(arguments: ["--overlay-fd", "3"]) == 3)
    check(
      "overlay fd stops parsing after -- separator",
      OverlayChannelFd.resolve(arguments: ["--mcp", "--", "--overlay-fd", "14"]) == 3)
    for bad: ([String], String) in [
      (["--overlay-fd"], "missing value"),
      (["--overlay-fd="], "empty equals value"),
      (["--overlay-fd", ""], "empty value"),
      (["--overlay-fd", "0"], "stdin fd 0"),
      (["--overlay-fd", "1"], "stdout fd 1"),
      (["--overlay-fd", "2"], "stderr fd 2"),
      (["--overlay-fd", "-3"], "negative fd"),
      (["--overlay-fd", "+4"], "leading plus"),
      (["--overlay-fd", "04"], "leading zero"),
      (["--overlay-fd", "4abc"], "trailing garbage"),
      (["--overlay-fd", " 4"], "leading whitespace"),
      (["--overlay-fd", "99999999999999999999"], "Int32 overflow"),
      (["--overlay-fd", "٣"], "non-ASCII digit"),
      (["--overlay-fd", "10", "--overlay-fd", "11"], "duplicate flag"),
      (["--overlay-fd=10", "--overlay-fd", "10"], "duplicate mixed flag"),
      (["--overlay-fd", "bad", "--overlay-fd", "10"], "invalid then valid duplicate"),
    ] {
      check(
        "overlay fd fails closed on \(bad.1)",
        OverlayChannelFd.resolve(arguments: bad.0) == nil)
    }

    exit(failures == 0 ? 0 : 1)
  }
}
