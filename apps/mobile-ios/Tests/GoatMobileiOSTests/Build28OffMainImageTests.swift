import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(AppKit) && !canImport(UIKit)
import AppKit
#endif

/// Pictures in the bot composer, the file previews and the avatar settings are decoded once, off the main thread, at the size
/// they are shown in.
@MainActor
final class Build28OffMainImageTests: XCTestCase {
    private func png(_ width: Int, _ height: Int) throws -> Data {
        let context = try XCTUnwrap(CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0, space: CGColorSpaceCreateDeviceRGB(),
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ))
        context.setFillColor(CGColor(red: 1, green: 0, blue: 0, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        let image = try XCTUnwrap(context.makeImage()), data = NSMutableData()
        let destination = try XCTUnwrap(CGImageDestinationCreateWithData(data, "public.png" as CFString, 1, nil))
        CGImageDestinationAddImage(destination, image, nil)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        return data as Data
    }

    private final class Reads: @unchecked Sendable {
        private let lock = NSLock()
        private var count = 0, onMain = false
        var total: Int { lock.withLock { count } }
        var touchedMain: Bool { lock.withLock { onMain } }
        func note() {
            let main = Thread.isMainThread
            lock.withLock { count += 1; onMain = onMain || main }
        }
    }

    func testAPictureIsDecodedForItsPlaceAndNeverLarger() throws {
        let wide = try png(800, 400), tall = try png(200, 1_000)
        XCTAssertNil(GoatPictureSize.full.longerSide(of: wide), "People zoom there")
        XCTAssertEqual(GoatPictureSize.filling(side: 200).longerSide(of: wide), 400, "The shorter side fills the tile")
        XCTAssertEqual(GoatPictureSize.fitting(width: 400).longerSide(of: wide), 400)
        XCTAssertEqual(GoatPictureSize.fitting(width: 100).longerSide(of: tall), 500, "A long screenshot keeps the width of its column")
        XCTAssertEqual(GoatPictureSize.filling(side: 4_000).longerSide(of: wide), 800)
        XCTAssertNil(GoatPictureSize.filling(side: 10).longerSide(of: Data("no picture".utf8)))
    }

    func testALocalPictureIsReadOffTheMainThreadAndKept() async throws {
        let data = try png(600, 300), reads = Reads(), uri = "file:///tmp/b28-\(UUID().uuidString).png"
        for _ in 0..<3 {
            let picture = await GoatBotLocalImage.load(uri, side: 144) { _ in reads.note(); return data }
            XCTAssertEqual(picture?.pixelSize, CGSize(width: 288, height: 144))
        }
        XCTAssertEqual(reads.total, 1)
        XCTAssertFalse(reads.touchedMain)
        let missing = await GoatBotLocalImage.load("file:///tmp/none-\(UUID().uuidString).png", side: 144)
        XCTAssertNil(missing)
    }

    #if canImport(AppKit) && !canImport(UIKit)
    func testFiftyBodyPassesReadTheFileOnce() async throws {
        let data = try png(300, 300), reads = Reads()
        let item = ComposerAttachmentItem(
            id: "a", fileName: "shot.png", mimeType: "image/png", sizeLabel: "1 KB", localURI: "file:///tmp/b28-\(UUID().uuidString).png"
        )
        var passes = 0
        func strip(_ pass: Int) -> AnyView {
            passes += 1
            return AnyView(GoatBotAttachmentStrip(
                attachments: [item], staticLayout: true, onRemove: { _ in _ = pass }, readFile: { _ in reads.note(); return data }
            ).environment(\.goatPalette, pass % 2 == 0 ? .light : .dark))
        }
        let host = NSHostingView(rootView: strip(0))
        host.frame = CGRect(x: 0, y: 0, width: 200, height: 100)
        let window = NSWindow(contentRect: CGRect(x: -2_000, y: -2_000, width: 200, height: 100), styleMask: [.borderless], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = host
        window.orderFront(nil)
        defer { window.orderOut(nil); window.contentView = nil; window.close() }
        await waitUntilPolled("The file is read") { host.layoutSubtreeIfNeeded(); return reads.total > 0 }
        for pass in 1...50 {
            host.rootView = strip(pass)
            host.layoutSubtreeIfNeeded()
            await Task.yield()
        }
        XCTAssertEqual(passes, 51)
        XCTAssertEqual(reads.total, 1)
        XCTAssertFalse(reads.touchedMain)
    }
    #endif
}
