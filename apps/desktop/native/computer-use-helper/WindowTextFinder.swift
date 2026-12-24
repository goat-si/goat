// Finds text in one window's picture with Vision, on this machine, for app.findText.
//
// The picture never leaves this process and is dropped with the answer. The first request of a
// recognition level can compile a model for half a minute, so a small drawn picture warms the level
// up first and no window is captured before that has finished.

import CoreGraphics
import CoreText
import Foundation
import Vision

/// A refusal the host sees as "code: message".
struct WindowTextError: Error, Equatable {
  let code: String
  let message: String
}

/// How one query is read: the recognition level and the languages it is told to expect.
struct WindowTextPlan: Equatable {
  enum Level: String { case fast, accurate }
  let level: Level
  let languages: [String]

  /// The languages a query's script needs, or none when the fast level can read it (Latin letters of
  /// Western Europe, digits and punctuation). An empty list with needsAccurate asks for English at
  /// the accurate level: Latin letters the fast level does not know.
  static func script(of query: String) -> (needsAccurate: Bool, languages: [String]) {
    var languages: [String] = []
    var needsAccurate = false
    func add(_ language: String) {
      needsAccurate = true
      if !languages.contains(language) { languages.append(language) }
    }
    let scalars = query.precomposedStringWithCanonicalMapping.unicodeScalars
    let kana = scalars.contains { (0x3040...0x30FF).contains($0.value) }
    let hangul = scalars.contains { (0xAC00...0xD7A3).contains($0.value) }
    for scalar in scalars {
      switch scalar.value {
      case 0x1100...0x11FF, 0x3130...0x318F, 0xAC00...0xD7A3: add("ko-KR")
      case 0x3040...0x30FF: add("ja-JP")
      case 0x3400...0x4DBF, 0x4E00...0x9FFF, 0xF900...0xFAFF:
        if kana { add("ja-JP") } else if hangul { add("ko-KR") } else { add("zh-Hans"); add("zh-Hant") }
      case 0x0400...0x052F: add("ru-RU"); add("uk-UA")
      case 0x0600...0x06FF: add("ar-SA")
      case 0x0900...0x097F: add("hi-IN")
      case 0x0E00...0x0E7F: add("th-TH")
      default:
        if scalar.value > 0xFF, scalar.properties.isAlphabetic { needsAccurate = true }
      }
    }
    return (needsAccurate, languages)
  }

  /// The supported spelling of a language tag: the tag itself, or the one for its language ("ko").
  static func supported(_ tag: String, in known: [String]) -> String? {
    let wanted = tag.replacingOccurrences(of: "_", with: "-").lowercased()
    return known.first { $0.lowercased() == wanted }
      ?? known.first { $0.lowercased().hasPrefix(wanted + "-") }
  }

  static func make(
    query: String, accuracy: String?, languages: [String]?, known: (Level) -> [String]
  ) throws -> WindowTextPlan {
    let script = script(of: query)
    let explicit: Level?
    switch accuracy {
    case nil: explicit = nil
    case "fast": explicit = .fast
    case "accurate": explicit = .accurate
    default:
      throw WindowTextError(code: "bad_request", message: "accuracy must be fast or accurate.")
    }
    let wanted = languages.flatMap { $0.isEmpty ? nil : $0 }
    let fastReads = !script.needsAccurate
      && (wanted ?? []).allSatisfy { supported($0, in: known(.fast)) != nil }
    let level = explicit ?? (fastReads ? .fast : .accurate)
    if level == .fast && !fastReads {
      throw WindowTextError(
        code: "language_unsupported", message: "The fast level cannot read this text or language.")
    }
    let names = known(level)
    var resolved: [String] = []
    if let wanted {
      for tag in wanted {
        guard let name = supported(tag, in: names) else {
          throw WindowTextError(
            code: "language_unsupported", message: "This macOS cannot read one of the languages.")
        }
        if !resolved.contains(name) { resolved.append(name) }
      }
    } else {
      resolved = script.languages.compactMap { supported($0, in: names) }
      if !script.languages.isEmpty && resolved.isEmpty {
        throw WindowTextError(
          code: "language_unsupported", message: "This macOS cannot read the query's language.")
      }
      if let english = supported("en-US", in: names), !resolved.contains(english) {
        resolved.append(english)
      }
    }
    return WindowTextPlan(level: level, languages: resolved)
  }
}

/// Where a query is in one recognised line.
struct WindowTextMatcher {
  private let pattern: NSRegularExpression

  /// Words may be joined or spread differently than on screen, quotes and ellipses may be typed either
  /// way, and a Latin letter or digit at an edge must end a word: "Save" is not in "Unsaved".
  init?(query: String, caseSensitive: Bool) {
    let words = query.precomposedStringWithCanonicalMapping
      .replacingOccurrences(of: "...", with: "\u{2026}")
      .split(whereSeparator: { $0.isWhitespace })
    guard let first = words.first?.first, let last = words.last?.last else { return nil }
    let body = words.map { word in word.map(Self.piece).joined() }.joined(separator: "\\s*")
    let edge = "[\\p{Latin}\\p{N}]"
    let source =
      (Self.isWordEdge(first) ? "(?<!\(edge))" : "") + body
      + (Self.isWordEdge(last) ? "(?!\(edge))" : "")
    guard
      let pattern = try? NSRegularExpression(
        pattern: source, options: caseSensitive ? [] : [.caseInsensitive])
    else { return nil }
    self.pattern = pattern
  }

  private static func piece(_ character: Character) -> String {
    switch character {
    case "\u{2026}": return "(?:\u{2026}|\\.{3})"
    case "'", "\u{2018}", "\u{2019}": return "['\u{2018}\u{2019}]"
    case "\"", "\u{201C}", "\u{201D}": return "[\"\u{201C}\u{201D}]"
    default: return NSRegularExpression.escapedPattern(for: String(character))
    }
  }

  private static func isWordEdge(_ character: Character) -> Bool {
    String(character).range(of: "[\\p{Latin}\\p{N}]", options: .regularExpression) != nil
  }

  func ranges(in line: String) -> [Range<String.Index>] {
    pattern.matches(in: line, range: NSRange(line.startIndex..., in: line))
      .compactMap { Range($0.range, in: line) }
      .filter { !$0.isEmpty }
  }

  /// Whether the match is all there is on the line.
  static func isWhole(_ range: Range<String.Index>, of line: String) -> Bool {
    line[..<range.lowerBound].allSatisfy(\.isWhitespace)
      && line[range.upperBound...].allSatisfy(\.isWhitespace)
  }
}

struct WindowTextMatch: Equatable {
  let text: String
  let line: String
  let confidence: Double
  let exact: Bool
  /// The box is the whole line's because Vision gave none for the matched part.
  let approximate: Bool
  /// Points from the window's top-left corner.
  let bounds: CGRect
}

/// The place of recognised text and the changes made to a picture before it is read.
enum WindowTextPicture {
  static let minScale = 2.0
  static let maxPixelWidth = 3840
  static let maskMargin: CGFloat = 4

  /// How much to enlarge a picture taken at the display's own scale: small text needs two pixels per
  /// point, which a 1x display does not give.
  static func enlargement(pixelWidth: Int, windowWidth: CGFloat) -> CGFloat {
    guard pixelWidth > 0, windowWidth > 0 else { return 1 }
    let scale = Double(pixelWidth) / Double(windowWidth)
    guard scale < minScale else { return 1 }
    return CGFloat(max(1, min(minScale / scale, Double(maxPixelWidth) / Double(pixelWidth))))
  }

  /// The picture enlarged when needed, with the masked rectangles (window points) painted black.
  /// The result always shows exactly the whole window. Nil when it cannot be drawn.
  static func prepared(_ image: CGImage, window: CGSize, masks: [CGRect]) -> CGImage? {
    let factor = enlargement(pixelWidth: image.width, windowWidth: window.width)
    if factor <= 1.01 && masks.isEmpty { return image }
    let width = Int((CGFloat(image.width) * factor).rounded())
    let height = Int((CGFloat(image.height) * factor).rounded())
    guard window.width > 0, window.height > 0, let space = CGColorSpace(name: CGColorSpace.sRGB),
      let context = CGContext(
        data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0, space: space,
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
    else { return nil }
    context.interpolationQuality = .high
    context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
    context.setFillColor(CGColor(gray: 0, alpha: 1))
    let sx = CGFloat(width) / window.width
    let sy = CGFloat(height) / window.height
    for mask in masks {
      let wide = mask.insetBy(dx: -maskMargin, dy: -maskMargin)
      // Core Graphics counts from the bottom.
      context.fill(
        CGRect(
          x: wide.minX * sx, y: CGFloat(height) - wide.maxY * sy, width: wide.width * sx,
          height: wide.height * sy))
    }
    return context.makeImage()
  }

  /// A Vision box (0 to 1, from the bottom-left) in window points from the top-left, inside the window.
  static func bounds(_ box: CGRect, window: CGSize) -> CGRect {
    let whole = CGRect(origin: .zero, size: window)
    return CGRect(
      x: box.minX * window.width, y: (1 - box.maxY) * window.height,
      width: box.width * window.width, height: box.height * window.height
    ).intersection(whole)
  }

  static func warmUp() -> CGImage? {
    guard let space = CGColorSpace(name: CGColorSpace.sRGB),
      let context = CGContext(
        data: nil, width: 96, height: 48, bitsPerComponent: 8, bytesPerRow: 0, space: space,
        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue),
      let font = CTFontCreateUIFontForLanguage(.system, 24, nil)
    else { return nil }
    context.setFillColor(CGColor(gray: 1, alpha: 1))
    context.fill(CGRect(x: 0, y: 0, width: 96, height: 48))
    let text = NSAttributedString(
      string: "Aa", attributes: [NSAttributedString.Key(kCTFontAttributeName as String): font])
    context.textPosition = CGPoint(x: 8, y: 14)
    CTLineDraw(CTLineCreateWithAttributedString(text), context)
    return context.makeImage()
  }
}

/// One line as the recogniser read it. box gives the place of a part, or nil when it has none.
struct RecognizedLine {
  let text: String
  let confidence: Double
  let bounds: CGRect
  let box: (Range<String.Index>) -> CGRect?
}

/// Reads the text of a picture. The live one is Vision; tests hold it at a gate.
protocol WindowTextReading: AnyObject {
  func languages(_ level: WindowTextPlan.Level) -> [String]
  func read(_ image: CGImage, plan: WindowTextPlan, cancel: WindowTextCancel) throws -> [RecognizedLine]
}

/// Carries a budget's end to the read under way.
final class WindowTextCancel: @unchecked Sendable {
  private let lock = NSLock()
  private var action: (() -> Void)?
  private var cancelled = false

  var isCancelled: Bool { lock.withLock { cancelled } }

  func onCancel(_ action: @escaping () -> Void) {
    let now = lock.withLock { () -> Bool in
      if cancelled { return true }
      self.action = action
      return false
    }
    if now { action() }
  }

  func cancel() {
    let action = lock.withLock { () -> (() -> Void)? in
      cancelled = true
      defer { self.action = nil }
      return self.action
    }
    action?()
  }
}

final class VisionWindowText: WindowTextReading {
  private func request(_ level: WindowTextPlan.Level) -> VNRecognizeTextRequest {
    let request = VNRecognizeTextRequest()
    request.recognitionLevel = level == .fast ? .fast : .accurate
    // Labels are not sentences: a correction would turn them into other words.
    request.usesLanguageCorrection = false
    return request
  }

  func languages(_ level: WindowTextPlan.Level) -> [String] {
    (try? request(level).supportedRecognitionLanguages()) ?? []
  }

  func read(_ image: CGImage, plan: WindowTextPlan, cancel: WindowTextCancel) throws -> [RecognizedLine] {
    let request = request(plan.level)
    request.recognitionLanguages = plan.languages
    cancel.onCancel { request.cancel() }
    try VNImageRequestHandler(cgImage: image, options: [:]).perform([request])
    return (request.results ?? []).compactMap { seen in
      guard let best = seen.topCandidates(1).first else { return nil }
      return RecognizedLine(
        text: best.string, confidence: Double(best.confidence), bounds: seen.boundingBox,
        box: { range in (try? best.boundingBox(for: range))?.boundingBox })
    }
  }
}

struct WindowTextQuery {
  static let budgets = 1...10_000
  static let maxQueryUnits = 256
  static let maxMasks = 256
  let text: String
  let accuracy: String?
  let languages: [String]?
  let caseSensitive: Bool
  let budgetMs: Int
  let masks: [CGRect]
  /// The window size the masks were measured in.
  let maskedSize: CGSize?

  init(_ params: [String: Any]) throws {
    func bad(_ message: String) -> WindowTextError { WindowTextError(code: "bad_request", message: message) }
    guard let text = params["query"] as? String, text.utf16.count <= Self.maxQueryUnits,
      text.contains(where: { !$0.isWhitespace })
    else { throw bad("query must be 1 to 256 characters.") }
    guard let budget = params["budgetMs"] as? Int, Self.budgets.contains(budget) else {
      throw bad("budgetMs is missing or out of range.")
    }
    if let value = params["accuracy"], !(value is String) { throw bad("accuracy must be a string.") }
    if let value = params["languages"], !(value is [String]) {
      throw bad("languages must be a string array.")
    }
    func side(_ object: [String: Any], _ name: String) -> Double? {
      (object[name] as? NSNumber)?.doubleValue
    }
    let rows = params["redactRects"] ?? [[String: Any]]()
    guard let rows = rows as? [[String: Any]], rows.count <= Self.maxMasks else {
      throw bad("redactRects must be a short list of rectangles.")
    }
    masks = try rows.map { row in
      guard let x = side(row, "x"), let y = side(row, "y"), let w = side(row, "width"),
        let h = side(row, "height"), [x, y, w, h].allSatisfy(\.isFinite), w >= 0, h >= 0
      else { throw bad("redactRects must hold finite rectangles.") }
      return CGRect(x: x, y: y, width: w, height: h)
    }
    if let basis = params["basis"] as? [String: Any], let w = side(basis, "width"),
      let h = side(basis, "height"), w > 0, h > 0
    {
      maskedSize = CGSize(width: w, height: h)
    } else {
      maskedSize = nil
    }
    // A mask without the size it was measured in cannot be placed.
    if !masks.isEmpty && maskedSize == nil { throw bad("redactRects need a basis.") }
    self.text = text
    accuracy = params["accuracy"] as? String
    languages = params["languages"] as? [String]
    caseSensitive = params["caseSensitive"] as? Bool ?? false
    budgetMs = budget
  }
}

/// A window's picture and the place it was taken in (screen points).
struct WindowTextCapture {
  let image: CGImage
  let frame: CGRect
}

/// Answers one query at a time budget. A read that outlives its budget is abandoned, never waited for.
final class WindowTextFinder {
  static let maxMatches = 20
  static let maxLineCharacters = 200
  static let maxReads = 2
  /// How long a call waits for a model that is still loading before it says so.
  static let warmingWaitMs = 500
  static let shared = WindowTextFinder(reader: VisionWindowText())

  private enum Warmth { case loading, ready, failed }

  private let reader: WindowTextReading
  private let state = NSCondition()
  private var warmth: [String: Warmth] = [:]
  private var known: [WindowTextPlan.Level: [String]]?
  private var asksKnown = false
  private let slots = DispatchSemaphore(value: WindowTextFinder.maxReads)
  /// One model at a time for each level, however many languages are asked for.
  private let loading: [WindowTextPlan.Level: DispatchQueue] = [
    .fast: DispatchQueue(
      label: "si.goat.goat2.computer-use.window-text.fast", qos: .userInitiated),
    .accurate: DispatchQueue(
      label: "si.goat.goat2.computer-use.window-text.accurate", qos: .userInitiated),
  ]
  private let work = DispatchQueue(
    label: "si.goat.goat2.computer-use.window-text", qos: .userInitiated, attributes: .concurrent)

  init(reader: WindowTextReading) { self.reader = reader }

  private final class Box: @unchecked Sendable {
    private let lock = NSLock()
    private var stored: Result<[String: Any], Error>?
    func put(_ value: Result<[String: Any], Error>) { lock.withLock { stored = value } }
    func take() -> Result<[String: Any], Error>? { lock.withLock { stored } }
  }

  /// capture takes the window's picture with every privacy check and gets the time left to do it in.
  func find(
    _ query: WindowTextQuery, capture: @escaping (TimeInterval) throws -> WindowTextCapture
  ) throws -> [String: Any] {
    let started = DispatchTime.now()
    let deadline = started + .milliseconds(query.budgetMs)
    let warmBy = min(deadline, started + .milliseconds(Self.warmingWaitMs))
    guard let known = try knownLanguages(by: warmBy) else {
      let level = query.accuracy.flatMap(WindowTextPlan.Level.init) ?? .fast
      return Self.answer(
        WindowTextPlan(level: level, languages: []), started,
        ["matches": [Any](), "total": 0, "timedOut": true, "warming": true])
    }
    let plan = try WindowTextPlan.make(
      query: query.text, accuracy: query.accuracy, languages: query.languages,
      known: { known[$0] ?? [] })
    guard let matcher = WindowTextMatcher(query: query.text, caseSensitive: query.caseSensitive) else {
      throw WindowTextError(code: "bad_request", message: "query cannot be searched for.")
    }
    func late(warming: Bool) -> [String: Any] {
      Self.answer(plan, started, ["matches": [Any](), "total": 0, "timedOut": true, "warming": warming])
    }
    guard try isWarm(plan, by: warmBy) else { return late(warming: true) }
    guard slots.wait(timeout: deadline) == .success else { return late(warming: false) }
    let box = Box()
    let done = DispatchSemaphore(value: 0)
    let cancel = WindowTextCancel()
    let reader = reader
    let slots = slots
    work.async {
      defer {
        slots.signal()
        done.signal()
      }
      box.put(
        Result {
          let now = DispatchTime.now()
          guard now < deadline else { throw CancellationError() }
          let left = Double(deadline.uptimeNanoseconds - now.uptimeNanoseconds) / 1e9
          let taken = try capture(left)
          if cancel.isCancelled { throw CancellationError() }
          let (matches, total) = try Self.matches(
            in: taken, query: query, matcher: matcher, plan: plan, reader: reader, cancel: cancel)
          return Self.answer(
            plan, started,
            [
              "matches": matches.map(Self.dictionary), "total": total, "timedOut": false,
              "warming": false,
              // Not rounded: the driver compares a click's basis with the live window.
              "windowBounds": [
                "x": Double(taken.frame.minX), "y": Double(taken.frame.minY),
                "width": Double(taken.frame.width), "height": Double(taken.frame.height),
              ],
            ])
        })
    }
    guard done.wait(timeout: deadline) == .success, let result = box.take() else {
      cancel.cancel()
      return late(warming: false)
    }
    do {
      return try result.get()
    } catch is CancellationError {
      return late(warming: false)
    }
  }

  static func matches(
    in taken: WindowTextCapture, query: WindowTextQuery, matcher: WindowTextMatcher,
    plan: WindowTextPlan, reader: WindowTextReading, cancel: WindowTextCancel
  ) throws -> ([WindowTextMatch], Int) {
    let size = taken.frame.size
    if let basis = query.maskedSize, !query.masks.isEmpty,
      abs(basis.width - size.width) > 1 || abs(basis.height - size.height) > 1
    {
      throw WindowTextError(code: "windowMoved", message: "The window changed size since it was read.")
    }
    guard let image = WindowTextPicture.prepared(taken.image, window: size, masks: query.masks) else {
      throw WindowTextError(code: "captureFailed", message: "The picture could not be prepared.")
    }
    let lines: [RecognizedLine]
    do {
      lines = try reader.read(image, plan: plan, cancel: cancel)
    } catch {
      if cancel.isCancelled { throw CancellationError() }
      throw WindowTextError(code: "recognitionFailed", message: "The text could not be read.")
    }
    var found: [WindowTextMatch] = []
    for line in lines {
      for range in matcher.ranges(in: line.text) {
        let exact = WindowTextMatcher.isWhole(range, of: line.text)
        let part = line.box(range)
        let bounds = WindowTextPicture.bounds(part ?? line.bounds, window: size)
        guard !bounds.isNull, bounds.width > 0, bounds.height > 0 else { continue }
        found.append(
          WindowTextMatch(
            text: String(line.text[range]), line: String(line.text.prefix(maxLineCharacters)),
            confidence: line.confidence, exact: exact, approximate: part == nil && !exact,
            bounds: bounds))
      }
    }
    found.sort { ($0.bounds.minY, $0.bounds.minX) < ($1.bounds.minY, $1.bounds.minX) }
    return (Array(found.prefix(maxMatches)), found.count)
  }

  /// The languages each level reads, asked for once. Vision is only ever called off this thread, so a
  /// call that hangs in it costs this request its time and no more. Nil while it is still asking.
  private func knownLanguages(by limit: DispatchTime) throws -> [WindowTextPlan.Level: [String]]? {
    state.lock()
    defer { state.unlock() }
    if known == nil && !asksKnown {
      asksKnown = true
      work.async { [reader, weak self] in
        let answer: [WindowTextPlan.Level: [String]] = [
          .fast: reader.languages(.fast), .accurate: reader.languages(.accurate),
        ]
        guard let self else { return }
        self.state.lock()
        if answer.values.contains(where: { !$0.isEmpty }) { self.known = answer }
        self.asksKnown = false
        self.state.broadcast()
        self.state.unlock()
      }
    }
    while known == nil && asksKnown && wait(until: limit) {}
    if known == nil && !asksKnown {
      // Answered with nothing. The next call asks again.
      throw WindowTextError(code: "recognitionFailed", message: "Text recognition has no languages.")
    }
    return known
  }

  /// Waits for a change of state, which the caller has locked. False once the limit is past.
  private func wait(until limit: DispatchTime) -> Bool {
    let now = DispatchTime.now()
    guard now < limit else { return false }
    let left = Double(limit.uptimeNanoseconds - now.uptimeNanoseconds) / 1e9
    _ = state.wait(until: Date(timeIntervalSinceNow: left))
    return true
  }

  /// Starts the level's first request on a drawn picture and says whether it finished in time.
  private func isWarm(_ plan: WindowTextPlan, by limit: DispatchTime) throws -> Bool {
    let key = ([plan.level.rawValue] + plan.languages).joined(separator: "|")
    state.lock()
    defer { state.unlock() }
    if warmth[key] == nil {
      warmth[key] = .loading
      loading[plan.level]?.async { [reader, weak self] in
        let ok = WindowTextPicture.warmUp().flatMap {
          try? reader.read($0, plan: plan, cancel: WindowTextCancel())
        } != nil
        guard let self else { return }
        self.state.lock()
        self.warmth[key] = ok ? .ready : .failed
        self.state.broadcast()
        self.state.unlock()
      }
    }
    while warmth[key] == .loading {
      guard wait(until: limit) else { return false }
    }
    if warmth[key] == .ready { return true }
    // The next call tries again.
    warmth[key] = nil
    throw WindowTextError(code: "recognitionFailed", message: "Text recognition could not start.")
  }

  private static func answer(
    _ plan: WindowTextPlan, _ started: DispatchTime, _ fields: [String: Any]
  ) -> [String: Any] {
    let elapsed = (DispatchTime.now().uptimeNanoseconds - started.uptimeNanoseconds) / 1_000_000
    return fields.merging([
      "accuracy": plan.level.rawValue, "languages": plan.languages, "elapsedMs": Int(elapsed),
    ]) { mine, _ in mine }
  }

  private static func tenth(_ value: CGFloat) -> Double { (Double(value) * 10).rounded() / 10 }

  private static func dictionary(_ rect: CGRect) -> [String: Any] {
    [
      "x": tenth(rect.minX), "y": tenth(rect.minY), "width": tenth(rect.width),
      "height": tenth(rect.height),
    ]
  }

  private static func dictionary(_ match: WindowTextMatch) -> [String: Any] {
    [
      "text": match.text, "line": match.line, "confidence": (match.confidence * 100).rounded() / 100,
      "exact": match.exact, "approximate": match.approximate, "bounds": dictionary(match.bounds),
    ]
  }
}
