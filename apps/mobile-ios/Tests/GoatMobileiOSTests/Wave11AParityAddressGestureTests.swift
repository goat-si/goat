import CoreGraphics
import XCTest
@testable import GoatMobileiOSCore

/// Parity with origin/goat2 e9ddb6dbec39471d57c63e11080bc458ea857f01, written independently from the RN source.
/// Addresses are parseLiveViewAddress plus normalizePreviewUrl.
/// Gestures are the touch pan and click path in preview-stream.browser.ts. The interpreter has no long-press intent.
final class Wave11AParityAddressGestureTests: XCTestCase {
    // MARK: - Address

    func testBareHostBecomesHttps() {
        // liveViewAddress.test.ts:7 and preview.ts:237-239. A schemeless public host gets https and a slash.
        assertParsed("example.com", "https://example.com/")
    }

    func testExplicitHttpsIsTrimmedAndPreserved() {
        // liveViewAddress.test.ts:8-11. Trim, then keep the path, query, and fragment.
        assertParsed("  https://example.com/a?b=1#c  ", "https://example.com/a?b=1#c")
    }

    func testLocalhostPortBecomesHttp() {
        // liveViewAddress.test.ts:12-14 and preview.ts:105, 237-239.
        // The loopback prefix is case insensitive, and an existing path is not given a second slash.
        assertParsed("localhost:3000/app", "http://localhost:3000/app")
        assertParsed("LOCALHOST:3000/app", "http://localhost:3000/app")
    }

    func testExplicitHttpSchemeAndHostAreLowercased() {
        // liveViewAddress.test.ts:15. The explicit scheme stays http. The host is lowercased and the path becomes /.
        assertParsed("HTTP://Example.com", "http://example.com/")
    }

    func testNonHttpSchemesAreUnsupported() {
        // liveViewAddress.test.ts:18-32 and preview.ts:120-136, 229-236.
        let refused = [
            "javascript:alert(1)",
            " JAVASCRIPT:alert(1)",
            "javascript://%0Aalert(1)",
            "file:///etc/passwd",
            "data:text/html,hi",
            "blob:https://example.com/x",
            "about:blank",
            "chrome://settings",
            "ftp://example.com",
            "mailto:a@example.com",
        ]
        for raw in refused {
            XCTAssertEqual(RemoteBrowserAddress.parse(raw), .failure(.unsupported), raw)
        }
    }

    func testBlankAddressIsEmptyRatherThanUnsupported() {
        // liveViewAddress.ts:16 and liveViewAddress.test.ts:35-36. Trim happens before scheme checks.
        XCTAssertEqual(RemoteBrowserAddress.parse(""), .failure(.empty))
        XCTAssertEqual(RemoteBrowserAddress.parse("   "), .failure(.empty))
        XCTAssertEqual(
            RemoteBrowserAddress.parse(String(UnicodeScalar(10)) + String(UnicodeScalar(9))),
            .failure(.empty)
        )
    }

    func testShippingOverlongAddressIsTooLong() {
        // liveViewAddress.test.ts:37-38 and liveViewAddress.ts:23.
        // The limit is the normalized URL, so the scheme prefix counts and 8192 path bytes overflow.
        let long = "https://example.com/" + String(repeating: "a", count: RemoteBrowserAddress.maxCharacters)
        XCTAssertEqual(RemoteBrowserAddress.maxCharacters, 8192)
        XCTAssertEqual(RemoteBrowserAddress.parse(long), .failure(.tooLong))
    }

    func testLengthLimitIsUnicodeScalarsOfTheNormalizedURL() {
        // liveViewAddress.ts:23. Array.from(url).length counts Unicode scalars of the normalized href.
        // U+1F600 percent-encodes to 12 ASCII scalars (%F0%9F%98%80). 681 of them land on 8192.
        // 682 cross it, even though the raw input is still far under 8192 scalars and UTF-16 units.
        let prefix = "https://example.com/"
        let encoded = "%F0%9F%98%80"
        let under = prefix + String(repeating: encoded, count: 681)
        XCTAssertEqual(under.unicodeScalars.count, 8192)
        let rawUnder = prefix + String(repeating: "\u{1F600}", count: 681)
        XCTAssertEqual(RemoteBrowserAddress.parse(rawUnder), .success(under))

        let rawOver = prefix + String(repeating: "\u{1F600}", count: 682)
        XCTAssertLessThan(rawOver.unicodeScalars.count, RemoteBrowserAddress.maxCharacters)
        XCTAssertLessThan(rawOver.utf16.count, RemoteBrowserAddress.maxCharacters)
        XCTAssertEqual(RemoteBrowserAddress.parse(rawOver), .failure(.tooLong))

        let exactASCII = prefix + String(repeating: "a", count: 8172)
        XCTAssertEqual(exactASCII.unicodeScalars.count, 8192)
        XCTAssertEqual(RemoteBrowserAddress.parse(exactASCII), .success(exactASCII))
        XCTAssertEqual(
            RemoteBrowserAddress.parse(prefix + String(repeating: "a", count: 8173)),
            .failure(.tooLong)
        )
    }

    func testExplicitHttpsLocalhostStaysHttps() {
        // preview.ts:264. The http rewrite runs only when the input had no explicit scheme.
        assertParsed("https://localhost", "https://localhost/")
    }

    func testSchemelessIPv4LoopbackBecomesHttp() {
        // preview.ts:105 and 237-239. 127.0.0.1 is a loopback prefix, so the added scheme is http.
        assertParsed("127.0.0.1:8080", "http://127.0.0.1:8080/")
    }

    func testSchemelessLocalhostNameBecomesHttp() {
        // preview.ts:259-266. foo.localhost is not the loopback prefix, so the first candidate is https,
        // then the .localhost suffix reparses it as http.
        assertParsed("foo.localhost", "http://foo.localhost/")
    }

    func testUserinfoAndDefaultHttpsPortAreRemoved() {
        // preview.ts:267-269. Userinfo is cleared and the default https port is omitted.
        assertParsed("https://user:pw@Example.com:443/x", "https://example.com/x")
    }

    func testDefaultHttpPortIsRemoved() {
        // preview.ts:269. Port 80 on http is omitted and an empty path becomes /.
        assertParsed("http://example.com:80", "http://example.com/")
    }

    func testBareHostKeepsANonDefaultPort() {
        // preview.ts:237-239. example.com:8443/a is not a scheme. It becomes https and keeps 8443.
        assertParsed("example.com:8443/a", "https://example.com:8443/a")
    }

    func testStrippedUserinfoDoesNotCountTowardTheLimit() {
        // preview.ts:267-269 and liveViewAddress.ts:23. The raw string is over the limit. The normalized URL is not.
        let raw = "https://" + String(repeating: "a", count: 9000) + ":pw@example.com/x"
        XCTAssertGreaterThan(raw.unicodeScalars.count, RemoteBrowserAddress.maxCharacters)
        assertParsed(raw, "https://example.com/x")
    }

    // MARK: - Gestures

    func testDefaultsMatchTheRNTapSlopAndDoubleClickWindow() {
        // preview-stream.browser.ts:32-33. TAP_SLOP_PX is 8 and MULTI_CLICK_MS is 500.
        // MULTI_CLICK_SLOP_PX at line 34 is 4. This port measures the second tap with the 8 pt tap slop.
        let interpreter = RemoteBrowserGestureInterpreter()
        XCTAssertEqual(interpreter.tapSlop, 8)
        XCTAssertEqual(interpreter.doubleTapInterval, 0.5)
    }

    func testAPhaseWithNoFingerDownEmitsNothing() {
        var interpreter = RemoteBrowserGestureInterpreter()
        XCTAssertEqual(interpreter.ended(at: CGPoint(x: 1, y: 1), time: 0), [])
        XCTAssertEqual(interpreter.began(at: CGPoint(x: 1, y: 1), time: 0), [])
    }

    func testLiftInsideTheSlopClicksOnceAtTheFingerUpPoint() {
        // preview-stream.browser.ts:453-458 and 507-511.
        // Motion under 8 pt is not a pan. The click is reported at the lift, with clickCount 1.
        var interpreter = RemoteBrowserGestureInterpreter()
        XCTAssertEqual(interpreter.began(at: CGPoint(x: 10, y: 10), time: 0), [])
        XCTAssertEqual(interpreter.changed(to: CGPoint(x: 12, y: 11), time: 0.05), [])
        XCTAssertEqual(
            interpreter.ended(at: CGPoint(x: 14, y: 13), time: 0.1),
            [.click(x: 14, y: 13, clickCount: 1)]
        )
    }

    func testSecondTapWithinTheWindowAndSlopClicksTwice() {
        // preview-stream.browser.ts:354-364. The port's distance is the 8 pt tap slop, not the 4 pt multi-click slop.
        // 0.2s and 7 pt from the previous lift is the second click.
        var interpreter = RemoteBrowserGestureInterpreter()
        XCTAssertEqual(lift(&interpreter, at: CGPoint(x: 0, y: 0), down: 0, up: 0.05), [.click(x: 0, y: 0, clickCount: 1)])
        XCTAssertEqual(interpreter.began(at: CGPoint(x: 6, y: 0), time: 0.1), [])
        XCTAssertEqual(
            interpreter.ended(at: CGPoint(x: 7, y: 0), time: 0.2),
            [.click(x: 7, y: 0, clickCount: 2)]
        )
    }

    func testSecondTapExactlyEightPointsAwayStillDoubles() {
        // Within 8 pt includes 8. The second gesture itself does not move, so it is still a tap.
        var interpreter = RemoteBrowserGestureInterpreter()
        XCTAssertEqual(lift(&interpreter, at: CGPoint(x: 0, y: 0), down: 0, up: 0), [.click(x: 0, y: 0, clickCount: 1)])
        XCTAssertEqual(
            lift(&interpreter, at: CGPoint(x: 8, y: 0), down: 0.1, up: 0.2),
            [.click(x: 8, y: 0, clickCount: 2)]
        )
    }

    func testSecondTapJustOutsideEightPointsStartsOver() {
        // Past 8 pt from the previous lift is a new single click. sqrt(65) is just over 8.
        var interpreter = RemoteBrowserGestureInterpreter()
        XCTAssertEqual(lift(&interpreter, at: .zero, down: 0, up: 0), [.click(x: 0, y: 0, clickCount: 1)])
        XCTAssertEqual(
            lift(&interpreter, at: CGPoint(x: 8, y: 1), down: 0.1, up: 0.2),
            [.click(x: 8, y: 1, clickCount: 1)]
        )
    }

    func testTapJustInsideTheDoubleClickIntervalClicksTwice() {
        // preview-stream.browser.ts:359. The window is strict less-than 500 ms.
        var interpreter = RemoteBrowserGestureInterpreter()
        XCTAssertEqual(lift(&interpreter, at: .zero, down: 0, up: 1), [.click(x: 0, y: 0, clickCount: 1)])
        XCTAssertEqual(
            lift(&interpreter, at: .zero, down: 1.4, up: 1.499),
            [.click(x: 0, y: 0, clickCount: 2)]
        )
    }

    func testTapAtExactlyTheDoubleClickIntervalStartsOver() {
        // preview-stream.browser.ts:359. event.timeStamp - last.time < 500, so exactly 0.5s is clickCount 1.
        var interpreter = RemoteBrowserGestureInterpreter()
        XCTAssertEqual(lift(&interpreter, at: .zero, down: 0, up: 1), [.click(x: 0, y: 0, clickCount: 1)])
        XCTAssertEqual(
            lift(&interpreter, at: .zero, down: 1.4, up: 1.5),
            [.click(x: 0, y: 0, clickCount: 1)]
        )
    }

    func testThirdQuickTapRestartsAtOneAndTheFourthDoubles() {
        // preview-stream.browser.ts:356-362 would keep incrementing.
        // This port stops the run at 2, and the next quick tap starts again at 1.
        var interpreter = RemoteBrowserGestureInterpreter()
        XCTAssertEqual(lift(&interpreter, at: .zero, down: 0, up: 0), [.click(x: 0, y: 0, clickCount: 1)])
        XCTAssertEqual(lift(&interpreter, at: .zero, down: 0.1, up: 0.1), [.click(x: 0, y: 0, clickCount: 2)])
        XCTAssertEqual(lift(&interpreter, at: .zero, down: 0.2, up: 0.2), [.click(x: 0, y: 0, clickCount: 1)])
        XCTAssertEqual(lift(&interpreter, at: .zero, down: 0.3, up: 0.3), [.click(x: 0, y: 0, clickCount: 2)])
    }

    func testTravelBeyondTheSlopScrollsIncrementallyAndDoesNotClick() {
        // preview-stream.browser.ts:460-469 and 496-498.
        // delta is previous minus current, one step per move, and the lift of a pan is not a click.
        var interpreter = RemoteBrowserGestureInterpreter()
        XCTAssertEqual(interpreter.began(at: .zero, time: 0), [])
        XCTAssertEqual(
            interpreter.changed(to: CGPoint(x: 10, y: 0), time: 0.05),
            [.scroll(x: 10, y: 0, deltaX: -10, deltaY: 0)]
        )
        XCTAssertEqual(
            interpreter.changed(to: CGPoint(x: 10, y: 10), time: 0.1),
            [.scroll(x: 10, y: 10, deltaX: 0, deltaY: -10)]
        )
        XCTAssertEqual(
            interpreter.changed(to: CGPoint(x: 8, y: 16), time: 0.15),
            [.scroll(x: 8, y: 16, deltaX: 2, deltaY: -6)]
        )
        XCTAssertEqual(interpreter.ended(at: CGPoint(x: 8, y: 16), time: 0.2), [])
    }

    func testDraggingUpScrollsWithAPositiveDelta() {
        // preview-stream.browser.ts:465-466. deltaY is the previous y minus the current y.
        var interpreter = RemoteBrowserGestureInterpreter()
        XCTAssertEqual(interpreter.began(at: CGPoint(x: 0, y: 100), time: 0), [])
        XCTAssertEqual(
            interpreter.changed(to: CGPoint(x: 0, y: 80), time: 0.05),
            [.scroll(x: 0, y: 80, deltaX: 0, deltaY: 20)]
        )
    }

    func testExactlyEightPointsFromTheStartIsAlreadyAPan() {
        // preview-stream.browser.ts:453-458. The finger stays a tap only while hypot < TAP_SLOP_PX.
        // Distance 8 is not less than 8, so this move scrolls and the lift does not click.
        var interpreter = RemoteBrowserGestureInterpreter()
        XCTAssertEqual(interpreter.began(at: .zero, time: 0), [])
        XCTAssertEqual(
            interpreter.changed(to: CGPoint(x: 8, y: 0), time: 0.1),
            [.scroll(x: 8, y: 0, deltaX: -8, deltaY: 0)]
        )
        XCTAssertEqual(interpreter.ended(at: CGPoint(x: 8, y: 0), time: 0.2), [])
    }

    func testMotionInsideTheSlopDoesNotMoveTheScrollOrigin() {
        // preview-stream.browser.ts:453-469. An in-slop move returns before last is updated.
        // The first pan step is therefore measured from the finger-down point, not from (3, 0).
        var interpreter = RemoteBrowserGestureInterpreter()
        XCTAssertEqual(interpreter.began(at: .zero, time: 0), [])
        XCTAssertEqual(interpreter.changed(to: CGPoint(x: 3, y: 0), time: 0.05), [])
        XCTAssertEqual(
            interpreter.changed(to: CGPoint(x: 9, y: 0), time: 0.1),
            [.scroll(x: 9, y: 0, deltaX: -9, deltaY: 0)]
        )
    }

    func testLiftThatLeavesTheSlopScrollsInsteadOfClicking() {
        // A lift that is itself past 8 pt is past the slop, so it scrolls from the start and does not click.
        // RN applies the slop on pointermove (preview-stream.browser.ts:453-458). This port also applies it on lift.
        var interpreter = RemoteBrowserGestureInterpreter()
        XCTAssertEqual(interpreter.began(at: .zero, time: 0), [])
        XCTAssertEqual(
            interpreter.ended(at: CGPoint(x: 10, y: 0), time: 0.1),
            [.scroll(x: 10, y: 0, deltaX: -10, deltaY: 0)]
        )
    }

    func testAPanDoesNotClickEvenIfTheFingerReturnsInsideTheSlop() {
        // preview-stream.browser.ts:460 and 496-498. Once panning, later samples stay a pan.
        var interpreter = RemoteBrowserGestureInterpreter()
        XCTAssertEqual(interpreter.began(at: .zero, time: 0), [])
        XCTAssertEqual(
            interpreter.changed(to: CGPoint(x: 20, y: 0), time: 0.05),
            [.scroll(x: 20, y: 0, deltaX: -20, deltaY: 0)]
        )
        XCTAssertEqual(
            interpreter.changed(to: CGPoint(x: 2, y: 0), time: 0.1),
            [.scroll(x: 2, y: 0, deltaX: 18, deltaY: 0)]
        )
        XCTAssertEqual(interpreter.ended(at: CGPoint(x: 2, y: 0), time: 0.15), [])
    }

    func testRepeatedPanSampleWithNoMovementEmitsNothing() {
        // preview-stream.browser.ts:465-466. A zero previous-minus-current step is not a wheel event.
        var interpreter = RemoteBrowserGestureInterpreter()
        XCTAssertEqual(interpreter.began(at: .zero, time: 0), [])
        XCTAssertEqual(
            interpreter.changed(to: CGPoint(x: 12, y: 0), time: 0.05),
            [.scroll(x: 12, y: 0, deltaX: -12, deltaY: 0)]
        )
        XCTAssertEqual(interpreter.changed(to: CGPoint(x: 12, y: 0), time: 0.1), [])
    }

    func testAPanDoesNotResetTheDoubleClickWindow() {
        // preview-stream.browser.ts:354-364 and 496-507. countClick runs only for a lift that was not a pan.
        // The pan is not a tap, so the next lift inside the window is still the second click.
        var interpreter = RemoteBrowserGestureInterpreter()
        XCTAssertEqual(lift(&interpreter, at: CGPoint(x: 4, y: 4), down: 0, up: 0.05), [.click(x: 4, y: 4, clickCount: 1)])
        XCTAssertEqual(interpreter.began(at: CGPoint(x: 4, y: 4), time: 0.1), [])
        XCTAssertEqual(
            interpreter.changed(to: CGPoint(x: 30, y: 4), time: 0.12),
            [.scroll(x: 30, y: 4, deltaX: -26, deltaY: 0)]
        )
        XCTAssertEqual(interpreter.ended(at: CGPoint(x: 30, y: 4), time: 0.14), [])
        XCTAssertEqual(
            lift(&interpreter, at: CGPoint(x: 4, y: 4), down: 0.2, up: 0.25),
            [.click(x: 4, y: 4, clickCount: 2)]
        )
    }

    func testCancelDropsTheOpenTap() {
        // preview-stream.browser.ts:486-498. pointercancel does not become a click.
        var interpreter = RemoteBrowserGestureInterpreter()
        XCTAssertEqual(interpreter.began(at: CGPoint(x: 5, y: 5), time: 0), [])
        XCTAssertEqual(interpreter.changed(to: CGPoint(x: 6, y: 6), time: 0.1), [])
        interpreter.cancel()
        XCTAssertEqual(interpreter.ended(at: CGPoint(x: 6, y: 6), time: 0.2), [])
    }

    func testCancelClearsTheDoubleClickWindow() {
        // Native choice: the view cancels on a tab switch, stop or lease change, so a tap right after one of those
        // starts a fresh single click instead of completing a double click begun on the previous target.
        var interpreter = RemoteBrowserGestureInterpreter()
        XCTAssertEqual(lift(&interpreter, at: .zero, down: 0, up: 0), [.click(x: 0, y: 0, clickCount: 1)])
        interpreter.cancel()
        XCTAssertEqual(lift(&interpreter, at: .zero, down: 0.1, up: 0.2), [.click(x: 0, y: 0, clickCount: 1)])
    }

    func testCustomSlopAndIntervalUseTheSameRNComparisons() {
        // Same operators as preview-stream.browser.ts:359 and 455-456, with the caller's thresholds.
        // Distance 4 is already a pan. A second tap at exactly the interval is not a double click.
        var panning = RemoteBrowserGestureInterpreter(tapSlop: 4, doubleTapInterval: 0.2)
        XCTAssertEqual(panning.began(at: .zero, time: 0), [])
        XCTAssertEqual(
            panning.changed(to: CGPoint(x: 4, y: 0), time: 0.05),
            [.scroll(x: 4, y: 0, deltaX: -4, deltaY: 0)]
        )

        var doubling = RemoteBrowserGestureInterpreter(tapSlop: 4, doubleTapInterval: 0.2)
        XCTAssertEqual(lift(&doubling, at: .zero, down: 0, up: 0), [.click(x: 0, y: 0, clickCount: 1)])
        XCTAssertEqual(
            lift(&doubling, at: CGPoint(x: 3, y: 0), down: 0.1, up: 0.199),
            [.click(x: 3, y: 0, clickCount: 2)]
        )

        var expired = RemoteBrowserGestureInterpreter(tapSlop: 4, doubleTapInterval: 0.2)
        XCTAssertEqual(lift(&expired, at: .zero, down: 0, up: 0), [.click(x: 0, y: 0, clickCount: 1)])
        XCTAssertEqual(
            lift(&expired, at: .zero, down: 0.1, up: 0.2),
            [.click(x: 0, y: 0, clickCount: 1)]
        )
    }

    private func lift(
        _ interpreter: inout RemoteBrowserGestureInterpreter,
        at point: CGPoint,
        down: Double,
        up: Double
    ) -> [RemoteBrowserGestureIntent] {
        let began = interpreter.began(at: point, time: down)
        return began + interpreter.ended(at: point, time: up)
    }

    private func assertParsed(
        _ raw: String,
        _ expected: String,
        file: StaticString = #filePath,
        line: UInt = #line
    ) {
        XCTAssertEqual(RemoteBrowserAddress.parse(raw), .success(expected), raw, file: file, line: line)
    }
}
