import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

/// Build 28: a zoomed image of a review comment moves as far as its edges, and at normal size the drag belongs to the pages.
@MainActor
final class Build28ReviewImagePanTests: XCTestCase {
    private let page = CGSize(width: 400, height: 800)
    /// 384 by 192 on the page.
    private var fitted: CGSize { ReviewCommentImageZoom.fittedSize(image: CGSize(width: 1_000, height: 500), page: page) }

    func testTheImageLiesInsideTheMarginsOfItsPage() {
        XCTAssertEqual(fitted, CGSize(width: 384, height: 192))
        XCTAssertEqual(ReviewCommentImageZoom.fittedSize(image: CGSize(width: 500, height: 1_000), page: page), CGSize(width: 384, height: 768))
    }

    func testAZoomedImageStopsAtItsEdges() {
        var gesture = ViewerGestureState()
        gesture.setZoom(2.5)
        gesture.updatePan(CGSize(width: 1_000, height: 1_000), viewportSize: page, fittedSize: fitted)
        XCTAssertEqual(gesture.panOffset, CGSize(width: 280, height: 0), "480 points of height fit the page, so it does not move up or down")
        gesture.endPan()
        gesture.updatePan(CGSize(width: -100, height: 0), viewportSize: page, fittedSize: fitted)
        XCTAssertEqual(gesture.panOffset.width, 180, "the second drag goes on where the first ended")
        gesture.updatePan(CGSize(width: -5_000, height: 0), viewportSize: page, fittedSize: fitted)
        XCTAssertEqual(gesture.panOffset.width, -280)
    }

    func testPinchingOutKeepsTheEdgesInPlace() {
        var gesture = ViewerGestureState()
        gesture.setZoom(4)
        gesture.updatePan(CGSize(width: 5_000, height: 0), viewportSize: page, fittedSize: fitted)
        XCTAssertEqual(gesture.panOffset.width, 568)
        gesture.endPan()
        gesture.updatePinch(0.5, viewportSize: page, fittedSize: fitted)
        XCTAssertEqual(gesture.panOffset.width, 184)
        ReviewCommentImageZoom.endPinch(&gesture)
        XCTAssertEqual(gesture.zoomScale, 2)
        XCTAssertEqual(gesture.panOffset.width, 184)
    }

    func testADragThatOutlivesAPinchDoesNotJump() {
        var gesture = ViewerGestureState()
        gesture.setZoom(2)
        gesture.updatePan(CGSize(width: 50, height: 0), viewportSize: page, fittedSize: fitted)
        gesture.updatePinch(1.5, viewportSize: page, fittedSize: fitted)
        ReviewCommentImageZoom.endPinch(&gesture)
        gesture.updatePan(CGSize(width: 60, height: 0), viewportSize: page, fittedSize: fitted)
        XCTAssertEqual(gesture.panOffset.width, 60, "the finger moved 60 points in all")
    }

    func testTurningThePhoneBringsTheImageBackInside() {
        let screenshot = CGSize(width: 1_170, height: 2_532), portrait = CGSize(width: 393, height: 852)
        var gesture = ViewerGestureState()
        gesture.setZoom(2.5)
        gesture.updatePan(
            CGSize(width: 5_000, height: 5_000), viewportSize: portrait,
            fittedSize: ReviewCommentImageZoom.fittedSize(image: screenshot, page: portrait)
        )
        gesture.endPan()
        XCTAssertGreaterThan(gesture.panOffset.width, 200)
        ReviewCommentImageZoom.keepEdges(&gesture, image: screenshot, page: CGSize(width: 852, height: 393))
        XCTAssertEqual(gesture.zoomScale, 2.5)
        XCTAssertEqual(gesture.panOffset.width, 0, "454 points of width fit the page")
        XCTAssertEqual(gesture.panOffset.height, 294.75, accuracy: 0.01)
        XCTAssertEqual(gesture.basePan, gesture.panOffset)
    }

    func testAtNormalSizeTheDragIsOffAndNothingMoves() {
        var gesture = ViewerGestureState()
        XCTAssertEqual(MediaViewerPan.imagePanMask(isZoomed: gesture.isZoomed), .subviews)
        gesture.updatePan(CGSize(width: -200, height: 0), viewportSize: page, fittedSize: fitted)
        XCTAssertEqual(gesture.panOffset, .zero)
        XCTAssertFalse(gesture.isPanning)
        gesture.setZoom(2.5)
        XCTAssertEqual(MediaViewerPan.imagePanMask(isZoomed: gesture.isZoomed), .all)
    }

    func testABarelyLargerImageGoesBackToNormalSizeAndLetsThePagesTurn() {
        var gesture = ViewerGestureState()
        gesture.updatePinch(1.04, viewportSize: page, fittedSize: fitted)
        XCTAssertTrue(gesture.isZoomed)
        ReviewCommentImageZoom.endPinch(&gesture)
        XCTAssertFalse(gesture.isZoomed)
        XCTAssertEqual(gesture.zoomScale, 1)
    }

    func testThePreviewUsesTheSharedMaskAndHoldsItsPages() throws {
        let file = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/DevTools/Diff/ThreadReviewCommentImagePreview.swift")
        let text = try String(contentsOf: file, encoding: .utf8)
        XCTAssertTrue(text.contains("including: MediaViewerPan.imagePanMask(isZoomed: gesture.isZoomed)"))
        XCTAssertTrue(text.contains(".scrollDisabled(isZoomed)"))
        XCTAssertTrue(text.contains(".mediaDismissPan(isEnabled: !isZoomed)"))
    }
}
