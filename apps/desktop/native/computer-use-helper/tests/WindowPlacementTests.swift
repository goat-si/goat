import CoreGraphics
import Foundation

final class FakeWindow: PlaceableWindow {
  var rect: CGRect?
  var isFullScreen = false
  var isMinimized = false
  var isMovable = true
  var smallest = CGSize(width: 1, height: 1)
  var refusesOrigin = false
  var calls = 0
  init(_ rect: CGRect?) { self.rect = rect }
  var frame: CGRect? { rect }
  func setOrigin(_ origin: CGPoint) -> Bool {
    calls += 1
    if refusesOrigin && origin != CGPoint(x: 10, y: 20) { return false }
    rect?.origin = origin
    return true
  }
  func setSize(_ size: CGSize) -> Bool {
    calls += 1
    rect?.size = CGSize(width: max(size.width, smallest.width), height: max(size.height, smallest.height))
    return true
  }
}

@main
enum WindowPlacementTests {
  static func main() {
    var failures = 0
    func check(_ name: String, _ ok: Bool) {
      print((ok ? "ok   " : "FAIL ") + name)
      if !ok { failures += 1 }
    }
    func failed(_ result: Result<CGRect, WindowPlacementError>, _ error: WindowPlacementError) -> Bool {
      if case .failure(let found) = result { return found == error }
      return false
    }
    let start = CGRect(x: 10, y: 20, width: 700, height: 500)
    let target = CGRect(x: 600, y: 0, width: 980, height: 900)

    let window = FakeWindow(start)
    check("moves and answers the new frame", (try? WindowPlacement.place(window, at: target).get()) == target)
    let limited = FakeWindow(start)
    limited.smallest = CGSize(width: 1100, height: 100)
    check(
      "answers the size the app really took",
      (try? WindowPlacement.place(limited, at: target).get())?.width == 1100)
    for (name, error, change) in [
      ("full screen", .fullScreen, { $0.isFullScreen = true }),
      ("minimized", .minimized, { $0.isMinimized = true }),
      ("fixed", .fixed, { $0.isMovable = false }),
    ] as [(String, WindowPlacementError, (FakeWindow) -> Void)] {
      let still = FakeWindow(start)
      change(still)
      check(
        "a \(name) window is left alone",
        failed(WindowPlacement.place(still, at: target), error) && still.calls == 0 && still.rect == start)
    }
    let silent = FakeWindow(nil)
    check(
      "an app that does not answer is unknown, never gone",
      failed(WindowPlacement.place(silent, at: target), .unconfirmed)
        && failed(WindowPlacement.frame(of: silent), .unconfirmed) && silent.calls == 0)
    let stuck = FakeWindow(start)
    stuck.refusesOrigin = true
    check(
      "a half move is undone and not claimed",
      failed(WindowPlacement.place(stuck, at: target), .unconfirmed) && stuck.rect == start)
    check("reads need no movable window", (try? WindowPlacement.frame(of: FakeWindow(start)).get()) == start)
    check("a frame needs four finite sides", WindowPlacement.parse(["x": 1, "y": 2, "w": 3]) == nil)
    check("an empty frame is refused", WindowPlacement.parse(["x": 1, "y": 2, "w": 0, "h": 5]) == nil)
    check(
      "a frame survives the round trip",
      WindowPlacement.parse(WindowPlacement.answer(target)["frame"]) == target)
    exit(failures == 0 ? 0 : 1)
  }
}
