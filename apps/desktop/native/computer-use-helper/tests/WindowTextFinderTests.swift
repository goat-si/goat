// Checks for WindowTextFinder.swift: pure parts, deadline logic held at gates, and the fast level of
// Vision on drawn pictures. The accurate level compiles a model per binary (about half a minute), so
// it is left to live runs.

import CoreGraphics
import CoreText
import Foundation

nonisolated(unsafe) var failures = 0
func check(_ name: String, _ ok: Bool) {
  if ok { print("ok   \(name)") } else { failures += 1; print("FAIL \(name)") }
}

func code(_ work: () throws -> Void) -> String? {
  do { try work(); return nil } catch { return (error as? WindowTextError)?.code ?? "other" }
}

let fastNames = ["en-US", "fr-FR", "de-DE"]
let accurateNames = fastNames + ["ko-KR", "ja-JP", "zh-Hans", "zh-Hant", "ru-RU"]

func plan(_ query: String, _ accuracy: String? = nil, _ languages: [String]? = nil) throws
  -> WindowTextPlan
{
  try WindowTextPlan.make(query: query, accuracy: accuracy, languages: languages) {
    $0 == .fast ? fastNames : accurateNames
  }
}

func draw(_ words: [(String, CGFloat, CGFloat)], points: CGSize, scale: CGFloat, size: CGFloat = 15)
  -> CGImage
{
  let width = Int(points.width * scale), height = Int(points.height * scale)
  let context = CGContext(
    data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
    space: CGColorSpace(name: CGColorSpace.sRGB)!,
    bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
  context.setFillColor(CGColor(gray: 1, alpha: 1))
  context.fill(CGRect(x: 0, y: 0, width: width, height: height))
  let font = CTFontCreateUIFontForLanguage(.system, size * scale, nil)!
  for (word, x, top) in words {
    let text = NSAttributedString(
      string: word, attributes: [NSAttributedString.Key(kCTFontAttributeName as String): font])
    context.textPosition = CGPoint(x: x * scale, y: CGFloat(height) - (top + size) * scale)
    CTLineDraw(CTLineCreateWithAttributedString(text), context)
  }
  return context.makeImage()!
}

func query(_ text: String, budget: Int = 3000, extra: [String: Any] = [:]) throws -> WindowTextQuery {
  try WindowTextQuery(["query": text, "budgetMs": budget].merging(extra) { $1 })
}

/// A reader the test opens: warm-up and reads wait at their gate until told to go on.
final class GatedReader: WindowTextReading, @unchecked Sendable {
  let warmGate = DispatchSemaphore(value: 0)
  let readGate = DispatchSemaphore(value: 0)
  let lock = NSLock()
  var reads = 0
  var warmUps = 0
  var failWarmUp = false
  var noLanguages = false
  func languages(_ level: WindowTextPlan.Level) -> [String] {
    if lock.withLock({ noLanguages }) { return [] }
    return level == .fast ? fastNames : accurateNames
  }
  func read(_ image: CGImage, plan: WindowTextPlan, cancel: WindowTextCancel) throws -> [RecognizedLine] {
    if image.width == 96 {
      let fail = lock.withLock { () -> Bool in warmUps += 1; return failWarmUp }
      warmGate.wait()
      if fail { throw WindowTextError(code: "x", message: "x") }
      return []
    }
    lock.withLock { reads += 1 }
    readGate.wait()
    return [
      RecognizedLine(
        text: "Save", confidence: 0.5, bounds: CGRect(x: 0.5, y: 0.5, width: 0.1, height: 0.1),
        box: { _ in nil })
    ]
  }
}

@main
struct WindowTextFinderTests {
  static let window = CGSize(width: 800, height: 500)

  static func vision(
    _ text: String, _ words: [(String, CGFloat, CGFloat)], scale: CGFloat, masks: [CGRect] = []
  ) throws -> [String: Any] {
    let rows = masks.map {
      ["x": $0.minX, "y": $0.minY, "width": $0.width, "height": $0.height] as [String: Any]
    }
    let image = draw(words, points: window, scale: scale)
    // The first request loads the level; keep asking until it has.
    for _ in 0..<60 {
      let found = try WindowTextFinder.shared.find(
        query(
          text,
          extra: ["redactRects": rows, "basis": ["width": window.width, "height": window.height]])
      ) { _ in
        WindowTextCapture(image: image, frame: CGRect(origin: CGPoint(x: 100, y: 50), size: window))
      }
      if found["warming"] as? Bool != true { return found }
    }
    return [:]
  }

  static func center(_ found: [String: Any], _ index: Int = 0) -> CGPoint {
    guard let rows = found["matches"] as? [[String: Any]], rows.indices.contains(index),
      let b = rows[index]["bounds"] as? [String: Double]
    else { return CGPoint(x: -1, y: -1) }
    return CGPoint(x: b["x"]! + b["width"]! / 2, y: b["y"]! + b["height"]! / 2)
  }

  static func main() {
    plans()
    matching()
    geometry()
    requests()
    deadlines()
    pictures()
    if failures > 0 { print("\(failures) failed"); exit(1) }
  }

  static func plans() {
    check("Latin query reads fast in English", (try? plan("Save as")) == WindowTextPlan(level: .fast, languages: ["en-US"]))
    check("Western accents stay fast", (try? plan("Über"))?.level == .fast)
    check("Korean query selects accurate Korean", (try? plan("저장")) == WindowTextPlan(level: .accurate, languages: ["ko-KR", "en-US"]))
    check("Kana makes Han Japanese", (try? plan("保存する"))?.languages == ["ja-JP", "en-US"])
    check("Han alone is Chinese", (try? plan("保存"))?.languages == ["zh-Hans", "zh-Hant", "en-US"])
    check("Latin letters outside Western Europe need accurate", (try? plan("Zażółć"))?.level == .accurate)
    check("explicit fast with Korean is refused", code { _ = try plan("저장", "fast") } == "language_unsupported")
    check("explicit fast with a language it lacks is refused", code { _ = try plan("Save", "fast", ["ko"]) } == "language_unsupported")
    check("a language alone selects the level that has it", (try? plan("Save", nil, ["ko"])) == WindowTextPlan(level: .accurate, languages: ["ko-KR"]))
    check("a fast language keeps fast", (try? plan("Datei", nil, ["de"])) == WindowTextPlan(level: .fast, languages: ["de-DE"]))
    check("an unknown language is refused", code { _ = try plan("Save", nil, ["xx"]) } == "language_unsupported")
    check("a script this macOS lacks is refused", code { _ = try plan("ไทย") } == "language_unsupported")
    check("an unknown accuracy is a bad request", code { _ = try plan("Save", "best") } == "bad_request")
  }

  static func hits(_ query: String, _ line: String, caseSensitive: Bool = false) -> Int {
    WindowTextMatcher(query: query, caseSensitive: caseSensitive)?.ranges(in: line).count ?? -1
  }

  static func matching() {
    check("case is ignored by default", hits("save", "Save") == 1)
    check("case counts when asked", hits("save", "Save", caseSensitive: true) == 0)
    check("a word inside another is no match", hits("Save", "Unsaved changes") == 0)
    check("a digit ends no word", hits("Layer 1", "Layer 12") == 0)
    check("a word beside punctuation matches", hits("Save", "(Save)") == 1)
    check("two on one line are two", hits("Save", "Save Save") == 2)
    check("a dropped space still matches", hits("Sign in", "Signin") == 1)
    check("extra spaces still match", hits("Save as", "Save   As") == 1)
    check("ellipsis spellings are equal", hits("Save As...", "Save As\u{2026}") == 1 && hits("Save As\u{2026}", "Save As...") == 1)
    check("quote spellings are equal", hits("Don't Save", "Don\u{2019}t Save") == 1)
    check("Korean matches inside a word", hits("저장", "저장하기") == 1)
    check("pattern characters are plain text", hits("a.c", "abc") == 0 && hits("C++", "C++ file") == 1)
    check("white space is no query", hits("  ", "a b") == -1)
    let line = " Save "
    let range = WindowTextMatcher(query: "Save", caseSensitive: false)!.ranges(in: line)[0]
    check("exact ignores the spaces around", WindowTextMatcher.isWhole(range, of: line))
    let longer = "Don't Save"
    let part = WindowTextMatcher(query: "Save", caseSensitive: false)!.ranges(in: longer)[0]
    check("a part of a line is not exact", !WindowTextMatcher.isWhole(part, of: longer))
  }

  static func geometry() {
    let box = WindowTextPicture.bounds(CGRect(x: 0.25, y: 0.75, width: 0.5, height: 0.125), window: window)
    check("a Vision box counts from the top", box == CGRect(x: 200, y: 62.5, width: 400, height: 62.5))
    let over = WindowTextPicture.bounds(CGRect(x: 0.9, y: -0.1, width: 0.5, height: 0.2), window: window)
    check("a box stays inside the window", over.maxX <= 800 && over.maxY <= 500)
    check("1x is enlarged to 2x", WindowTextPicture.enlargement(pixelWidth: 800, windowWidth: 800) == 2)
    check("2x stays", WindowTextPicture.enlargement(pixelWidth: 1600, windowWidth: 800) == 1)
    check("a wide window is enlarged up to the limit", WindowTextPicture.enlargement(pixelWidth: 2560, windowWidth: 2560) == 1.5)
    check("no enlargement past the limit", WindowTextPicture.enlargement(pixelWidth: 3840, windowWidth: 5120) == 1)
  }

  static func requests() {
    check("an empty query is refused", code { _ = try query(" ") } == "bad_request")
    check("a long query is refused", code { _ = try query(String(repeating: "a", count: 257)) } == "bad_request")
    check("a budget is required", code { _ = try WindowTextQuery(["query": "a"]) } == "bad_request")
    check("a budget past the limit is refused", code { _ = try query("a", budget: 10_001) } == "bad_request")
    check("languages must be strings", code { _ = try query("a", extra: ["languages": [1]]) } == "bad_request")
    let mask: [String: Any] = ["x": 1, "y": 1, "width": 2, "height": 2]
    check("masks need the size they were measured in", code { _ = try query("a", extra: ["redactRects": [mask]]) } == "bad_request")
    check("a malformed mask refuses the call", code { _ = try query("a", extra: ["redactRects": [["x": 1]], "basis": ["width": 1, "height": 1]]) } == "bad_request")
    check("masks that are no list refuse the call", code { _ = try query("a", extra: ["redactRects": "none"]) } == "bad_request")
  }

  static func deadlines() {
    let image = draw([], points: window, scale: 1)
    let taken = WindowTextCapture(image: image, frame: CGRect(origin: .zero, size: window))
    let reader = GatedReader()
    let finder = WindowTextFinder(reader: reader)
    let captures = Counter()
    let run = { (budget: Int) -> [String: Any] in
      (try? finder.find(query("Save", budget: budget)) { _ in captures.add(); return taken }) ?? [:]
    }
    let first = run(5000)
    check("a loading model says so", first["timedOut"] as? Bool == true && first["warming"] as? Bool == true)
    check("no window is captured while it loads", captures.value == 0)
    check("it says so before the budget is over", (first["elapsedMs"] as? Int ?? 9999) < 4000)
    _ = run(1)
    check("one warm-up serves every call", reader.lock.withLock { reader.warmUps } == 1)
    reader.warmGate.signal()
    reader.readGate.signal()
    var found = run(5000)
    for _ in 0..<20 where found["warming"] as? Bool == true { found = run(5000) }
    check("a warm model reads", found["total"] as? Int == 1 && found["timedOut"] as? Bool == false)
    let row = (found["matches"] as? [[String: Any]])?.first
    check("a whole line's box is exact", row?["exact"] as? Bool == true && row?["approximate"] as? Bool == false)
    let slow = [run(50), run(50)]
    check("a read past its budget times out warm", slow.allSatisfy { $0["timedOut"] as? Bool == true && $0["warming"] as? Bool == false && $0["total"] as? Int == 0 })
    let before = captures.value
    let third = run(50)
    check("two stuck reads leave no slot", third["timedOut"] as? Bool == true && captures.value == before)
    for _ in 0..<3 { reader.readGate.signal() }
    let again = run(5000)
    check("a slot comes back when a stuck read ends", again["total"] as? Int == 1)
    check(
      "a refusal from the capture is passed on",
      code { _ = try finder.find(query("Save")) { _ in throw WindowTextError(code: "private", message: "") } } == "private")
    reader.readGate.signal()
    let resized = WindowTextCapture(image: image, frame: CGRect(x: 0, y: 0, width: 700, height: 500))
    let mask: [String: Any] = ["x": 1, "y": 1, "width": 2, "height": 2]
    let reads = reader.lock.withLock { reader.reads }
    check(
      "masks of another window size refuse",
      code {
        _ = try finder.find(
          query("Save", extra: ["redactRects": [mask], "basis": ["width": 800, "height": 500]])
        ) { _ in resized }
      } == "windowMoved")
    check("and nothing is read", reader.lock.withLock { reader.reads } == reads)

    let broken = GatedReader()
    broken.failWarmUp = true
    broken.warmGate.signal()
    let failing = WindowTextFinder(reader: broken)
    check("a failed warm-up is an error", code { _ = try failing.find(query("Save")) { _ in taken } } == "recognitionFailed")
    broken.lock.withLock { broken.failWarmUp = false }
    broken.warmGate.signal()
    broken.readGate.signal()
    check("the next call warms up again", (try? failing.find(query("Save")) { _ in taken })?["total"] as? Int == 1)

    let mute = GatedReader()
    mute.noLanguages = true
    let silent = WindowTextFinder(reader: mute)
    check("no languages at all is an error, not loading", code { _ = try silent.find(query("Save")) { _ in taken } } == "recognitionFailed")
    mute.lock.withLock { mute.noLanguages = false }
    mute.warmGate.signal()
    mute.readGate.signal()
    check("the next call asks for them again", (try? silent.find(query("Save")) { _ in taken })?["total"] as? Int == 1)
  }

  static func pictures() {
    let words: [(String, CGFloat, CGFloat)] = [
      ("Publish", 610, 400), ("Cancel", 60, 60), ("Export as PDF", 300, 220),
    ]
    for scale in [CGFloat(1), 2] {
      let tag = "\(Int(scale))x"
      guard let found = try? vision("Publish", words, scale: scale) else {
        check("\(tag) picture is read", false)
        continue
      }
      let at = center(found)
      check("\(tag) finds the word once", found["total"] as? Int == 1)
      check("\(tag) puts the point on the word", (610...665).contains(at.x) && (398...420).contains(at.y))
      let part = (try? vision("PDF", words, scale: scale)) ?? [:]
      let partAt = center(part)
      check("\(tag) puts a part's point on the part", (362...405).contains(partAt.x) && (218...240).contains(partAt.y))
      let hidden = try? vision(
        "Publish", words, scale: scale, masks: [CGRect(x: 608, y: 398, width: 60, height: 22)])
      check("\(tag) a masked word is not read", hidden?["total"] as? Int == 0 && hidden?["timedOut"] as? Bool == false)
      let other = try? vision(
        "Cancel", words, scale: scale, masks: [CGRect(x: 608, y: 398, width: 60, height: 22)])
      check("\(tag) the mask covers nothing else", other?["total"] as? Int == 1)
    }
  }
}

final class Counter: @unchecked Sendable {
  private let lock = NSLock()
  private var count = 0
  func add() { lock.withLock { count += 1 } }
  var value: Int { lock.withLock { count } }
}
