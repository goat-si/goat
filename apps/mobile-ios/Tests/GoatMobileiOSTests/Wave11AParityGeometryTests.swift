import CoreGraphics
import XCTest
@testable import GoatMobileiOSCore

/// Parity with origin/goat2 e9ddb6dbec39471d57c63e11080bc458ea857f01.
/// Coordinates are containImageRect and mapLiveViewTouchToPoint.
/// Aspect-fit only.
final class Wave11AParityGeometryTests: XCTestCase {
    // MARK: - Shipped touch vectors

    func testShippedCenterTouchMapsToHalfTheViewport() {
        // BrowserPreviewRouteScreen.goat2.test.tsx:486
        // liveViewCoords.ts:79-90. No frame, so the media is the 1280x800 viewport.
        // Container 200x100 is wider than 1.6, so the frame is pillarboxed to (20, 0, 160, 100).
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.contentRect(
                containerWidth: 200, containerHeight: 100, mediaWidth: 1280, mediaHeight: 800
            ),
            RemoteBrowserRect(x: 20, y: 0, width: 160, height: 100)
        )
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.mapTouch(
                locationX: 100, locationY: 50,
                containerWidth: 200, containerHeight: 100,
                viewportWidth: 1280, viewportHeight: 800,
                frameWidth: nil, frameHeight: nil
            ),
            RemoteBrowserViewportPoint(x: 640, y: 400)
        )
    }

    func testShippedOutsideTouchClampsToViewportEdges() {
        // BrowserPreviewRouteScreen.goat2.test.tsx:487
        // liveViewCoords.ts:85-89 clamps the fraction to 0...1 before Math.round.
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.mapTouch(
                locationX: -10, locationY: 500,
                containerWidth: 200, containerHeight: 100,
                viewportWidth: 1280, viewportHeight: 800,
                frameWidth: nil, frameHeight: nil
            ),
            RemoteBrowserViewportPoint(x: 0, y: 800)
        )
    }

    func testShippedZeroContainerWidthIsNil() {
        // BrowserPreviewRouteScreen.goat2.test.tsx:488
        // liveViewCoords.ts:18-25. A non-positive container has no rect.
        XCTAssertNil(
            RemoteBrowserCoordinateMapper.mapTouch(
                locationX: 10, locationY: 10,
                containerWidth: 0, containerHeight: 100,
                viewportWidth: 1280, viewportHeight: 800,
                frameWidth: nil, frameHeight: nil
            )
        )
    }

    func testShippedTallFrameLeftEdgeMapsToViewportOrigin() {
        // BrowserPreviewRouteScreen.goat2.test.tsx:489-492
        // 600x1200 in a 400 square is pillarboxed to (100, 0, 200, 400). The touch is on the left edge.
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.contentRect(
                containerWidth: 400, containerHeight: 400, mediaWidth: 600, mediaHeight: 1200
            ),
            RemoteBrowserRect(x: 100, y: 0, width: 200, height: 400)
        )
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.mapTouch(
                locationX: 100, locationY: 200,
                containerWidth: 400, containerHeight: 400,
                viewportWidth: 600, viewportHeight: 1200,
                frameWidth: 600, frameHeight: 1200
            ),
            RemoteBrowserViewportPoint(x: 0, y: 600)
        )
    }

    func testShippedTallFrameInteriorMapsInsideTheViewport() {
        // BrowserPreviewRouteScreen.goat2.test.tsx:493-496
        // Same pillarbox. (250, 100) is (0.75, 0.25) of the drawn frame.
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.mapTouch(
                locationX: 250, locationY: 100,
                containerWidth: 400, containerHeight: 400,
                viewportWidth: 600, viewportHeight: 1200,
                frameWidth: 600, frameHeight: 1200
            ),
            RemoteBrowserViewportPoint(x: 450, y: 300)
        )
    }

    // MARK: - Letterbox and pillarbox

    func testWideFrameInAPortraitContainerIsLetterboxed() {
        // liveViewCoords.ts:36-46. 1600x900 in 200x400. media aspect 16/9 is wider than 0.5.
        // rendered height = 200 / (16/9) = 112.5, centered at y = 143.75.
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.contentRect(
                containerWidth: 200, containerHeight: 400, mediaWidth: 1600, mediaHeight: 900
            ),
            RemoteBrowserRect(x: 0, y: 143.75, width: 200, height: 112.5)
        )
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.mapTouch(
                locationX: 100, locationY: 200,
                containerWidth: 200, containerHeight: 400,
                viewportWidth: 1600, viewportHeight: 900,
                frameWidth: 1600, frameHeight: 900
            ),
            RemoteBrowserViewportPoint(x: 800, y: 450)
        )
    }

    func testLetterboxTapsOutsideTheFrameClampToViewportEdges() {
        // liveViewCoords.ts:85-89. Bars above and below the 112.5-pt frame clamp to y = 0 and y = 1.
        let map: (Double, Double) -> RemoteBrowserViewportPoint? = { x, y in
            RemoteBrowserCoordinateMapper.mapTouch(
                locationX: x, locationY: y,
                containerWidth: 200, containerHeight: 400,
                viewportWidth: 1600, viewportHeight: 900,
                frameWidth: 1600, frameHeight: 900
            )
        }
        XCTAssertEqual(map(100, 0), RemoteBrowserViewportPoint(x: 800, y: 0))
        XCTAssertEqual(map(100, 400), RemoteBrowserViewportPoint(x: 800, y: 900))
        XCTAssertEqual(map(-5, 200), RemoteBrowserViewportPoint(x: 0, y: 450))
        XCTAssertEqual(map(250, 200), RemoteBrowserViewportPoint(x: 1600, y: 450))
    }

    func testTallFrameInALandscapeContainerIsPillarboxed() {
        // liveViewCoords.ts:47-53. 900x1600 in 400x200. rendered width = 112.5, centered at x = 143.75.
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.contentRect(
                containerWidth: 400, containerHeight: 200, mediaWidth: 900, mediaHeight: 1600
            ),
            RemoteBrowserRect(x: 143.75, y: 0, width: 112.5, height: 200)
        )
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.mapTouch(
                locationX: 200, locationY: 100,
                containerWidth: 400, containerHeight: 200,
                viewportWidth: 900, viewportHeight: 1600,
                frameWidth: 900, frameHeight: 1600
            ),
            RemoteBrowserViewportPoint(x: 450, y: 800)
        )
    }

    func testPillarboxTapsOutsideTheFrameClampToViewportEdges() {
        // liveViewCoords.ts:85-89. Side bars clamp to x = 0 and x = 1. Past the top and bottom clamps y.
        let map: (Double, Double) -> RemoteBrowserViewportPoint? = { x, y in
            RemoteBrowserCoordinateMapper.mapTouch(
                locationX: x, locationY: y,
                containerWidth: 400, containerHeight: 200,
                viewportWidth: 900, viewportHeight: 1600,
                frameWidth: 900, frameHeight: 1600
            )
        }
        XCTAssertEqual(map(0, 100), RemoteBrowserViewportPoint(x: 0, y: 800))
        XCTAssertEqual(map(400, 100), RemoteBrowserViewportPoint(x: 900, y: 800))
        XCTAssertEqual(map(200, -10), RemoteBrowserViewportPoint(x: 450, y: 0))
        XCTAssertEqual(map(200, 500), RemoteBrowserViewportPoint(x: 450, y: 1600))
    }

    func testEqualAspectFillsTheContainer() {
        // liveViewCoords.ts:38. Equal aspects fail the strict greater-than test and the other branch fills the rect.
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.contentRect(
                containerWidth: 200, containerHeight: 100, mediaWidth: 400, mediaHeight: 200
            ),
            RemoteBrowserRect(x: 0, y: 0, width: 200, height: 100)
        )
    }

    func testMissingOrNonPositiveMediaUsesTheWholeContainer() {
        // liveViewCoords.ts:26-35. Missing, non-finite, or non-positive media is the whole container.
        let whole = RemoteBrowserRect(x: 0, y: 0, width: 30, height: 40)
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.contentRect(
                containerWidth: 30, containerHeight: 40, mediaWidth: nil, mediaHeight: nil
            ),
            whole
        )
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.contentRect(
                containerWidth: 30, containerHeight: 40, mediaWidth: nil, mediaHeight: 10
            ),
            whole
        )
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.contentRect(
                containerWidth: 30, containerHeight: 40, mediaWidth: 0, mediaHeight: 10
            ),
            whole
        )
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.contentRect(
                containerWidth: 30, containerHeight: 40, mediaWidth: -2, mediaHeight: 10
            ),
            whole
        )
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.contentRect(
                containerWidth: 30, containerHeight: 40, mediaWidth: .nan, mediaHeight: 10
            ),
            whole
        )
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.contentRect(
                containerWidth: 30, containerHeight: 40, mediaWidth: .infinity, mediaHeight: 10
            ),
            whole
        )
    }

    func testNonFiniteOrNonPositiveContainerHasNoContentRect() {
        // liveViewCoords.ts:18-25
        let samples: [(Double, Double)] = [
            (0, 10), (-1, 10), (10, 0), (10, -4),
            (.nan, 10), (10, .nan), (.infinity, 10), (10, .infinity),
        ]
        for sample in samples {
            XCTAssertNil(
                RemoteBrowserCoordinateMapper.contentRect(
                    containerWidth: sample.0, containerHeight: sample.1, mediaWidth: 10, mediaHeight: 10
                )
            )
        }
    }

    func testNormalizedPointClampsToTheFrame() {
        // liveViewCoords.ts:85-86. The shipped 200x100 viewport rect is (20, 0, 160, 100).
        let rect = RemoteBrowserRect(x: 20, y: 0, width: 160, height: 100)
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.normalizedPoint(locationX: -10, locationY: 500, in: rect),
            RemoteBrowserNormalizedPoint(x: 0, y: 1)
        )
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.normalizedPoint(locationX: 20, locationY: 0, in: rect),
            RemoteBrowserNormalizedPoint(x: 0, y: 0)
        )
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.normalizedPoint(locationX: 180, locationY: 100, in: rect),
            RemoteBrowserNormalizedPoint(x: 1, y: 1)
        )
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.normalizedPoint(locationX: 100, locationY: 50, in: rect),
            RemoteBrowserNormalizedPoint(x: 0.5, y: 0.5)
        )
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.normalizedPoint(locationX: 100, locationY: 25, in: rect),
            RemoteBrowserNormalizedPoint(x: 0.5, y: 0.25)
        )
    }

    func testNormalizedPointRejectsADegenerateRectOrLocation() {
        // liveViewCoords.ts:82 and 71-73. A zero edge or a non-finite touch cannot be normalized.
        let rect = RemoteBrowserRect(x: 0, y: 0, width: 10, height: 10)
        XCTAssertNil(
            RemoteBrowserCoordinateMapper.normalizedPoint(
                locationX: 1, locationY: 1, in: RemoteBrowserRect(x: 0, y: 0, width: 0, height: 10)
            )
        )
        XCTAssertNil(
            RemoteBrowserCoordinateMapper.normalizedPoint(
                locationX: 1, locationY: 1, in: RemoteBrowserRect(x: 0, y: 0, width: 10, height: -1)
            )
        )
        XCTAssertNil(RemoteBrowserCoordinateMapper.normalizedPoint(locationX: .nan, locationY: 1, in: rect))
        XCTAssertNil(RemoteBrowserCoordinateMapper.normalizedPoint(locationX: 1, locationY: .infinity, in: rect))
    }

    func testViewportPointUsesJavaScriptHalfUpRounding() {
        // liveViewCoords.ts:87-90. Math.round halves toward +infinity, including negatives.
        // 0.5 -> 1, 2.5 -> 3, -0.5 -> 0, -1.5 -> -1, -2.5 -> -2.
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.viewportPoint(
                RemoteBrowserNormalizedPoint(x: 0.5, y: 0.5), viewportWidth: 1, viewportHeight: 5
            ),
            RemoteBrowserViewportPoint(x: 1, y: 3)
        )
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.viewportPoint(
                RemoteBrowserNormalizedPoint(x: 0.25, y: 0.75), viewportWidth: 10, viewportHeight: 2
            ),
            RemoteBrowserViewportPoint(x: 3, y: 2)
        )
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.viewportPoint(
                RemoteBrowserNormalizedPoint(x: -0.5, y: -1.5), viewportWidth: 1, viewportHeight: 1
            ),
            RemoteBrowserViewportPoint(x: 0, y: -1)
        )
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.viewportPoint(
                RemoteBrowserNormalizedPoint(x: -2.5, y: 2.5), viewportWidth: 1, viewportHeight: 1
            ),
            RemoteBrowserViewportPoint(x: -2, y: 3)
        )
    }

    func testMapTouchRoundsAHalfPixelUp() {
        // liveViewCoords.ts:87-90 through the full mapper. Center of a square is 0.5.
        // round(0.5 * 5) = 3 and round(0.5 * 1) = 1.
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.mapTouch(
                locationX: 50, locationY: 50,
                containerWidth: 100, containerHeight: 100,
                viewportWidth: 5, viewportHeight: 1,
                frameWidth: nil, frameHeight: nil
            ),
            RemoteBrowserViewportPoint(x: 3, y: 1)
        )
    }

    func testViewportPointRejectsANonPositiveViewport() {
        // liveViewCoords.ts:74-75. A non-positive or non-finite viewport is not a pixel point.
        let point = RemoteBrowserNormalizedPoint(x: 0.5, y: 0.5)
        XCTAssertNil(RemoteBrowserCoordinateMapper.viewportPoint(point, viewportWidth: 0, viewportHeight: 10))
        XCTAssertNil(RemoteBrowserCoordinateMapper.viewportPoint(point, viewportWidth: 10, viewportHeight: -1))
        XCTAssertNil(RemoteBrowserCoordinateMapper.viewportPoint(point, viewportWidth: .nan, viewportHeight: 10))
        XCTAssertNil(RemoteBrowserCoordinateMapper.viewportPoint(point, viewportWidth: .infinity, viewportHeight: 10))
    }

    func testMissingFrameUsesTheViewportAspect() {
        // liveViewCoords.ts:79-80. Both frame edges missing, so the media is the 1000x500 viewport.
        // That aspect letterboxes in the square. (200, 160) is 0.3 down the drawn frame.
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.mapTouch(
                locationX: 200, locationY: 160,
                containerWidth: 400, containerHeight: 400,
                viewportWidth: 1000, viewportHeight: 500,
                frameWidth: nil, frameHeight: nil
            ),
            RemoteBrowserViewportPoint(x: 500, y: 150)
        )
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.mapTouch(
                locationX: 200, locationY: 160,
                containerWidth: 400, containerHeight: 400,
                viewportWidth: 1000, viewportHeight: 500,
                frameWidth: 0, frameHeight: 0
            ),
            RemoteBrowserViewportPoint(x: 500, y: 150)
        )
    }

    func testEachMissingFrameEdgeFallsBackOnItsOwn() {
        // liveViewCoords.ts:79-80. Each edge falls back alone. It is not both-or-viewport.
        // Width 2000 and a missing height uses 2000x500, so (200, 160) lands on y = 50.
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.mapTouch(
                locationX: 200, locationY: 160,
                containerWidth: 400, containerHeight: 400,
                viewportWidth: 1000, viewportHeight: 500,
                frameWidth: 2000, frameHeight: nil
            ),
            RemoteBrowserViewportPoint(x: 500, y: 50)
        )
        // A missing width and height 2000 uses 1000x2000 and pillarboxes. (200, 160) lands on y = 200.
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.mapTouch(
                locationX: 200, locationY: 160,
                containerWidth: 400, containerHeight: 400,
                viewportWidth: 1000, viewportHeight: 500,
                frameWidth: nil, frameHeight: 2000
            ),
            RemoteBrowserViewportPoint(x: 500, y: 200)
        )
        // A non-positive width falls back too. Height 500 with viewport 1000x500 matches the missing-frame point.
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.mapTouch(
                locationX: 200, locationY: 160,
                containerWidth: 400, containerHeight: 400,
                viewportWidth: 1000, viewportHeight: 500,
                frameWidth: -5, frameHeight: 500
            ),
            RemoteBrowserViewportPoint(x: 500, y: 150)
        )
    }

    func testMapTouchRejectsANonFiniteLocationOrViewport() {
        // liveViewCoords.ts:71-77 and 81-83
        XCTAssertNil(
            RemoteBrowserCoordinateMapper.mapTouch(
                locationX: .nan, locationY: 10,
                containerWidth: 100, containerHeight: 100,
                viewportWidth: 100, viewportHeight: 100,
                frameWidth: nil, frameHeight: nil
            )
        )
        XCTAssertNil(
            RemoteBrowserCoordinateMapper.mapTouch(
                locationX: 10, locationY: .infinity,
                containerWidth: 100, containerHeight: 100,
                viewportWidth: 100, viewportHeight: 100,
                frameWidth: nil, frameHeight: nil
            )
        )
        XCTAssertNil(
            RemoteBrowserCoordinateMapper.mapTouch(
                locationX: 10, locationY: 10,
                containerWidth: 100, containerHeight: 100,
                viewportWidth: 0, viewportHeight: 100,
                frameWidth: nil, frameHeight: nil
            )
        )
        XCTAssertNil(
            RemoteBrowserCoordinateMapper.mapTouch(
                locationX: 10, locationY: 10,
                containerWidth: 100, containerHeight: 100,
                viewportWidth: .infinity, viewportHeight: 100,
                frameWidth: nil, frameHeight: nil
            )
        )
        XCTAssertNil(
            RemoteBrowserCoordinateMapper.mapTouch(
                locationX: 10, locationY: 10,
                containerWidth: -1, containerHeight: 100,
                viewportWidth: 100, viewportHeight: 100,
                frameWidth: nil, frameHeight: nil
            )
        )
    }

    func testCursorOverlayFollowsTheShippedContainVectors() {
        // BrowserPreviewRouteScreen.goat2.test.tsx:497-501
        // liveViewCoords.ts:106-113. Pillarbox (100, 0, 200, 400), then rounded to a point.
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.overlayPosition(
                RemoteBrowserNormalizedPoint(x: 0, y: 0.5),
                containerWidth: 400, containerHeight: 400, frameWidth: 600, frameHeight: 1200
            ),
            CGPoint(x: 100, y: 200)
        )
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.overlayPosition(
                RemoteBrowserNormalizedPoint(x: 0.75, y: 0.25),
                containerWidth: 400, containerHeight: 400, frameWidth: 600, frameHeight: 1200
            ),
            CGPoint(x: 250, y: 100)
        )
    }

    func testCursorOverlayIsNilWhenTheContainerCannotContain() {
        // liveViewCoords.ts:115-118 returns a percent string when containImageRect is nil.
        // The native point has no percent form, so the same input is nil.
        XCTAssertNil(
            RemoteBrowserCoordinateMapper.overlayPosition(
                RemoteBrowserNormalizedPoint(x: 0.5, y: 0.25),
                containerWidth: 0, containerHeight: 0, frameWidth: 600, frameHeight: 1200
            )
        )
    }

    func testCursorOverlayRoundsHalfACentUpAndClampsTheFraction() {
        // liveViewCoords.ts:106-112. Math.round((origin + fraction * size) * 100) / 100.
        // 0.005 * 100 is the half that rounds up to 0.01. Fractions outside 0...1 clamp first.
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.overlayPosition(
                RemoteBrowserNormalizedPoint(x: 0.005, y: 0.005),
                containerWidth: 1, containerHeight: 1, frameWidth: nil, frameHeight: nil
            ),
            CGPoint(x: 0.01, y: 0.01)
        )
        XCTAssertEqual(
            RemoteBrowserCoordinateMapper.overlayPosition(
                RemoteBrowserNormalizedPoint(x: -1, y: 2),
                containerWidth: 100, containerHeight: 100, frameWidth: nil, frameHeight: nil
            ),
            CGPoint(x: 0, y: 100)
        )
    }
}
