// Pure checks of HumanInput.swift's PointerTap, EscapeTap, PolledKind and the Esc tap report, compiled and run by
// scripts/test-computer-use-helper.sh on macOS.

import CoreGraphics
import Foundation

/// Feeds tapped events in time order and collects the times reported.
func tapped(_ events: [(CGEventType, Double)]) -> [Double] {
  events.compactMap { PointerTap.report($0.0, at: $0.1) }
}

/// Polls a kind every PolledKind.interval, seeing at each poll only the newest event so far, as
/// the system does, and collects the times reported.
func polled(_ events: [Double], until end: Double) -> [Double] {
  var kind = PolledKind(newestAtStart: -.infinity)
  var out: [Double] = []
  var tick = PolledKind.interval
  while tick <= end {
    if let newest = events.filter({ $0 <= tick }).max(), let at = kind.poll(newest: newest) {
      out.append(at)
    }
    tick += PolledKind.interval
  }
  return out
}

@main
struct HumanInputTests {
  static func main() {
    var failures = 0
    func check(_ name: String, _ ok: Bool, _ detail: @autoclosure () -> String = "") {
      print((ok ? "ok   " : "FAIL ") + name + (ok ? "" : ": " + detail()))
      if !ok { failures += 1 }
    }

    let moves = tapped([(.mouseMoved, 0.105)] + (0..<30).map { (.mouseMoved, 0.13 + Double($0) * 0.008) })
    check(
      "a person's pointer move just before an agent's moves is reported with its own time",
      moves.first.map { abs($0 - 0.105) < 1e-9 } == true, "\(moves.prefix(3))")
    check("every tapped move is reported, none dropped or merged", moves.count == 31, "\(moves.count)")
    let others = tapped([
      (.leftMouseDragged, 0.0), (.rightMouseDragged, 0.1), (.otherMouseDragged, 0.2),
      (.scrollWheel, 0.3), (.leftMouseDown, 0.4), (.rightMouseDown, 0.5), (.otherMouseDown, 0.6),
    ])
    check("drags, scrolls and presses are each reported", others.count == 7, "\(others)")
    let keys = polled([0.105, 0.143, 0.181, 0.219], until: 0.5)
    check(
      "a person's key just before an agent's typing is reported with its own time",
      keys.contains { abs($0 - 0.105) < 1e-9 }, "\(keys)")
    check("each of the agent's keys is seen too", keys.count == 4, "\(keys)")
    check("the same key read twice is reported once", polled([0.105], until: 1.0) == [0.105])

    // What pointer activity may report, and what is not pointer input.
    check(
      "keyboard events and releases are never tap input",
      tapped([(.keyDown, 0.0), (.keyUp, 0.1), (.flagsChanged, 0.2), (.leftMouseUp, 0.3), (.rightMouseUp, 0.4)])
        .isEmpty)
    check(
      "the tap asks for no keyboard type",
      !PointerTap.types.contains { [.keyDown, .keyUp, .flagsChanged].contains($0) })
    check(
      "driver-tagged pointer events carry the GOAT eventSourceUserData constant and are skipped",
      PointerTap.driverEventUserData == 0x474F_4154_4355_4131
        && PointerTap.isDriverOwned(userData: PointerTap.driverEventUserData)
        && !PointerTap.isDriverOwned(userData: 0)
        && PointerTap.report(.mouseMoved, userData: PointerTap.driverEventUserData, at: 0.25) == nil
        && PointerTap.report(.leftMouseDown, userData: PointerTap.driverEventUserData, at: 0.30) == nil
        && PointerTap.report(.mouseMoved, userData: 0, at: 0.25) == 0.25
        && PointerTap.report(.leftMouseDown, userData: 42, at: 0.30) == 0.30)

    let cmdShift: CGEventFlags = [.maskCommand, .maskShift]
    let ctrlShift: CGEventFlags = [.maskControl, .maskShift]
    let forceQuit: CGEventFlags = [.maskCommand, .maskAlternate]
    let cmdAltShift: CGEventFlags = [.maskCommand, .maskAlternate, .maskShift]
    check("EscapeTap.escapeKeyCode matches macOS kVK_Escape (53)", EscapeTap.escapeKeyCode == 53)
    check(
      "bare unmodified physical Esc never stops an active session",
      !EscapeTap.shouldStop(type: .keyDown, keyCode: 53, flags: [], userData: 0, active: true))
    check(
      "Cmd+Option+Esc (Force Quit) and Cmd+Option+Shift+Esc never stop",
      !EscapeTap.shouldStop(type: .keyDown, keyCode: 53, flags: forceQuit, userData: 0, active: true)
        && !EscapeTap.shouldStop(
          type: .keyDown, keyCode: 53, flags: cmdAltShift, userData: 0, active: true))
    check(
      "Cmd+Shift+Esc and Ctrl+Shift+Esc stop an active session",
      EscapeTap.shouldStop(type: .keyDown, keyCode: 53, flags: cmdShift, userData: 0, active: true)
        && EscapeTap.shouldStop(
          type: .keyDown, keyCode: 53, flags: ctrlShift, userData: 0, active: true))
    check(
      "driver panic chord does not stop",
      !EscapeTap.shouldStop(
        type: .keyDown, keyCode: 53, flags: cmdShift, userData: PointerTap.driverEventUserData,
        active: true))
    // Driver-PID synthetic chord without GOATCUA1 userData must NOT trip Emergency Stop,
    // while human panic chord (sourcePid == 0) and unrelated process PID MUST still stop.
    let isDriverPid: (Int64) -> Bool = { $0 == 4242 }
    check(
      "driver-PID synthetic panic chord without GOATCUA1 userData does not stop",
      !EscapeTap.shouldStop(
        type: .keyDown, keyCode: 53, flags: cmdShift, userData: 0, sourcePid: 4242,
        isDriverPid: isDriverPid, active: true))
    check(
      "physical panic chord (sourcePid 0) still stops even when driver PID filter is active",
      EscapeTap.shouldStop(
        type: .keyDown, keyCode: 53, flags: cmdShift, userData: 0, sourcePid: 0,
        isDriverPid: isDriverPid, active: true))
    check(
      "panic chord from an unrelated process PID still stops",
      EscapeTap.shouldStop(
        type: .keyDown, keyCode: 53, flags: ctrlShift, userData: 0, sourcePid: 9999,
        isDriverPid: isDriverPid, active: true))
    check(
      "driver-PID synthetic pointer event without GOATCUA1 userData is also skipped",
      PointerTap.report(
        .mouseMoved, userData: 0, sourcePid: 4242, isDriverPid: isDriverPid, at: 0.4) == nil
        && PointerTap.report(
          .mouseMoved, userData: 0, sourcePid: 0, isDriverPid: isDriverPid, at: 0.4) == 0.4
        && PointerTap.report(
          .mouseMoved, userData: 0, sourcePid: 9999, isDriverPid: isDriverPid, at: 0.4) == 0.4)
    check(
      "other keys with panic modifiers do not stop",
      !EscapeTap.shouldStop(type: .keyDown, keyCode: 0, flags: cmdShift, userData: 0, active: true))
    check(
      "panic chord without an active session does not stop",
      !EscapeTap.shouldStop(type: .keyDown, keyCode: 53, flags: cmdShift, userData: 0, active: false))
    check(
      "panic chord key up does not stop",
      !EscapeTap.shouldStop(type: .keyUp, keyCode: 53, flags: cmdShift, userData: 0, active: true))

    // A listen-only tap makes macOS ask for Input Monitoring even when it watches only the pointer
    // (measured on macOS 27, docs/design/macos-first-run-update.md finding 6); polling never asks.
    check(
      "without Input Monitoring no event tap is made",
      InputListening.plan(listenAccess: false) == InputListening(tap: false))
    check(
      "with Input Monitoring the tap watches the pointer and Esc",
      InputListening.plan(listenAccess: true) == InputListening(tap: true))
    check(
      "without a tap both kinds are polled, so a person's input still pauses the agent",
      InputListening.polled(tapped: false) == ["keyboard", "pointer"])
    check("with a tap only the keyboard is polled", InputListening.polled(tapped: true) == ["keyboard"])

    // NEW-P1-ESC: the host drops the desktop's bare Escape only on this line, so it must say
    // exactly whether the tap runs, and each change of it must reach the host once.
    let reported = { (live: Bool) -> Any? in
      try? JSONSerialization.jsonObject(with: Data(EscapeTapReport.line(live: live).utf8))
    }
    check(
      "the tap report is one JSON line with escapeTap and panicChord:true",
      EscapeTapReport.line(live: true).hasSuffix("\n")
        && EscapeTapReport.line(live: true).filter { $0 == "\n" }.count == 1
        && (reported(true) as? [String: Bool]) == ["escapeTap": true, "panicChord": true]
        && (reported(false) as? [String: Bool]) == ["escapeTap": false, "panicChord": true])
    var made = EscapeTapLiveness(live: true)
    check("a tap the system turns back on changes nothing", made.reenabled(isEnabled: true) == nil)
    check(
      "a tap the system leaves off is reported lost once",
      made.reenabled(isEnabled: false) == false && made.reenabled(isEnabled: false) == nil
        && !made.live)
    check(
      "an event through a lost tap reports it back once",
      made.received() == true && made.received() == nil && made.live)
    var never = EscapeTapLiveness(live: false)
    check("a tap never made stays unavailable", !never.live && never.reenabled(isEnabled: false) == nil)
    var pending = EscapeTapLiveness(live: false)
    check(
      "a made tap whose run loop source was never attached stays unavailable",
      pending.attached(sourceAdded: false, isEnabled: true) == nil && !pending.live)
    check(
      "a made tap the system did not enable stays unavailable",
      pending.attached(sourceAdded: true, isEnabled: false) == nil && !pending.live)
    var attached = EscapeTapLiveness(live: false)
    check(
      "a tap runs only once its source is attached and it is enabled, reported once",
      attached.attached(sourceAdded: true, isEnabled: true) == true && attached.live
        && attached.attached(sourceAdded: true, isEnabled: true) == nil)

    exit(failures == 0 ? 0 : 1)
  }
}
