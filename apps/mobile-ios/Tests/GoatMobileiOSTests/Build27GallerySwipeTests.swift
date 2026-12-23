import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit) && !os(macOS)
import UIKit
#endif

/// Build 27: in every full-screen gallery a sideways swipe turns the page, a vertical one closes, and a zoomed image pans.
@MainActor
final class Build27GallerySwipeTests: XCTestCase {
    private let viewport = CGSize(width: 400, height: 800)

    func testOnlyAVerticalDragClosesAViewer() {
        func begins(_ x: CGFloat, _ y: CGFloat, isEnabled: Bool = true) -> Bool {
            MediaViewerPan.beginsDismissal(velocity: CGPoint(x: x, y: y), translation: .zero, isEnabled: isEnabled)
        }
        XCTAssertTrue(begins(0, 600))
        XCTAssertTrue(begins(200, -600))
        XCTAssertFalse(begins(-600, 0))
        XCTAssertFalse(begins(600, 200))
        XCTAssertFalse(begins(-300, 300), "an exact diagonal belongs to the pages")
        XCTAssertFalse(begins(0, 600, isEnabled: false), "zoomed, or a page that scrolls itself")
    }

    func testADragWithoutASpeedIsJudgedByItsDistance() {
        let sideways = CGPoint(x: -12, y: 3), down = CGPoint(x: 3, y: 12)
        XCTAssertFalse(MediaViewerPan.beginsDismissal(velocity: .zero, translation: sideways, isEnabled: true))
        XCTAssertTrue(MediaViewerPan.beginsDismissal(velocity: .zero, translation: down, isEnabled: true))
        XCTAssertFalse(MediaViewerPan.beginsDismissal(velocity: .zero, translation: .zero, isEnabled: true))
    }

    /// `.none` would turn off the pinch below the drag as well.
    func testTheImageDragIsOffAtNormalSizeAndThePinchStaysOn() {
        XCTAssertEqual(MediaViewerPan.imagePanMask(isZoomed: false), .subviews)
        XCTAssertEqual(MediaViewerPan.imagePanMask(isZoomed: true), .all)
    }

    func testAFlickClosesByWhereItWouldEnd() {
        XCTAssertEqual(MediaViewerPan.predictedEnd(translation: 40, velocity: 800), 240)
        var lightbox = ImageLightboxState(items: [LightboxMediaItem(id: "a", accessibilityDescription: "a")])
        XCTAssertTrue(lightbox.finishVerticalDrag(40, predictedEnd: 240))
        lightbox.updateVerticalDrag(40)
        XCTAssertFalse(lightbox.finishVerticalDrag(40, predictedEnd: 60))
        XCTAssertEqual(lightbox.dragDismissOffset, 0)
    }

    func testTheStudioViewerPansOnlyWhileZoomedAndClosesOnlyAtNormalSize() {
        var gesture = ViewerGestureState()
        gesture.updatePan(CGSize(width: 80, height: 10), viewportSize: viewport, fittedSize: nil)
        XCTAssertEqual(gesture.panOffset, .zero)
        XCTAssertFalse(gesture.isPanning)
        gesture.updateDismissDrag(100)
        XCTAssertGreaterThan(gesture.dragDismissOffset, 0)
        XCTAssertTrue(gesture.closes(translation: 130, predictedEnd: 130))
        XCTAssertFalse(gesture.closes(translation: 40, predictedEnd: 60))

        gesture.setZoom(2.5)
        gesture.updateDismissDrag(100)
        XCTAssertEqual(gesture.dragDismissOffset, 0)
        XCTAssertFalse(gesture.closes(translation: 400, predictedEnd: 400))
        gesture.updatePan(CGSize(width: 80, height: 10), viewportSize: viewport, fittedSize: nil)
        gesture.endPan()
        gesture.updatePan(CGSize(width: 20, height: 0), viewportSize: viewport, fittedSize: nil)
        XCTAssertEqual(gesture.panOffset, CGSize(width: 100, height: 10), "the second drag goes on where the first ended")
    }

    /// A plain drag on a paged view takes sideways swipes from the pages, whatever its handler does. This finds one in a
    /// gallery added later, as long as it is in the same file. A gallery that can zoom also has to hold its pages still then.
    func testNoPagedViewHasADragThatCompetesWithItsPages() throws {
        let sources = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources")
        let files = try XCTUnwrap(FileManager.default.enumerator(at: sources, includingPropertiesForKeys: nil))
        var paged: [String] = []
        for case let file as URL in files where file.pathExtension == "swift" {
            let text = try String(contentsOf: file, encoding: .utf8)
            guard text.contains(".tabViewStyle(.page") else { continue }
            paged.append(file.lastPathComponent)
            let drags = text.components(separatedBy: "DragGesture(").count - 1
            let masked = text.components(separatedBy: "including: MediaViewerPan.imagePanMask(").count - 1
            XCTAssertEqual(drags, masked, "\(file.lastPathComponent) has a drag that is on while its pages can turn")
            if text.contains("MagnifyGesture(") {
                XCTAssertTrue(text.contains(".scrollDisabled("), "\(file.lastPathComponent) turns pages while an image is zoomed")
            }
        }
        XCTAssertTrue(Set(paged).isSuperset(of: [
            "ThreadMediaViewer.swift", "ImageLightboxView.swift", "MediaStudioViewer.swift", "ThreadReviewCommentImagePreview.swift",
        ]), "\(paged)")
    }

    #if canImport(UIKit) && !os(macOS)
    private final class MovingPan: UIPanGestureRecognizer {
        var speed = CGPoint.zero
        override func velocity(in view: UIView?) -> CGPoint { speed }
    }

    func testTheRecognizerRefusesASidewaysSwipeBeforeItTakesTheTouch() {
        let coordinator = MediaDismissPanGesture.Coordinator(), pan = MovingPan()
        coordinator.isEnabled = true
        pan.speed = CGPoint(x: -900, y: 120)
        XCTAssertFalse(coordinator.gestureRecognizerShouldBegin(pan))
        pan.speed = CGPoint(x: 60, y: 900)
        XCTAssertTrue(coordinator.gestureRecognizerShouldBegin(pan))
        coordinator.isEnabled = false
        XCTAssertFalse(coordinator.gestureRecognizerShouldBegin(pan))
    }
    #endif
}
