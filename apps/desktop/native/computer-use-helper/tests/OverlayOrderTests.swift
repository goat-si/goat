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

    // Native window border tokens (v1 accent blue glow + needsYou highlight).
    let activeStyle = OverlayBorderStyle.resolve(phase: "acting", needsYou: false, showBorder: true)
    check(
      "active border uses v1 accent blue 4px at 0.9 opacity",
      activeStyle.visible
        && activeStyle.widthPx == 4
        && abs(activeStyle.red - 0.27) < 1e-6
        && abs(activeStyle.green - 0.52) < 1e-6
        && abs(activeStyle.blue - 1.0) < 1e-6
        && abs(activeStyle.opacity - 0.9) < 1e-6
        && !activeStyle.needsYou)

    let idleStyle = OverlayBorderStyle.resolve(phase: "resting", needsYou: false, showBorder: true)
    check(
      "idle border uses v1 accent blue 2px at 0.45 opacity",
      idleStyle.visible
        && idleStyle.widthPx == 2
        && abs(idleStyle.red - 0.27) < 1e-6
        && abs(idleStyle.green - 0.52) < 1e-6
        && abs(idleStyle.blue - 1.0) < 1e-6
        && abs(idleStyle.opacity - 0.45) < 1e-6
        && !idleStyle.needsYou)

    let waitingStyle = OverlayBorderStyle.resolve(phase: "resting", needsYou: true, showBorder: true)
    check(
      "needsYou border switches to #0169CC 4px at active opacity",
      waitingStyle.visible
        && waitingStyle.widthPx == 4
        && abs(waitingStyle.red - (1.0 / 255.0)) < 1e-6
        && abs(waitingStyle.green - (105.0 / 255.0)) < 1e-6
        && abs(waitingStyle.blue - (204.0 / 255.0)) < 1e-6
        && abs(waitingStyle.opacity - 0.9) < 1e-6
        && waitingStyle.needsYou)

    let disabledStyle = OverlayBorderStyle.resolve(phase: "acting", needsYou: false, showBorder: false)
    check("showBorder=false hides the border", !disabledStyle.visible && disabledStyle.opacity == 0)

    let hiddenPhase = OverlayBorderStyle.resolve(phase: "hidden", needsYou: false, showBorder: true)
    let yieldedPhase = OverlayBorderStyle.resolve(phase: "yielded", needsYou: false, showBorder: true)
    check("hidden and yielded phases suppress the border", !hiddenPhase.visible && !yieldedPhase.visible)

    // Nested fx/fy point parsing and Cocoa view coordinate mapping (v1 Overlay.swift:182-187,255-258).
    do {
      let valid = OverlayCursorPoint.parse(["fx": 0.25, "fy": 0.75])
      let edgeInts = OverlayCursorPoint.parse(["fx": 0, "fy": 1])
      let badHigh = OverlayCursorPoint.parse(["fx": 1.01, "fy": 0.5])
      let badLow = OverlayCursorPoint.parse(["fx": -0.01, "fy": 0.5])
      let badBool = OverlayCursorPoint.parse(["fx": true, "fy": 0.5])
      let mapped = valid?.viewPoint(windowRect: CGRect(x: 24, y: 24, width: 400, height: 200))
      check(
        "nested fx/fy point parses 0..1 numbers, rejects out-of-range/bools, and flips fy for Cocoa",
        valid == OverlayCursorPoint(fx: 0.25, fy: 0.75)
          && edgeInts == OverlayCursorPoint(fx: 0.0, fy: 1.0)
          && badHigh == nil
          && badLow == nil
          && badBool == nil
          && mapped == CGPoint(x: 124, y: 74))
    }

    // AgentCursorOwner ordering (v1 CursorStateOrdering.ts:16-45).
    do {
      let ownerA1 = OverlayCursorOwner(
        environmentId: "env1", runId: "run1", turnId: "turn1", targetId: "win:1",
        generation: 1, sequence: 1)
      let ownerA2 = OverlayCursorOwner(
        environmentId: "env1", runId: "run1", turnId: "turn1", targetId: "win:1",
        generation: 1, sequence: 2)
      let ownerB1 = OverlayCursorOwner(
        environmentId: "env1", runId: "run1", turnId: "turn1", targetId: "win:2",
        generation: 1, sequence: 1)
      let ownerB2 = OverlayCursorOwner(
        environmentId: "env1", runId: "run1", turnId: "turn1", targetId: "win:2",
        generation: 2, sequence: 1)

      let prevA1 = OverlayCursorOrdering.AcceptedState(identity: ownerA1, hidden: false)
      let prevA2Hidden = OverlayCursorOrdering.AcceptedState(identity: ownerA2, hidden: true)
      check(
        "same owner requires strictly higher sequence unless allowSameSequence is true",
        OverlayCursorOrdering.accepts(previous: prevA1, identity: ownerA2, phase: "acting")
          && !OverlayCursorOrdering.accepts(previous: prevA1, identity: ownerA1, phase: "acting")
          && OverlayCursorOrdering.accepts(
            previous: prevA1, identity: ownerA1, phase: "acting", allowSameSequence: true))
      check(
        "a hidden cursor is never revived in the same generation, but a higher generation takes over",
        !OverlayCursorOrdering.accepts(
          previous: prevA2Hidden,
          identity: OverlayCursorOwner(
            environmentId: "env1", runId: "run1", turnId: "turn1", targetId: "win:1",
            generation: 1, sequence: 3),
          phase: "acting")
          && OverlayCursorOrdering.accepts(
            previous: prevA2Hidden,
            identity: OverlayCursorOwner(
              environmentId: "env1", runId: "run1", turnId: "turn1", targetId: "win:1",
              generation: 2, sequence: 1),
            phase: "acting"))
      check(
        "a different owner takes over only with higher generation or after previous is hidden",
        !OverlayCursorOrdering.accepts(previous: prevA1, identity: ownerB1, phase: "acting")
          && OverlayCursorOrdering.accepts(previous: prevA1, identity: ownerB2, phase: "acting")
          && OverlayCursorOrdering.accepts(previous: prevA2Hidden, identity: ownerB1, phase: "acting"))
    }

    // Overlay command reducer: settings (showCursor, showBorder, showNameLabel), stale drops,
    // capture hide preservation, and overlayOnly redraws.
    do {
      var reducer = OverlayCommandReducer()
      func ownerDict(target: String = "win:7", gen: Int = 1, seq: Int) -> [String: Any] {
        [
          "environmentId": "local",
          "runId": "run-1",
          "turnId": "turn-1",
          "targetId": target,
          "generation": gen,
          "sequence": seq,
        ]
      }

      // 1. Show cursor + border + name label at point (0.5, 0.25).
      let first = reducer.apply([
        "op": "show",
        "windowId": 7,
        "pid": 42,
        "phase": "acting",
        "identity": ownerDict(seq: 2),
        "point": ["fx": 0.5, "fy": 0.25],
        "showCursor": true,
        "showBorder": true,
        "showNameLabel": true,
        "cursorLabel": "Calendar Bot",
        "needsYou": false,
      ])
      if case let .show(plan) = first {
        check(
          "show with cursor, border, point and name label resolves every field",
          plan.windowId == 7
            && plan.point == OverlayCursorPoint(fx: 0.5, fy: 0.25)
            && plan.showCursor
            && plan.showBorder
            && plan.cursorVisible
            && plan.showNameLabel
            && plan.cursorLabel == "Calendar Bot"
            && plan.animateMovement)
      } else {
        check("show with cursor, border, point and name label resolves every field", false)
      }

      // 2. Stale sequence (seq 1 < seq 2) is ignored.
      let stale = reducer.apply([
        "op": "show",
        "windowId": 7,
        "phase": "moving",
        "identity": ownerDict(seq: 1),
        "point": ["fx": 0.1, "fy": 0.1],
      ])
      check("stale sequence show command is ignored", stale == .ignore)

      // 3. cursorWindowBorder=false (showBorder=false) STILL shows the cursor when showCursor=true.
      let cursorOnly = reducer.apply([
        "op": "show",
        "windowId": 7,
        "phase": "moving",
        "identity": ownerDict(seq: 3),
        "point": ["fx": 0.8, "fy": 0.4],
        "showCursor": true,
        "showBorder": false,
        "showNameLabel": false,
      ])
      if case let .show(plan) = cursorOnly {
        check(
          "showBorder=false with showCursor=true keeps panel visible for cursor alone",
          plan.showCursor && !plan.showBorder && plan.cursorVisible && !plan.borderStyle.visible)
      } else {
        check("showBorder=false with showCursor=true keeps panel visible for cursor alone", false)
      }

      // 4. Capture hide hides immediately WITHOUT permanently killing generation 1,
      //    so post-capture restore at same sequence succeeds.
      let captureHide = reducer.apply(["op": "hide", "reason": "capture"])
      let afterCapture = reducer.apply([
        "op": "show",
        "windowId": 7,
        "phase": "thinking",
        "identity": ownerDict(seq: 3),
        "point": ["fx": 0.8, "fy": 0.4],
        "showCursor": true,
        "showBorder": true,
        "overlayOnly": true,
      ])
      if case let .show(plan) = afterCapture {
        check(
          "capture hide hides panel and allows post-capture restore at same sequence",
          captureHide == .hide(reason: "capture")
            && plan.phase == "thinking"
            && plan.thinkVisible(reducedMotion: false)
            && !plan.thinkVisible(reducedMotion: true))
      } else {
        check("capture hide hides panel and allows post-capture restore at same sequence", false)
      }

      // 5. showCursor=false AND showBorder=false hides the panel.
      let bothOff = reducer.apply([
        "op": "show",
        "windowId": 7,
        "phase": "resting",
        "identity": ownerDict(seq: 3),
        "showCursor": false,
        "showBorder": false,
        "overlayOnly": true,
      ])
      check("both showCursor=false and showBorder=false hides the panel", bothOff == .hide(reason: "idle"))

      // 6. Scoped terminal hide prevents reviving generation 1.
      let endHide = reducer.apply([
        "op": "hide",
        "identity": ownerDict(seq: 4),
        "phase": "hidden",
        "reason": "ended",
      ])
      let revive = reducer.apply([
        "op": "show",
        "windowId": 7,
        "phase": "acting",
        "identity": ownerDict(seq: 5),
        "point": ["fx": 0.5, "fy": 0.5],
      ])
      check(
        "scoped ended hide rejects subsequent shows in the same generation",
        endHide == .hide(reason: "ended") && revive == .ignore)

      // 7. overlayOnly: true hide (setEnabled(false)) does NOT poison the generation,
      //    so overlayOnly: true show at the same sequence (and later higher sequences) restore cleanly.
      var toggleReducer = OverlayCommandReducer()
      let _ = toggleReducer.apply([
        "op": "show",
        "windowId": 7,
        "phase": "acting",
        "identity": ownerDict(gen: 1, seq: 2),
        "point": ["fx": 0.4, "fy": 0.6],
        "showCursor": true,
        "showBorder": false,
      ])
      let overlayOnlyHide = toggleReducer.apply([
        "op": "hide",
        "identity": ownerDict(gen: 1, seq: 2),
        "reason": "idle",
        "overlayOnly": true,
      ])
      let overlayOnlyRestore = toggleReducer.apply([
        "op": "show",
        "windowId": 7,
        "phase": "acting",
        "identity": ownerDict(gen: 1, seq: 2),
        "point": ["fx": 0.4, "fy": 0.6],
        "showCursor": true,
        "showBorder": false,
        "overlayOnly": true,
      ])
      let nextSeqAfterRestore = toggleReducer.apply([
        "op": "show",
        "windowId": 7,
        "phase": "resting",
        "identity": ownerDict(gen: 1, seq: 3),
        "point": ["fx": 0.4, "fy": 0.6],
        "showCursor": true,
        "showBorder": false,
      ])
      if case let .show(restoredPlan) = overlayOnlyRestore,
        case let .show(nextPlan) = nextSeqAfterRestore
      {
        check(
          "overlayOnly hide does not poison generation and restores cleanly at same sequence",
          overlayOnlyHide == .hide(reason: "idle")
            && restoredPlan.cursorVisible
            && restoredPlan.point == OverlayCursorPoint(fx: 0.4, fy: 0.6)
            && nextPlan.phase == "resting")
      } else {
        check(
          "overlayOnly hide does not poison generation and restores cleanly at same sequence",
          false)
      }

      // A staged window's border stays while the agent thinks; any other one still fades after 2 s.
      for (hold, expected) in [(true, OverlayFollowPhase.active), (false, .resting)] {
        var holdReducer = OverlayCommandReducer()
        let held = holdReducer.apply([
          "op": "show", "windowId": 7, "phase": "resting", "identity": ownerDict(gen: 1, seq: 1),
          "showBorder": true, "hold": hold,
        ])
        if case let .show(plan) = held {
          check("a resting show with hold \(hold) follows as \(expected)", plan.followPhase == expected)
        } else {
          check("a resting show with hold \(hold) is drawn", false)
        }
      }

      // 8. Unscoped host safety hides (human_input / screen_locked) hide immediately and reset
      //    the reducer so a fresh session/generation can draw after resume.
      var safetyReducer = OverlayCommandReducer()
      let _ = safetyReducer.apply([
        "op": "show",
        "windowId": 7,
        "phase": "acting",
        "identity": ownerDict(gen: 5, seq: 10),
        "point": ["fx": 0.5, "fy": 0.5],
      ])
      let humanHide = safetyReducer.apply(["op": "hide", "reason": "human_input"])
      let resetAfterHuman = safetyReducer.accepted == nil
      let resumeAfterHuman = safetyReducer.apply([
        "op": "show",
        "windowId": 7,
        "phase": "moving",
        "identity": ownerDict(target: "win:9", gen: 1, seq: 1),
        "point": ["fx": 0.2, "fy": 0.8],
      ])
      let lockHide = safetyReducer.apply(["op": "hide", "reason": "screen_locked"])
      let resetAfterLock = safetyReducer.accepted == nil
      let resumeAfterLock = safetyReducer.apply([
        "op": "show",
        "windowId": 7,
        "phase": "acting",
        "identity": ownerDict(target: "win:10", gen: 1, seq: 1),
        "point": ["fx": 0.3, "fy": 0.7],
      ])
      if case let .show(afterHumanPlan) = resumeAfterHuman,
        case let .show(afterLockPlan) = resumeAfterLock
      {
        check(
          "unscoped human_input and screen_locked hides reset reducer so a new session draws cleanly",
          humanHide == .hide(reason: "human_input")
            && resetAfterHuman
            && afterHumanPlan.point == OverlayCursorPoint(fx: 0.2, fy: 0.8)
            && lockHide == .hide(reason: "screen_locked")
            && resetAfterLock
            && afterLockPlan.point == OverlayCursorPoint(fx: 0.3, fy: 0.7))
      } else {
        check(
          "unscoped human_input and screen_locked hides reset reducer so a new session draws cleanly",
          false)
      }

      // 9. showCursor=false, showBorder=true draws border with cursorVisible==false and
      //    showNameLabel==false even if showNameLabel=true was passed.
      var borderOnlyReducer = OverlayCommandReducer()
      let borderOnly = borderOnlyReducer.apply([
        "op": "show",
        "windowId": 7,
        "pid": 42,
        "phase": "thinking",
        "identity": ownerDict(gen: 1, seq: 1),
        "point": ["fx": 0.5, "fy": 0.5],
        "showCursor": false,
        "showBorder": true,
        "showNameLabel": true,
        "cursorLabel": "Should Hide",
      ])
      if case let .show(plan) = borderOnly {
        check(
          "showCursor=false with showBorder=true draws border while keeping cursorVisible and showNameLabel false",
          plan.showBorder
            && plan.borderStyle.visible
            && !plan.showCursor
            && !plan.cursorVisible
            && !plan.showNameLabel
            && !plan.thinkVisible(reducedMotion: false))
      } else {
        check(
          "showCursor=false with showBorder=true draws border while keeping cursorVisible and showNameLabel false",
          false)
      }

      // 10. needsYou=true with showNameLabel=true and long cursorLabel (> 28 chars) truncates
      //     cleanly with "…", while 28-char labels remain intact.
      var labelReducer = OverlayCommandReducer()
      let longLabel = "Very Long Autonomous Research Assistant"
      let truncatedShow = labelReducer.apply([
        "op": "show",
        "windowId": 7,
        "phase": "resting",
        "identity": ownerDict(gen: 1, seq: 1),
        "point": ["fx": 0.5, "fy": 0.5],
        "showCursor": true,
        "showBorder": true,
        "showNameLabel": true,
        "cursorLabel": longLabel,
        "needsYou": true,
      ])
      let exact28 = String(repeating: "A", count: 28)
      let exactShow = labelReducer.apply([
        "op": "show",
        "windowId": 7,
        "phase": "resting",
        "identity": ownerDict(gen: 1, seq: 2),
        "point": ["fx": 0.5, "fy": 0.5],
        "showCursor": true,
        "showBorder": true,
        "showNameLabel": true,
        "cursorLabel": exact28,
        "needsYou": true,
      ])
      if case let .show(truncPlan) = truncatedShow,
        case let .show(exactPlan) = exactShow
      {
        check(
          "needsYou with showNameLabel and cursorLabel > 28 chars truncates cleanly with ellipsis",
          truncPlan.needsYou
            && truncPlan.borderStyle.needsYou
            && truncPlan.borderStyle.widthPx == 4
            && truncPlan.showNameLabel
            && truncPlan.cursorLabel.count == 28
            && truncPlan.cursorLabel.hasSuffix("…")
            && truncPlan.cursorLabel == String(longLabel.prefix(27)) + "…"
            && exactPlan.cursorLabel == exact28)
      } else {
        check(
          "needsYou with showNameLabel and cursorLabel > 28 chars truncates cleanly with ellipsis",
          false)
      }

      // 11. Invalid identity (negative generation/sequence, bool generation, empty targetId)
      //     is rejected by OverlayCursorOwner.parse and does not crash or corrupt reducer state.
      let validIdentity = OverlayCursorOwner.parse(ownerDict(gen: 1, seq: 2))
      let badNegGen: [String: Any] = [
        "environmentId": "local",
        "runId": "run-1",
        "turnId": "turn-1",
        "targetId": "win:7",
        "generation": -1,
        "sequence": 1,
      ]
      let badNegSeq: [String: Any] = [
        "environmentId": "local",
        "runId": "run-1",
        "turnId": "turn-1",
        "targetId": "win:7",
        "generation": 1,
        "sequence": -2,
      ]
      let badBoolGen: [String: Any] = [
        "environmentId": "local",
        "runId": "run-1",
        "turnId": "turn-1",
        "targetId": "win:7",
        "generation": true,
        "sequence": 1,
      ]
      let badEmptyTarget: [String: Any] = [
        "environmentId": "local",
        "runId": "run-1",
        "turnId": "turn-1",
        "targetId": "   ",
        "generation": 1,
        "sequence": 1,
      ]
      var invalidIdReducer = OverlayCommandReducer()
      let _ = invalidIdReducer.apply([
        "op": "show",
        "windowId": 7,
        "phase": "acting",
        "identity": ownerDict(gen: 1, seq: 2),
        "point": ["fx": 0.5, "fy": 0.5],
      ])
      let acceptedBeforeInvalid = invalidIdReducer.accepted
      var allMalformedIgnored = true
      for badIdentity in [badNegGen, badNegSeq, badBoolGen, badEmptyTarget] {
        let outcome = invalidIdReducer.apply([
          "op": "show",
          "windowId": 7,
          "phase": "acting",
          "identity": badIdentity,
          "point": ["fx": 0.5, "fy": 0.5],
        ])
        if outcome != .ignore { allMalformedIgnored = false }
      }
      check(
        "invalid identity (negative gen/seq, bool gen, empty targetId) returns ignore without corrupting accepted",
        validIdentity != nil
          && OverlayCursorOwner.parse(badNegGen) == nil
          && OverlayCursorOwner.parse(badNegSeq) == nil
          && OverlayCursorOwner.parse(badBoolGen) == nil
          && OverlayCursorOwner.parse(badEmptyTarget) == nil
          && allMalformedIgnored
          && invalidIdReducer.accepted == acceptedBeforeInvalid)

      // 6. Unscoped show is ignored while scoped owner is active; scoped hide with reason=idle
      //    marks generation hidden without needing a session-fatal reason, accepts higher-seq
      //    hidden/yielded, rejects visible revival, and admits unscoped show once hidden.
      let unscopedWhileActive = invalidIdReducer.apply([
        "op": "show",
        "windowId": 7,
        "phase": "thinking",
      ])
      let idleScopedHide = invalidIdReducer.apply([
        "op": "hide",
        "identity": ownerDict(gen: 1, seq: 3),
        "phase": "hidden",
        "reason": "idle",
      ])
      let higherSeqYield = invalidIdReducer.apply([
        "op": "hide",
        "identity": ownerDict(gen: 1, seq: 4),
        "phase": "yielded",
        "reason": "idle",
      ])
      let reviveSameGen = invalidIdReducer.apply([
        "op": "show",
        "windowId": 7,
        "phase": "acting",
        "identity": ownerDict(gen: 1, seq: 5),
        "point": ["fx": 0.5, "fy": 0.5],
      ])
      let unscopedAfterHidden = invalidIdReducer.apply([
        "op": "show",
        "windowId": 7,
        "phase": "thinking",
      ])
      var unscopedAfterHiddenOk = false
      if case .show = unscopedAfterHidden { unscopedAfterHiddenOk = true }
      check(
        "unscoped show yields to active scoped owner; scoped idle hide blocks revival but allows higher-seq down phase",
        unscopedWhileActive == .ignore
          && idleScopedHide == .hide(reason: "idle")
          && higherSeqYield == .hide(reason: "idle")
          && reviveSameGen == .ignore
          && unscopedAfterHiddenOk)

      // 7. 2s resting idle timer (markIdleHidden) allows same-sequence re-show cleanly.
      var idleTimerReducer = OverlayCommandReducer()
      _ = idleTimerReducer.apply([
        "op": "show",
        "windowId": 7,
        "phase": "resting",
        "identity": ownerDict(gen: 1, seq: 9),
        "point": ["fx": 0.4, "fy": 0.6],
      ])
      idleTimerReducer.markIdleHidden()
      let reShownAfterIdle = idleTimerReducer.apply([
        "op": "show",
        "windowId": 7,
        "phase": "resting",
        "identity": ownerDict(gen: 1, seq: 9),
        "point": ["fx": 0.4, "fy": 0.6],
      ])
      var reShownOk = false
      if case .show = reShownAfterIdle { reShownOk = true }
      check("markIdleHidden allows same-sequence re-show after 2s resting timeout", reShownOk)

      // 8. Concurrent independent runs (both starting at generation 1) never suppress each other,
      //    hiding Run A does not hide active Run B, and Run A's tombstone survives after Run B hides.
      var multiRunReducer = OverlayCommandReducer()
      func runOwner(_ runId: String, target: String, gen: Int, seq: Int) -> [String: Any] {
        [
          "environmentId": "local",
          "runId": runId,
          "turnId": "turn-1",
          "targetId": target,
          "generation": gen,
          "sequence": seq,
        ]
      }
      let runAShow = multiRunReducer.apply([
        "op": "show",
        "windowId": 10,
        "phase": "acting",
        "identity": runOwner("run-A", target: "win:10", gen: 1, seq: 1),
        "point": ["fx": 0.2, "fy": 0.2],
      ])
      let runBShow = multiRunReducer.apply([
        "op": "show",
        "windowId": 20,
        "phase": "acting",
        "identity": runOwner("run-B", target: "win:20", gen: 1, seq: 1),
        "point": ["fx": 0.8, "fy": 0.8],
      ])
      let runAHideWhileBActive = multiRunReducer.apply([
        "op": "hide",
        "identity": runOwner("run-A", target: "win:10", gen: 1, seq: 2),
        "phase": "hidden",
        "reason": "idle",
      ])
      let runBHide = multiRunReducer.apply([
        "op": "hide",
        "identity": runOwner("run-B", target: "win:20", gen: 1, seq: 2),
        "phase": "hidden",
        "reason": "idle",
      ])
      let delayedRunARevive = multiRunReducer.apply([
        "op": "show",
        "windowId": 10,
        "phase": "acting",
        "identity": runOwner("run-A", target: "win:10", gen: 1, seq: 3),
        "point": ["fx": 0.3, "fy": 0.3],
      ])
      var runAOk = false
      var runBOk = false
      if case let .show(p) = runAShow, p.windowId == 10 { runAOk = true }
      if case let .show(p) = runBShow, p.windowId == 20 { runBOk = true }
      check(
        "concurrent runs at generation 1 do not suppress each other and tombstones survive across runs",
        runAOk
          && runBOk
          && runAHideWhileBActive == .ignore
          && runBHide == .hide(reason: "idle")
          && delayedRunARevive == .ignore)

      // 9. Same-turn target switch A (gen 1) -> B (gen 2) still drops late gen-1 report for A.
      var sameTurnReducer = OverlayCommandReducer()
      _ = sameTurnReducer.apply([
        "op": "show",
        "windowId": 10,
        "phase": "acting",
        "identity": runOwner("run-X", target: "win:10", gen: 1, seq: 1),
        "point": ["fx": 0.2, "fy": 0.2],
      ])
      let switchedToB = sameTurnReducer.apply([
        "op": "show",
        "windowId": 20,
        "phase": "acting",
        "identity": runOwner("run-X", target: "win:20", gen: 2, seq: 1),
        "point": ["fx": 0.7, "fy": 0.7],
      ])
      let lateSameTurnA = sameTurnReducer.apply([
        "op": "show",
        "windowId": 10,
        "phase": "acting",
        "identity": runOwner("run-X", target: "win:10", gen: 1, seq: 2),
        "point": ["fx": 0.4, "fy": 0.4],
      ])
      // Terminal hide for B (gen 2) MUST NOT reopen the turn gate for stale A (gen 1), even on
      // a same-sequence overlayOnly replay; only a new target switch at gen 3 may draw A again.
      let endB = sameTurnReducer.apply([
        "op": "hide",
        "identity": runOwner("run-X", target: "win:20", gen: 2, seq: 2),
        "phase": "hidden",
        "reason": "idle",
      ])
      let staleReplayAAfterBEnded = sameTurnReducer.apply([
        "op": "show",
        "windowId": 10,
        "phase": "acting",
        "identity": runOwner("run-X", target: "win:10", gen: 1, seq: 1),
        "point": ["fx": 0.2, "fy": 0.2],
        "overlayOnly": true,
      ])
      let freshSwitchBackToA = sameTurnReducer.apply([
        "op": "show",
        "windowId": 10,
        "phase": "acting",
        "identity": runOwner("run-X", target: "win:10", gen: 3, seq: 1),
        "point": ["fx": 0.5, "fy": 0.5],
      ])
      var switchedOk = false
      var freshAOk = false
      if case let .show(p) = switchedToB, p.windowId == 20 { switchedOk = true }
      if case let .show(p) = freshSwitchBackToA, p.windowId == 10 { freshAOk = true }
      check(
        "same-turn target switch A (gen 1) -> B (gen 2) -> end B keeps rejecting stale A (gen 1) overlayOnly replay and accepts fresh A (gen 3)",
        switchedOk
          && lateSameTurnA == .ignore
          && endB == .hide(reason: "idle")
          && staleReplayAAfterBEnded == .ignore
          && freshAOk)

      // 10. Unscoped overlayOnly hide (from shared setEnabled(false) when border is off) hides
      //     whichever scoped run is visible without poisoning its tombstone, and restores cleanly.
      var crossRunDisable = OverlayCommandReducer()
      _ = crossRunDisable.apply([
        "op": "show",
        "windowId": 10,
        "phase": "acting",
        "identity": runOwner("run-A", target: "win:10", gen: 1, seq: 1),
        "point": ["fx": 0.2, "fy": 0.2],
        "showCursor": true,
        "showBorder": false,
      ])
      let unscopedDisableHide = crossRunDisable.apply([
        "op": "hide",
        "reason": "idle",
        "overlayOnly": true,
      ])
      let restoreRunAAfterDisable = crossRunDisable.apply([
        "op": "show",
        "windowId": 10,
        "phase": "acting",
        "identity": runOwner("run-A", target: "win:10", gen: 1, seq: 1),
        "point": ["fx": 0.2, "fy": 0.2],
        "showCursor": true,
        "showBorder": false,
        "overlayOnly": true,
      ])
      var restoredAOk = false
      if case let .show(p) = restoreRunAAfterDisable, p.windowId == 10, p.cursorVisible {
        restoredAOk = true
      }
      check(
        "unscoped overlayOnly hide hides active scoped run A and allows same-sequence restore",
        unscopedDisableHide == .hide(reason: "idle") && restoredAOk)

      // 11. After unscoped overlayOnly hide (both visuals off) and another run B ending,
      //     Swift does not retain stale activeOwner A and accepts the next unscoped bind/launch show.
      var disabledDiverge = OverlayCommandReducer()
      _ = disabledDiverge.apply([
        "op": "show",
        "windowId": 10,
        "phase": "acting",
        "identity": runOwner("run-A", target: "win:10", gen: 1, seq: 1),
        "point": ["fx": 0.2, "fy": 0.2],
        "showCursor": true,
        "showBorder": false,
      ])
      _ = disabledDiverge.apply([
        "op": "hide",
        "reason": "idle",
        "overlayOnly": true,
      ])
      _ = disabledDiverge.apply([
        "op": "hide",
        "identity": runOwner("run-B", target: "win:20", gen: 1, seq: 2),
        "phase": "hidden",
        "reason": "idle",
      ])
      let nextUnscopedBind = disabledDiverge.apply([
        "op": "show",
        "windowId": 30,
        "phase": "thinking",
        "showCursor": true,
        "showBorder": true,
      ])
      var nextBindOk = false
      if case let .show(p) = nextUnscopedBind, p.windowId == 30 { nextBindOk = true }
      check(
        "overlayOnly hide clears activeOwner so a subsequent unscoped bind/launch show is accepted",
        disabledDiverge.accepted == nil && nextBindOk)
    }

    // Layout & motion helpers (v1 Overlay.swift:85,286,290).
    do {
      let durShort = OverlayCursorLayout.glideDuration(distance: 8)
      let durLong = OverlayCursorLayout.glideDuration(distance: 2000)
      let p0 = OverlayCursorLayout.minimumJerkProgress(0)
      let pHalf = OverlayCursorLayout.minimumJerkProgress(0.5)
      let p1 = OverlayCursorLayout.minimumJerkProgress(1)
      let originMid = OverlayCursorLayout.labelOrigin(
        cursorPoint: CGPoint(x: 100, y: 100),
        labelSize: CGSize(width: 80, height: 18),
        panelSize: CGSize(width: 400, height: 300))
      let originEdge = OverlayCursorLayout.labelOrigin(
        cursorPoint: CGPoint(x: 380, y: 20),
        labelSize: CGSize(width: 80, height: 18),
        panelSize: CGSize(width: 400, height: 300))
      check(
        "v1 motion curve bounds and cursor name label edge clamping work",
        OverlayCursorLayout.margin == 24
          && durShort >= 0.15 && durLong <= 0.45 && durLong > durShort
          && abs(p0) < 1e-9 && abs(pHalf - 0.5) < 1e-9 && abs(p1 - 1.0) < 1e-9
          && originMid.x > 100 && originMid.y < 100
          && originEdge.x + 80 <= 400 && originEdge.y >= 2)
    }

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

    // How long a resting cursor stays parked (--rest-ms <n> / --rest-ms=<n>).
    for good: ([String], Double) in [
      (["--mcp"], 2), (["--rest-ms", "250"], 0.25), (["--rest-ms=10000"], 10),
      (["--mcp", "--overlay-fd", "9", "--rest-ms", "4000", "--compact"], 4),
      (["--mcp", "--", "--rest-ms", "4000"], 2),
    ] {
      check("rest delay of \(good.0) is \(good.1) s", OverlayRestDelay.resolve(arguments: good.0) == good.1)
    }
    for bad in [
      ["--rest-ms"], ["--rest-ms="], ["--rest-ms", "249"], ["--rest-ms", "10001"], ["--rest-ms", "0"], ["--rest-ms", "-500"],
      ["--rest-ms", "+500"], ["--rest-ms", "0500"], ["--rest-ms", "1e3"], ["--rest-ms", "99999999999999999999"], ["--rest-ms", "٣٠٠"],
      ["--rest-ms", "500", "--rest-ms", "600"], ["--rest-ms=500", "--rest-ms", "500"],
    ] {
      check("rest delay falls back to 2 s on \(bad)", OverlayRestDelay.resolve(arguments: bad) == 2)
    }

    // Resting dim and click ring (TS cursor parity, v1 agentBrowserCursorLogic.ts:3-6 and
    // recordingCompositor.ts:157-183 @ 916b5ccc1b2).
    do {
      var reducer = OverlayCommandReducer()
      var gate = OverlayClickRingGate()
      func show(_ phase: String, seq: Int, needsYou: Bool = false, scoped: Bool = true,
        overlayOnly: Bool = false, showCursor: Bool = true) -> OverlayShowPlan?
      {
        var command: [String: Any] = [
          "op": "show", "windowId": 9, "phase": phase, "point": ["fx": 0.5, "fy": 0.5],
          "needsYou": needsYou, "overlayOnly": overlayOnly, "showCursor": showCursor,
        ]
        if scoped {
          command["identity"] = [
            "environmentId": "local", "runId": "run-r", "turnId": "turn-r", "targetId": "win:9",
            "generation": 1, "sequence": seq,
          ]
        }
        if case let .show(plan) = reducer.apply(command) { return plan }
        return nil
      }
      let resting = show("resting", seq: 1)
      check("a resting cursor draws at 0.35", resting?.cursorOpacity == 0.35)
      check(
        "a resting cursor that needs the person draws at full opacity",
        show("resting", seq: 2, needsYou: true)?.cursorOpacity == 1.0)
      check("a moving cursor draws at full opacity", show("moving", seq: 3)?.cursorOpacity == 1.0)
      check("resting never rings", resting.map { !gate.shouldRing($0, reducedMotion: false) } ?? false)
      let acting = show("acting", seq: 4)
      check(
        "an acting show with a new sequence rings once",
        acting.map { gate.shouldRing($0, reducedMotion: false) } ?? false)
      let redraw = show("acting", seq: 4, overlayOnly: true)
      check(
        "an overlay-only redraw of the same sequence does not ring again",
        redraw != nil && !gate.shouldRing(redraw!, reducedMotion: false))
      let next = show("acting", seq: 5)
      check(
        "under reduced motion the next action does not ring",
        next != nil && !gate.shouldRing(next!, reducedMotion: true))
      let after = show("acting", seq: 6)
      check(
        "the following action rings again",
        after.map { gate.shouldRing($0, reducedMotion: false) } ?? false)
      check(
        "a moving show does not ring",
        show("moving", seq: 7).map { !gate.shouldRing($0, reducedMotion: false) } ?? false)
      var unscopedReducer = OverlayCommandReducer()
      var unscopedGate = OverlayClickRingGate()
      if case let .show(plan) = unscopedReducer.apply([
        "op": "show", "windowId": 9, "phase": "acting", "point": ["fx": 0.5, "fy": 0.5],
      ]) {
        check("an unscoped acting show does not ring", !unscopedGate.shouldRing(plan, reducedMotion: false))
      } else {
        check("an unscoped acting show does not ring", false)
      }
    }

    // DF-104: showGeneration increments ONLY when transitioning to .shown (never on hide, status,
    // ignored show, or hide-via-show).
    do {
      var reducer = OverlayCommandReducer()
      var showGen = OverlayShowGeneration()
      let owner1: [String: Any] = [
        "environmentId": "local", "runId": "run-g", "turnId": "turn-g", "targetId": "win:9",
        "generation": 1, "sequence": 2,
      ]
      let firstShow = reducer.apply([
        "op": "show", "windowId": 9, "phase": "acting", "identity": owner1,
        "point": ["fx": 0.5, "fy": 0.5],
      ])
      showGen.record(firstShow.outcome)
      let afterFirstShow = showGen.value

      let hidePlan = reducer.apply(["op": "hide", "reason": "capture"])
      showGen.record(hidePlan.outcome)
      let afterHide = showGen.value

      // Stale show (ignored) and status message arriving while confirmHidden is in-flight
      // must NOT bump showGeneration.
      let staleShow = reducer.apply([
        "op": "show", "windowId": 9, "phase": "moving",
        "identity": [
          "environmentId": "local", "runId": "run-g", "turnId": "turn-g", "targetId": "win:9",
          "generation": 1, "sequence": 1,
        ],
      ])
      showGen.record(staleShow.outcome)
      let statusPlan = reducer.apply(["op": "status", "message": "Working"])
      showGen.record(statusPlan.outcome)
      let hideViaShow = reducer.apply([
        "op": "show", "windowId": 9, "phase": "hidden",
        "identity": [
          "environmentId": "local", "runId": "run-g", "turnId": "turn-g", "targetId": "win:9",
          "generation": 1, "sequence": 3,
        ],
      ])
      showGen.record(hideViaShow.outcome)
      let afterNoOpsAndHides = showGen.value

      let nextShow = reducer.apply([
        "op": "show", "windowId": 9, "phase": "acting",
        "identity": [
          "environmentId": "local", "runId": "run-g", "turnId": "turn-g", "targetId": "win:9",
          "generation": 2, "sequence": 1,
        ],
        "point": ["fx": 0.6, "fy": 0.4],
      ])
      showGen.record(nextShow.outcome)
      let afterNextShow = showGen.value

      check(
        "showGeneration increments only on .shown and stays unchanged across hide, status, ignored show, and hide-via-show",
        firstShow.outcome == .shown
          && afterFirstShow == 1
          && hidePlan.outcome == .hidden
          && afterHide == 1
          && staleShow.outcome == .unchanged
          && statusPlan.outcome == .unchanged
          && hideViaShow.outcome == .hidden
          && afterNoOpsAndHides == 1
          && nextShow.outcome == .shown
          && afterNextShow == 2)
    }

    exit(failures == 0 ? 0 : 1)
  }
}
