import UIKit
import UniformTypeIdentifiers

func check(_ passed: @autoclosure () -> Bool, _ message: String) {
  guard passed() else {
    FileHandle.standardError.write(Data((message + "\n").utf8))
    exit(1)
  }
}

private extension GoatComposerEditorView {
  var editor: ComposerTextView { core.subviews.compactMap { $0 as? ComposerTextView }.first! }
  var text: String { editor.serializedText() }

  func chip(at location: Int) -> ComposerTextAttachment? {
    guard location < editor.textStorage.length else { return nil }
    return editor.textStorage.attribute(.attachment, at: location, effectiveRange: nil) as? ComposerTextAttachment
  }

  func apply(_ value: String, tokensJson: String, echo: Bool = false) {
    let payload: [String: Any] = [
      "value": value,
      "selection": NSNull(),
      "tokensJson": tokensJson,
      "mostRecentEventCount": onComposerChange.payloads.last?["eventCount"] as? Int ?? 0,
      "isNativeEcho": echo,
    ]
    let data = try! JSONSerialization.data(withJSONObject: payload)
    setControlledDocumentJson(String(decoding: data, as: UTF8.self))
  }

  /// A payload as JS renders it, with an explicit revision stamp and replacement revision.
  func apply(_ value: String, mostRecentEventCount: Int, replaceRevision: Int, replaceBase: String? = nil, echo: Bool = false) {
    var payload: [String: Any] = [
      "value": value,
      "selection": NSNull(),
      "tokensJson": "[]",
      "mostRecentEventCount": mostRecentEventCount,
      "isNativeEcho": echo,
      "replaceRevision": replaceRevision,
    ]
    if let replaceBase { payload["replaceBase"] = replaceBase }
    let data = try! JSONSerialization.data(withJSONObject: payload)
    setControlledDocumentJson(String(decoding: data, as: UTF8.self))
  }

  var latestEventCount: Int {
    let counts = (onComposerChange.payloads + onComposerSelectionChange.payloads).compactMap { $0["eventCount"] as? Int }
    return counts.max() ?? 0
  }
}

func mention(_ label: String, at start: Int, source: String = "@README.md") -> String {
  #"[{"type":"mention","source":"\#(source)","label":"\#(label)","start":\#(start),"end":\#(start + source.utf16.count)}]"#
}

func makeEditor(_ value: String, tokensJson: String = "[]") -> GoatComposerEditorView {
  let view = GoatComposerEditorView()
  view.frame = CGRect(x: 0, y: 0, width: 320, height: 200)
  view.apply(value, tokensJson: tokensJson)
  check(view.text == value, "Initial controlled value did not reach UIKit")
  return view
}

do {
  let view = makeEditor("hi @README.md @README.md", tokensJson: mention("README.md", at: 3))
  guard let original = view.chip(at: 3) else { fatalError("Harness could not render the chip") }
  view.editor.selectedRange = NSRange(location: 2, length: 0)
  view.editor.insertText("!")
  let draft = "hi! @README.md @README.md"
  view.apply(draft, tokensJson: mention("README.md", at: 4), echo: true)
  check(view.chip(at: 4) === original, "An offset-only echo replaced the attachment")
  check(view.editor.selectedRange == NSRange(location: 3, length: 0), "An echo moved the caret")
  view.apply(draft, tokensJson: mention("Readme", at: 4))
  check(view.chip(at: 4)?.label == "Readme", "A relabeled chip was not redrawn")
  view.apply(draft, tokensJson: mention("Readme", at: 15))
  check(view.chip(at: 4) == nil && view.chip(at: 15) != nil, "A moved chip stayed at the old offset")
  print("Chip echo, relabel and move passed")
}

do {
  let original = "@\u{00E9}"
  let normalized = "@e\u{0301}"
  let view = makeEditor(original, tokensJson: mention("e", at: 0, source: original))
  view.apply(normalized, tokensJson: mention("e", at: 0, source: normalized))
  check(view.text.utf16.elementsEqual(normalized.utf16), "A renormalized chip kept the old UTF-16")
  print("Exact UTF-16 source passed")
}

do {
  let view = makeEditor("")
  view.setPlaceholder("Ask anything")
  check(view.editor.accessibilityLabel == "Ask anything", "VoiceOver cannot name the message field")
  print("Message field accessibility label passed")
}

do {
  let original = "hi @README.md ok"
  let chips = mention("Readme", at: 3)
  let view = makeEditor(original, tokensJson: chips)
  view.editor.selectedRange = NSRange(location: 3, length: 2)
  view.editor.cut(nil)
  check(view.text == "hi ok", "Cut did not remove the selection")
  check(view.editor.selectedRange == NSRange(location: 3, length: 0), "Cut did not collapse the selection")
  check(view.onComposerChange.payloads.last?["value"] as? String == "hi ok", "Cut did not emit an edit")
  view.apply("hi ok", tokensJson: "[]", echo: true)

  view.editor.undoManager?.undo()
  check(view.text == original, "Undo did not restore cut text and chip")
  let restored = view.chip(at: 3)
  let selection = view.editor.selectedRange
  check(restored?.label == "Readme", "Undo discarded chip metadata")
  check(view.onComposerChange.payloads.last?["value"] as? String == original, "Undo did not emit an edit")
  view.apply(original, tokensJson: chips, echo: true)
  check(view.chip(at: 3) === restored, "The Undo echo replaced the restored chip")
  check(view.editor.selectedRange == selection, "The Undo echo moved the selection")

  view.editor.undoManager?.redo()
  check(view.text == "hi ok", "Redo did not cut again")
  check(view.onComposerChange.payloads.last?["value"] as? String == "hi ok", "Redo did not emit an edit")
  print("Cut, Undo and Redo with controlled echoes passed")
}

do {
  let source = "@README.md"
  let view = makeEditor("hi " + source, tokensJson: mention("Readme", at: 3))
  view.editor.selectedRange = NSRange(location: 3, length: 1)
  view.editor.cut(nil)
  check(view.onComposerChange.payloads.last?["trailingInlineSource"] as? String == nil, "Cut still advertised the removed chip")
  view.apply("hi ", tokensJson: "[]", echo: true)
  view.editor.undoManager?.undo()
  check(view.onComposerChange.payloads.last?["trailingInlineSource"] as? String == source, "Undo did not report the restored trailing attachment")
  let restored = view.chip(at: 3)
  view.apply("hi " + source, tokensJson: mention("Readme", at: 3), echo: true)
  check(view.chip(at: 3) === restored, "Echo rebuilt the trailing attachment")
  view.editor.undoManager?.redo()
  check(view.text == "hi ", "Redo did not remove the trailing attachment again")
  let redo = view.onComposerChange.payloads.last
  view.editor.insertText(source)
  let typed = view.onComposerChange.payloads.last
  check(view.text == "hi " + source && view.chip(at: 3) == nil, "Raw input after Redo is not plain text")
  check(typed?["trailingInlineSource"] is NSNull, "Raw input after Redo must explicitly report no trailing chip")
  check(redo?["trailingInlineSource"] is NSNull, "Redo must explicitly report no trailing chip")
  check((typed?["eventCount"] as? Int ?? 0) > (redo?["eventCount"] as? Int ?? 0), "Raw input must have a newer revision than Redo")
  print("Trailing attachment Undo and batched Redo with raw input passed")
}

do {
  let pasteboard = UIPasteboard.withUniqueName()
  defer { UIPasteboard.remove(withName: pasteboard.name) }
  let editor = ComposerTextView()
  editor.textPasteThresholdBytes = 32 * 1024
  let halfA = String(repeating: "A", count: 20_000)
  let halfB = String(repeating: "B", count: 20_000)
  var intercepted: String?
  editor.onPasteText = { text, _ in intercepted = text }

  pasteboard.strings = [halfA]
  check(!editor.interceptTextPaste(from: pasteboard), "A single short item should paste inline")
  pasteboard.strings = [halfA, halfB]
  check(editor.interceptTextPaste(from: pasteboard), "Combined items over the threshold must fold")
  check(intercepted == halfA + halfB, "The attachment lost text or changed pasteboard order")

  editor.textPasteThresholdBytes = 5 * 1024
  editor.textPasteThresholdLines = 25
  intercepted = nil
  let lines24 = (1...24).map { "l\($0)" }.joined(separator: "\n") + "\n"
  pasteboard.strings = [lines24]
  check(!editor.interceptTextPaste(from: pasteboard), "24 lines with trailing newline under 5 KiB must stay inline")
  let lines25 = (1...25).map { "l\($0)" }.joined(separator: "\n")
  pasteboard.strings = [lines25]
  check(editor.interceptTextPaste(from: pasteboard), "25 lines under 5 KiB must fold via line threshold")
  check(intercepted == lines25, "Line-threshold interception lost text")
  print("Multi-item and line-threshold text paste passed")
}

// Two frames: compare original data so a still image cannot satisfy this check.
do {
  // A Japanese, Chinese or predictive keyboard is still composing when Send clears the box.
  let view = makeEditor("")
  view.editor.insertText("送信")
  view.editor.setMarkedText("し", selectedRange: NSRange(location: 1, length: 0))
  check(view.editor.markedTextRange != nil, "Harness could not start an IME composition")
  view.apply("", tokensJson: "[]")
  check(view.text == "", "A controlled clear during an IME composition left the sent text in the box: \(view.text)")
  check(view.editor.markedTextRange == nil, "The cleared box kept the IME composition")
  check(view.editor.selectedRange == NSRange(location: 0, length: 0), "The cleared box kept a stale caret")
  print("Controlled clear during an IME composition passed")
}

do {
  // Send clears the box while a caret or Korean keyboard event is still on its way to JS: the clear
  // is stamped behind the native revision, and a replacement must still win.
  let view = makeEditor("")
  view.editor.insertText("됐다 너한태 내가 뭘바라겠냐")
  let acknowledged = view.latestEventCount
  view.editor.selectedRange = NSRange(location: 3, length: 0)
  view.editor.delegate?.textViewDidChangeSelection?(view.editor)
  check(view.latestEventCount > acknowledged, "Harness could not emit an unrendered native event")
  view.apply("", mostRecentEventCount: acknowledged, replaceRevision: 1)
  check(view.text == "", "A Send clear behind an unrendered native event left the sent text in the box: \(view.text)")
  check(view.editor.selectedRange == NSRange(location: 0, length: 0), "The cleared box kept a stale caret")
  // Later renders of the same replacement stay behind the revision and change nothing.
  view.apply("됐다 너한태 내가 뭘바라겠냐", mostRecentEventCount: acknowledged, replaceRevision: 1)
  check(view.text == "", "A stale render of the sent text came back after the clear")
  // Events after the clear carry the applied replacement, so JS can drop the ones raised before it.
  view.editor.insertText("네")
  check(view.onComposerChange.payloads.last?["replaceRevision"] as? Int == 1, "Events after a replacement do not report it")
  print("Controlled clear behind an unrendered native event passed")
}

do {
  // The same race while the keyboard is still composing the last syllable.
  let view = makeEditor("")
  view.editor.insertText("뭘바라겠")
  let acknowledged = view.latestEventCount
  view.editor.setMarkedText("냐", selectedRange: NSRange(location: 1, length: 0))
  check(view.editor.markedTextRange != nil, "Harness could not start a Korean composition")
  check(view.latestEventCount > acknowledged, "The composition did not emit a native event")
  view.apply("", mostRecentEventCount: acknowledged, replaceRevision: 3)
  check(view.text == "", "A Send clear behind a composing syllable left text in the box: \(view.text)")
  check(view.editor.markedTextRange == nil, "The cleared box kept the composition")
  print("Controlled clear behind a composing syllable passed")
}

do {
  // A word typed after Send, before the clear reached native: JS never saw it, so the clear keeps it.
  let view = makeEditor("")
  view.editor.insertText("보냈다")
  let acknowledged = view.latestEventCount
  view.editor.selectedRange = NSRange(location: view.editor.textStorage.length, length: 0)
  view.editor.insertText(" 다음")
  view.apply("", mostRecentEventCount: acknowledged, replaceRevision: 1, replaceBase: "보냈다")
  check(view.text == " 다음", "A word typed after Send was lost or kept the sent text: \(view.text)")
  check(view.editor.selectedRange == NSRange(location: 3, length: 0), "The kept word lost the caret at its end")
  let reported = view.onComposerChange.payloads.last
  check(reported?["value"] as? String == " 다음", "The kept word was not reported to JS")
  check(reported?["replaceRevision"] as? Int == 1, "The kept word was reported before the replacement")
  // Text that no longer starts with what JS sent is not an append: the clear wins.
  let edited = makeEditor("")
  edited.editor.insertText("보냈다")
  let seen = edited.latestEventCount
  edited.editor.selectedRange = NSRange(location: 0, length: 0)
  edited.editor.insertText("X")
  edited.apply("", mostRecentEventCount: seen, replaceRevision: 1, replaceBase: "보냈다")
  check(edited.text == "", "A clear over a mid-text edit kept the sent text: \(edited.text)")
  print("Typing after Send kept over the clear passed")
}

do {
  // A chip redraw on the text being composed still waits for the composition to finish.
  let view = makeEditor("hi @README.md ", tokensJson: mention("README.md", at: 3))
  view.editor.selectedRange = NSRange(location: view.editor.textStorage.length, length: 0)
  view.editor.setMarkedText("か", selectedRange: NSRange(location: 1, length: 0))
  check(view.editor.markedTextRange != nil, "Harness could not start an IME composition after a chip")
  let composing = view.text
  view.apply(composing, tokensJson: mention("Readme", at: 3))
  check(view.editor.markedTextRange != nil, "A same-text chip redraw tore down the IME composition")
  check(view.text == composing, "A same-text chip redraw changed the composing text")
  print("Same-text redraw during an IME composition deferred")
}

// The user's report: Hangul fills the line to the right border and the caret sits on the edge.
do {
  let line = "가나다라마바사아자차카타파하"
  let view = makeEditor(line)
  view.frame = CGRect(x: 0, y: 0, width: 1000, height: 200)
  view.layoutIfNeeded()
  view.editor.selectedRange = NSRange(location: (line as NSString).length, length: 0)
  guard let wideEnd = view.editor.selectedTextRange?.end else { fatalError("Harness has no caret") }
  let lineWidth = view.editor.caretRect(for: wideEnd).minX - view.editor.textContainerInset.left
  // Narrow the editor to the first width that still holds the whole line, so the line ends on
  // the border, as in the report.
  var width = floor(lineWidth)
  var caret = CGRect.zero
  repeat {
    width += 0.25
    view.frame = CGRect(x: 0, y: 0, width: width, height: 200)
    view.layoutIfNeeded()
    view.editor.selectedRange = NSRange(location: (line as NSString).length, length: 0)
    guard let end = view.editor.selectedTextRange?.end else { fatalError("Harness has no caret") }
    caret = view.editor.caretRect(for: end)
  } while caret.minY > 10 && width < lineWidth + 20
  check(caret.minY <= 10, "Harness could not fit the Hangul line on one line")
  check(
    caret.maxX <= view.editor.bounds.width && caret.minX >= 0,
    "The caret after a full Hangul line is drawn past the editor edge: \(caret) in \(view.editor.bounds)"
  )
  print("Caret after a full Hangul line stays inside the editor passed")
}

// Japanese and Chinese keyboards keep the syllable marked while it wraps; the box must grow then.
do {
  let view = makeEditor("")
  view.frame = CGRect(x: 0, y: 0, width: 160, height: 200)
  view.setLineHeight(20)
  view.layoutIfNeeded()
  var composing = ""
  var grewWhileMarked = false
  for _ in 0..<40 {
    composing += "か"
    view.editor.setMarkedText(composing, selectedRange: NSRange(location: (composing as NSString).length, length: 0))
    check(view.editor.markedTextRange != nil, "Harness could not keep the composition marked")
    // JS echoes every change back; the echo must leave the composition alone.
    view.apply(view.text, tokensJson: "[]", echo: true)
    check(view.editor.markedTextRange != nil, "An echo during the composition committed it")
    check(view.text == composing, "An echo during the composition rewrote it: \(view.text)")
    if let height = view.onComposerContentSizeChange.payloads.last?["height"] as? CGFloat, height >= 39.5 {
      grewWhileMarked = true
      break
    }
  }
  check(grewWhileMarked, "A wrapping composition never reported the second line's height")
  check(view.onComposerChange.payloads.last?["value"] as? String == composing, "The wrapping composition was not sent to JS")
  print("Height grows during a wrapping IME composition passed")
}

// Hangul wraps by syllable while typing, as Android does: a long word does not jump whole.
do {
  let view = makeEditor("가 " + String(repeating: "나", count: 40))
  view.frame = CGRect(x: 0, y: 0, width: 200, height: 400)
  view.layoutIfNeeded()
  let layout = view.editor.layoutManager
  layout.ensureLayout(for: view.editor.textContainer)
  var firstLine = NSRange(location: 0, length: 0)
  _ = layout.lineFragmentRect(forGlyphAt: 0, effectiveRange: &firstLine)
  check(firstLine.length > 2, "The first Hangul line broke before the long word: \(firstLine)")
  print("Hangul wraps by syllable passed")
}

// JS (`compactEditorWrapWidth`) reads a single line wider than the compact editor less 4 pt per side
// as wrapped in the compact slot. A line that wrapped there must report more than that once the
// editor widens, or the composer collapses, wraps again and rises again in a loop.
do {
  let compactWidth: CGFloat = 192
  // A short line reports its own width; `usedRect(for:)` spans the whole text container.
  let short = makeEditor("a")
  short.frame = CGRect(x: 0, y: 0, width: compactWidth, height: 200)
  short.layoutIfNeeded()
  let shortWidth = short.onComposerContentSizeChange.payloads.last?["width"] as? CGFloat ?? 0
  check(shortWidth > 0 && shortWidth < 20, "A one-glyph line reported \(shortWidth) wide in a \(compactWidth) editor")
  let jsWrapWidth = compactWidth - 2 * 4
  for glyph in ["가", "a", "i", "W", "漢"] {
    let view = makeEditor("")
    view.frame = CGRect(x: 0, y: 0, width: compactWidth, height: 200)
    view.setLineHeight(22)
    view.layoutIfNeeded()
    var draft = ""
    var fittedWidth: CGFloat = 0
    while true {
      draft += glyph
      view.apply(draft, tokensJson: "[]")
      view.layoutIfNeeded()
      let size = view.onComposerContentSizeChange.payloads.last
      guard let height = size?["height"] as? CGFloat, height <= 22.5 else { break }
      fittedWidth = size?["width"] as? CGFloat ?? 0
      check(draft.count < 200, "Harness never wrapped \(glyph)")
    }
    check(
      fittedWidth <= compactWidth - 2 * ComposerTextView.caretGutter,
      "A line \(fittedWidth) wide fitted a \(compactWidth) editor past its caret gutters"
    )
    view.frame = CGRect(x: 0, y: 0, width: 372, height: 200)
    view.layoutIfNeeded()
    let wide = view.onComposerContentSizeChange.payloads.last
    check((wide?["height"] as? CGFloat ?? 0) <= 22.5, "The widened editor still wrapped \(glyph)")
    let wrappedWidth = wide?["width"] as? CGFloat ?? 0
    check(
      wrappedWidth > jsWrapWidth,
      "A line that wrapped at \(compactWidth) reported \(wrappedWidth) wide, within JS's wrap width \(jsWrapWidth)"
    )
  }
  print("A wrapped line reports wider than the JS compact wrap width passed")
}

private let gifBytes = Data(base64Encoded: "R0lGODlhAQABAIEAAP8AAAAAAAAAAAAAACH/C05FVFNDQVBFMi4wAwEAAAAh+QQACgAAACwAAAAAAQABAAAIBAABBAQAIfkEAAoAAAAsAAAAAAEAAQCBAP8AAAAAAAAAAAAACAQAAQQEADs=")!
private let gifProvider = NSItemProvider()
gifProvider.registerDataRepresentation(forTypeIdentifier: UTType.gif.identifier, visibility: .all) { completion in
  completion(gifBytes, nil)
  return nil
}

private let stillImage = UIGraphicsImageRenderer(size: CGSize(width: 8, height: 8)).image { context in
  UIColor.red.setFill()
  context.fill(CGRect(x: 0, y: 0, width: 8, height: 8))
}

// Bounded NSCache (4 MiB) + off-main-thread file icon decode + memory warning eviction.
do {
  let iconUrl = FileManager.default.temporaryDirectory.appendingPathComponent("composer-icon-\(UUID().uuidString).png")
  try! stillImage.pngData()!.write(to: iconUrl)
  defer { try? FileManager.default.removeItem(at: iconUrl) }
  let iconUri = iconUrl.absoluteString
  let tokenJson = #"[{"type":"mention","source":"@icon","label":"icon","iconUri":"\#(iconUri)","start":0,"end":5}]"#
  let view = makeEditor("@icon", tokensJson: tokenJson)
  check(view.core.iconCacheCostLimitForTesting == 4 * 1024 * 1024, "icon cache cost limit must be 4 MiB")
  // File icon decode runs asynchronously on utility queue, not synchronously on main thread.
  check(view.core.cachedIconImageForTesting(iconUri) == nil, "file icon should decode asynchronously off main thread")
  let deadline = Date().addingTimeInterval(5.0)
  while view.core.cachedIconImageForTesting(iconUri) == nil && Date() < deadline {
    RunLoop.main.run(until: Date().addingTimeInterval(0.01))
  }
  check(view.core.cachedIconImageForTesting(iconUri) != nil, "async file icon decode populated NSCache")
  NotificationCenter.default.post(name: UIApplication.didReceiveMemoryWarningNotification, object: nil)
  check(view.core.cachedIconImageForTesting(iconUri) == nil, "memory warning evicted chip icon cache")
  print("Bounded async chip icon cache and memory warning eviction passed")
}

private let pasteEditor = ComposerTextView()
pasteEditor.onPasteImages = { uris in
  let urls = uris.compactMap(URL.init(string:))
  let contents = urls.compactMap { try? Data(contentsOf: $0) }
  urls.forEach { try? FileManager.default.removeItem(at: $0) }
  check(urls.map(\.pathExtension) == ["gif", "png"], "Mixed image paste changed formats or order: \(uris)")
  check(contents.first == gifBytes, "A pasted GIF lost its original bytes")
  check(contents.count == 2 && contents[1] == stillImage.pngData(), "The still image did not attach as PNG")
  print("Mixed GIF and PNG paste passed")
  exit(0)
}
pasteEditor.loadImages(from: [gifProvider, NSItemProvider(object: stillImage)])
dispatchMain()
