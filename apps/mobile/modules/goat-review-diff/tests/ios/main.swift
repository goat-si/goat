import UIKit

func check(_ passed: Bool, _ message: String = "Failed layout check") {
  if !passed {
    FileHandle.standardError.write(Data((message + "\n").utf8))
    exit(1)
  }
}

let font = UIFont.monospacedSystemFont(ofSize: 14, weight: .regular)
let characterWidth = ("M" as NSString).size(withAttributes: [.font: font]).width
let fixtures = ["漢字表示", "e\u{301}", "👨‍👩‍👧‍👦", "مرحبا بالعالم ", "\tvalue "]
var cases = 0
for fixture in fixtures {
  let text = String(repeating: fixture, count: 40)
  var previousHeight = CGFloat.greatestFiniteMagnitude
  for width: CGFloat in [180, 280, 420] {
    let layout = ReviewDiffCodeLayout(text: text, font: font, width: width, characterWidth: characterWidth)
    let height = layout.firstLineHeight + layout.extraHeight
    check(height <= previousHeight, "Wider text must not require more height")
    previousHeight = height
    let fullRange = NSRange(location: 0, length: text.utf16.count)
    let attributed = NSAttributedString(string: text, attributes: [.foregroundColor: UIColor.black])
    layout.decorate(text: attributed, highlights: [], color: .clear, version: 0)
    let format = UIGraphicsImageRendererFormat()
    format.scale = 1
    format.opaque = false
    format.preferredRange = .standard
    let size = CGSize(width: width + 40, height: ceil(height))
    let image = UIGraphicsImageRenderer(size: size, format: format).image { _ in
      layout.draw(at: .zero, clip: CGRect(origin: .zero, size: size))
    }
    let bitmap = image.cgImage!
    let data = bitmap.dataProvider!.data!
    let bytes = CFDataGetBytePtr(data)!
    // Render without a viewport clip so an overflowing glyph cannot hide behind clipping.
    for y in 0..<bitmap.height {
      for x in Int(width) + 1..<bitmap.width {
        check(bytes[y * bitmap.bytesPerRow + x * 4 + 3] == 0, "Ink outside viewport: \(fixture) x=\(x) y=\(y) bpp=\(bitmap.bitsPerPixel) alpha=\(bitmap.alphaInfo.rawValue)")
      }
    }
    layout.decorate(text: attributed, highlights: [fullRange], color: .green, version: 1)
    check(layout.firstLineHeight + layout.extraHeight == height)
    cases += 1
  }
}
for text in ["\t\t\"extends\": \"@riptech/tsconfig/tsconfig.test.json\",", "漢字\tvalue", "مرحبا\tvalue"] {
  let layout = ReviewDiffCodeLayout(
    text: text, font: font, width: ReviewDiffCodeLayout.unboundedWidth, characterWidth: characterWidth
  )
  check(layout.usesNativeLayout && layout.extraHeight == 0, "Unwrapped text must stay on one line: \(text)")
  check(layout.usedWidth > CGFloat(text.utf16.count - 1) * characterWidth, "Tabs must widen the row: \(text)")
  layout.decorate(text: NSAttributedString(string: text, attributes: [.foregroundColor: UIColor.black]), highlights: [], color: .clear, version: 0)
  let format = UIGraphicsImageRendererFormat()
  format.scale = 1
  format.opaque = false
  format.preferredRange = .standard
  let size = CGSize(width: layout.usedWidth + 40, height: ceil(layout.firstLineHeight))
  let image = UIGraphicsImageRenderer(size: size, format: format).image { _ in
    layout.draw(at: .zero, clip: CGRect(origin: .zero, size: size))
  }
  let bitmap = image.cgImage!
  let bytes = CFDataGetBytePtr(bitmap.dataProvider!.data!)!
  var inkMaxX = -1
  for y in 0..<bitmap.height {
    for x in 0..<bitmap.width where bytes[y * bitmap.bytesPerRow + x * 4 + 3] != 0 {
      inkMaxX = max(inkMaxX, x)
    }
  }
  check(inkMaxX <= Int(layout.usedWidth) + 1, "Ink beyond measured width: \(text) x=\(inkMaxX)")
  check(CGFloat(inkMaxX) >= layout.usedWidth - characterWidth * 2, "Row end was not drawn: \(text) x=\(inkMaxX)")
  cases += 1
}
let unwrappedAscii = ReviewDiffCodeLayout(
  text: "const value = 123;", font: font, width: ReviewDiffCodeLayout.unboundedWidth, characterWidth: characterWidth
)
check(Array(unwrappedAscii.starts) == [0] && unwrappedAscii.usedWidth == 18 * characterWidth)

let ascii = String(repeating: "const value = 123; ", count: 100)
let layout = ReviewDiffCodeLayout(text: ascii, font: font, width: 280, characterWidth: characterWidth)
let string = ascii as NSString
var reconstructed = ""
for (index, start) in layout.starts.enumerated() {
  let end = index + 1 < layout.starts.count ? layout.starts[index + 1] : string.length
  let segment = string.substring(with: NSRange(location: start, length: end - start))
  check((segment as NSString).size(withAttributes: [.font: font]).width <= 280)
  reconstructed += segment
}
check(reconstructed == ascii)

// A payload without weights (or with a weight the parser does not know) must match what JS sends:
// code and line numbers stay regular, so a missing field never turns the code body bold.
for style in [
  ReviewDiffNativeStyle.resolve(nil),
  ReviewDiffNativeStyle.resolve(try JSONDecoder().decode(ReviewDiffNativeStylePayload.self, from: Data("{}".utf8))),
  ReviewDiffNativeStyle.resolve(try JSONDecoder().decode(ReviewDiffNativeStylePayload.self, from: Data(
    "{\"codeFontWeight\":\"unknown\",\"lineNumberFontWeight\":\"unknown\"}".utf8
  ))),
] {
  check(style.codeFontWeight == .regular, "Code text must fall back to regular, got \(style.codeFontWeight.rawValue)")
  check(style.lineNumberFontWeight == .regular, "Line numbers must fall back to regular, got \(style.lineNumberFontWeight.rawValue)")
  check(style.hunkFontWeight == .medium, "Hunk headers must fall back to medium")
  check(style.fileHeaderFontWeight == .semibold, "File header paths must fall back to semibold")
  check(style.fileHeaderMetaFontWeight == .semibold, "File header counts must fall back to semibold")
  check(style.fileHeaderSubtextFontWeight == .medium, "File header subtext must fall back to medium")
  check(style.fileHeaderStatusFontWeight == .bold, "File header status must fall back to bold")
  check(style.emptyStateFontWeight == .medium, "Empty state must fall back to medium")
}

// Comment cards show the section title JS sends, like the JS comment card; English is only a fallback.
private func commentRow(_ fields: [String: Any]) throws -> ReviewDiffNativeRow {
  try JSONDecoder().decode(ReviewDiffNativeRow.self, from: JSONSerialization.data(
    withJSONObject: ["kind": "comment", "id": "c1"].merging(fields) { _, new in new }
  ))
}
for (fields, expected) in [
  (["commentSectionTitle": "작업 트리", "commentRangeLabel": "L3 to L5"], "작업 트리 · L3 to L5"),
  (["commentSectionTitle": "Working tree", "commentRangeLabel": ""], "Working tree"),
  (["commentSectionTitle": "  ", "commentRangeLabel": "+1"], "Comment on +1"),
  (["commentRangeLabel": "+1"], "Comment on +1"),
  ([:], "Comment on line"),
] as [([String: Any], String)] {
  let title = try commentRow(fields).commentTitle
  check(title == expected, "Comment title must be \(expected), got \(title)")
}

print("Passed \(cases) Unicode/width and unwrapped cases, color-update geometry, and ASCII coverage")
