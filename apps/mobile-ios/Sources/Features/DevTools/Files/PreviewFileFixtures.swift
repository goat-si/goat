import Foundation
import CoreGraphics
import CoreText

enum PreviewFileFixtures {
    static let html = """
    <!doctype html><html><head><meta name="viewport" content="width=device-width, initial-scale=1">
    <style>body{font:16px -apple-system;line-height:1.5;padding:24px}h1{font-size:26px}</style></head>
    <body><h1>Project notes</h1><p>This preview shows a local HTML document.</p></body></html>
    """

    static func pdfData() -> Data? {
        let data = NSMutableData()
        guard let consumer = CGDataConsumer(data: data),
              let context = CGContext(consumer: consumer, mediaBox: nil, nil) else { return nil }
        context.beginPDFPage(nil)
        context.textPosition = CGPoint(x: 72, y: 700)
        let font = CTFontCreateWithName("Helvetica" as CFString, 24, nil)
        let text = NSAttributedString(string: "Project notes", attributes: [NSAttributedString.Key(kCTFontAttributeName as String): font])
        CTLineDraw(CTLineCreateWithAttributedString(text), context)
        context.endPDFPage()
        context.closePDF()
        return data as Data
    }
}
