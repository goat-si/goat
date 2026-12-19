import CoreGraphics
import Foundation
import ImageIO
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore


// MARK: - Test doubles (no fixed sleeps, no wall clock)

/// Bootstrap timer the test fires by hand.
final class ManualTimer: @unchecked Sendable {
    private let lock = NSLock()
    private var waiters: [UUID: CheckedContinuation<Void, any Error>] = [:]

    var pendingCount: Int { lock.withLock { waiters.count } }

    func park() async throws {
        let id = UUID()
        try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, any Error>) in
                lock.withLock { waiters[id] = continuation }
                if Task.isCancelled {
                    lock.withLock { waiters.removeValue(forKey: id) }?.resume(throwing: CancellationError())
                }
            }
        } onCancel: {
            lock.withLock { waiters.removeValue(forKey: id) }?.resume(throwing: CancellationError())
        }
    }

    func fireAll() {
        let all = lock.withLock { () -> [CheckedContinuation<Void, any Error>] in
            let values = Array(waiters.values)
            waiters.removeAll()
            return values
        }
        all.forEach { $0.resume() }
    }
}

final class ManualClock: @unchecked Sendable {
    private let lock = NSLock()
    private var value: UInt64 = 1_000_000
    var now: UInt64 { lock.withLock { value } }
    func advance(_ ms: UInt64) { lock.withLock { value += ms } }
}

enum DevicePreviewFixtures {
    static let simKey = ThreadDevicePreviews.key(hostId: "local", deviceId: "A1B2-SIM")
    static let emulatorKey = ThreadDevicePreviews.key(hostId: "mbp", deviceId: "emulator-5554")
    static let physicalKey = ThreadDevicePreviews.key(hostId: "local", deviceId: "00008140-IPHONE")

    /// A flat stand-in for a phone home screen, encoded as PNG.
    static func png(width: Int, height: Int) -> Data {
        let space = CGColorSpace(name: CGColorSpace.sRGB) ?? CGColorSpaceCreateDeviceRGB()
        guard let context = CGContext(
            data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0, space: space,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
        ) else { return Data() }
        context.setFillColor(CGColor(srgbRed: 0.16, green: 0.18, blue: 0.22, alpha: 1))
        context.fill(CGRect(x: 0, y: 0, width: width, height: height))
        let landscape = width > height
        let columns = landscape ? 6 : 4
        let rows = landscape ? 3 : 6
        let side = CGFloat(min(width, height)) * (landscape ? 0.16 : 0.15)
        let gapX = (CGFloat(width) - CGFloat(columns) * side) / CGFloat(columns + 1)
        let top = CGFloat(height) * 0.12
        for row in 0..<rows {
            for column in 0..<columns {
                let shade = 0.42 + 0.06 * CGFloat((row + column) % 5)
                context.setFillColor(CGColor(srgbRed: shade, green: shade + 0.02, blue: shade + 0.05, alpha: 1))
                let x = gapX + CGFloat(column) * (side + gapX)
                let y = CGFloat(height) - top - CGFloat(row + 1) * (side * 1.35)
                context.addPath(CGPath(
                    roundedRect: CGRect(x: x, y: y, width: side, height: side),
                    cornerWidth: side * 0.22, cornerHeight: side * 0.22, transform: nil
                ))
                context.fillPath()
            }
        }
        context.setFillColor(CGColor(srgbRed: 0.30, green: 0.32, blue: 0.36, alpha: 1))
        let dock = CGRect(x: CGFloat(width) * 0.05, y: CGFloat(height) * 0.02, width: CGFloat(width) * 0.9, height: side * 1.25)
        context.addPath(CGPath(roundedRect: dock, cornerWidth: side * 0.3, cornerHeight: side * 0.3, transform: nil))
        context.fillPath()
        guard let image = context.makeImage() else { return Data() }
        let data = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(data as CFMutableData, "public.png" as CFString, 1, nil) else {
            return Data()
        }
        CGImageDestinationAddImage(destination, image, nil)
        CGImageDestinationFinalize(destination)
        return data as Data
    }

    static func frame(seq: UInt64, width: Int = 118, height: Int = 256) -> DevicePreviewFrame {
        DevicePreviewFrame(seq: seq, width: width, height: height, imageData: png(width: width, height: height))
    }

    /// Waits (bounded, by yielding) until the client really holds the device's stream, so emitted events arrive.
    static func waitForStream(_ client: PreviewDevicePreviewClient, key: String) async {
        for _ in 0..<20_000 {
            if await client.openStreamKeys.contains(key) { return }
            await Task.yield()
        }
        XCTFail("Stream for \(key) never opened")
    }
}

// MARK: - Pure logic

final class Wave11BDevicePreviewLogicTests: XCTestCase {
    func testCapabilityTableMatchesThreadDevicePreviews() {
        let table: [(DevicePreviewKind, [Bool])] = [
            (.iosSimulator, [true, true, false, true, false]),
            (.iosPhysical, [false, false, false, false, true]),
            (.androidEmulator, [false, true, true, true, false]),
            (.androidPhysical, [false, false, true, true, false]),
        ]
        for (kind, expected) in table {
            let c = kind.capabilities
            XCTAssertEqual([c.canRotate, c.canShutdown, c.canBack, c.supportsHubWebView, c.isPhysicalIos], expected, "\(kind)")
        }
        XCTAssertEqual(DevicePreviewKind(platform: .ios, physical: true), .iosPhysical)
        XCTAssertEqual(DevicePreviewKind(platform: .android, physical: false), .androidEmulator)
        XCTAssertEqual(DevicePreviewKind.allCases.map(\.defaultName), ["iPhone", "iOS Simulator", "Android Device", "Android Emulator"])
    }

    func testPreviewsKeyNameDescriptionAndMissingDevice() {
        XCTAssertEqual(ThreadDevicePreviews.key(hostId: "local", deviceId: "A1B2-SIM"), #"["local","A1B2-SIM"]"#)
        XCTAssertEqual(ThreadDevicePreviews.key(hostId: "a/b", deviceId: "x\"y"), #"["a/b","x\"y"]"#)

        var snapshot = DeviceServiceSnapshot.preview
        snapshot.sessions.append(DeviceSessionRecord(threadId: "other", hostId: "local", deviceId: "zzz", platform: .ios, openedAt: ""))
        snapshot.sessions.append(DeviceSessionRecord(
            threadId: DeviceServiceSnapshot.previewThreadId, hostId: "mbp", deviceId: "gone", platform: .ios, openedAt: ""
        ))
        let previews = ThreadDevicePreviews.previews(snapshot: snapshot, threadId: DeviceServiceSnapshot.previewThreadId)
        XCTAssertEqual(previews.map(\.name), ["iPhone 17 Pro", "Pixel 9", "Jun's iPhone", "iOS Simulator"])
        XCTAssertEqual(previews[0].description, "26.1 · mac-studio")
        XCTAssertEqual(previews[2].kind, .iosPhysical)
        let missing = previews[3]
        XCTAssertEqual(missing.kind, .iosSimulator)
        XCTAssertFalse(missing.capabilities.canShutdown, "RN drops shutdown when the host no longer lists the device")
        XCTAssertEqual(missing.description, "MacBook Pro")
        XCTAssertEqual(ThreadDevicePreviews.selected(previews, key: "nope")?.key, previews[0].key)
        XCTAssertEqual(ThreadDevicePreviews.selected(previews, key: previews[1].key)?.name, "Pixel 9")
        XCTAssertNil(ThreadDevicePreviews.selected([], key: nil))
        XCTAssertTrue(ThreadDevicePreviews.previews(snapshot: nil, threadId: "x").isEmpty)
    }

    func testLiveAccessGateMatchesRemoteLiveAccessLogic() {
        for reading: DeviceLiveAccessReading in [.loading, .unsupported, .unavailable, .outdated, .supported(.control)] {
            XCTAssertEqual(DeviceLiveAccessGate.gate(reading: reading, remoteThread: false), .open, "\(reading)")
        }
        XCTAssertEqual(DeviceLiveAccessGate.gate(reading: .supported(.off), remoteThread: false), DeviceLiveAccessGate(isBlocked: true, viewOnly: false))
        XCTAssertEqual(DeviceLiveAccessGate.gate(reading: .supported(.view), remoteThread: false), DeviceLiveAccessGate(isBlocked: false, viewOnly: true))
        XCTAssertEqual(DeviceLiveAccessGate.gate(reading: .supported(.off), remoteThread: true), .open, "another machine's thread follows its own setting")
    }

    func testContainRectPortraitLandscapeAndLetterboxing() throws {
        // Portrait phone frame in a landscape viewport: pillarboxed.
        let pillar = try XCTUnwrap(DevicePreviewGeometry.containRect(container: CGSize(width: 800, height: 400), media: CGSize(width: 1179, height: 2556)))
        XCTAssertEqual(pillar.height, 400, accuracy: 0.001)
        XCTAssertEqual(pillar.width, 400 * 1179 / 2556, accuracy: 0.001)
        XCTAssertEqual(pillar.minX, (800 - pillar.width) / 2, accuracy: 0.001)
        // Landscape frame in a portrait viewport: letterboxed.
        let letter = try XCTUnwrap(DevicePreviewGeometry.containRect(container: CGSize(width: 390, height: 700), media: CGSize(width: 1440, height: 900)))
        XCTAssertEqual(letter.width, 390, accuracy: 0.001)
        XCTAssertEqual(letter.height, 390 * 900 / 1440, accuracy: 0.001)
        XCTAssertEqual(letter.minY, (700 - letter.height) / 2, accuracy: 0.001)
        // Unknown media covers the viewport; an empty viewport has no rect.
        XCTAssertEqual(DevicePreviewGeometry.containRect(container: CGSize(width: 10, height: 20), media: nil), CGRect(x: 0, y: 0, width: 10, height: 20))
        XCTAssertNil(DevicePreviewGeometry.containRect(container: .zero, media: CGSize(width: 1, height: 1)))
    }

    func testNormalizedPointsClampRoundAndRejectNonFinite() throws {
        let container = CGSize(width: 390, height: 700)
        let media = CGSize(width: 1440, height: 900)
        let rect = try XCTUnwrap(DevicePreviewGeometry.containRect(container: container, media: media))
        let center = DevicePreviewGeometry.normalizedPoint(CGPoint(x: rect.midX, y: rect.midY), container: container, media: media)
        XCTAssertEqual(center, DeviceNormalizedPoint(x: 0.5, y: 0.5))
        // A tap on the letterbox bar clamps onto the screen edge, like mapPhysicalIosTap.
        XCTAssertEqual(DevicePreviewGeometry.normalizedPoint(CGPoint(x: 100, y: 5), container: container, media: media)?.y, 0)
        XCTAssertEqual(DevicePreviewGeometry.normalizedPoint(CGPoint(x: 100, y: 699), container: container, media: media)?.y, 1)
        let third = DevicePreviewGeometry.normalizedPoint(CGPoint(x: 130, y: rect.midY), container: container, media: media)
        XCTAssertEqual(third?.x, 0.3333)
        XCTAssertNil(DevicePreviewGeometry.normalizedPoint(CGPoint(x: CGFloat.nan, y: 1), container: container, media: media))
        XCTAssertNil(DevicePreviewGeometry.normalizedPoint(CGPoint(x: 1, y: 1), container: .zero, media: media))
        // Portrait frame in a landscape viewport.
        let wide = CGSize(width: 800, height: 400)
        let phone = CGSize(width: 1179, height: 2556)
        let pillar = try XCTUnwrap(DevicePreviewGeometry.containRect(container: wide, media: phone))
        XCTAssertEqual(DevicePreviewGeometry.normalizedPoint(CGPoint(x: pillar.maxX, y: 100), container: wide, media: phone), DeviceNormalizedPoint(x: 1, y: 0.25))
    }

    func testGestureClassificationTapSwipeAndPhysicalTapOnly() {
        let size = CGSize(width: 300, height: 600)
        let tap = DevicePreviewGeometry.command(start: CGPoint(x: 150, y: 300), end: CGPoint(x: 155, y: 303), durationSeconds: 0.1, container: size, media: nil, allowsSwipe: true)
        XCTAssertEqual(tap, .tap(DeviceNormalizedPoint(x: 0.5, y: 0.5)))
        let swipe = DevicePreviewGeometry.command(start: CGPoint(x: 150, y: 590), end: CGPoint(x: 150, y: 300), durationSeconds: 0.32, container: size, media: nil, allowsSwipe: true)
        XCTAssertEqual(swipe, .swipe(from: DeviceNormalizedPoint(x: 0.5, y: 0.9833), to: DeviceNormalizedPoint(x: 0.5, y: 0.5), durationMs: 320))
        let quick = DevicePreviewGeometry.command(start: .zero, end: CGPoint(x: 0, y: 200), durationSeconds: 0.001, container: size, media: nil, allowsSwipe: true)
        guard case .swipe(_, _, let quickMs)? = quick else { return XCTFail("expected swipe") }
        XCTAssertEqual(quickMs, DevicePreviewGeometry.minSwipeDurationMs)
        let slow = DevicePreviewGeometry.command(start: .zero, end: CGPoint(x: 0, y: 200), durationSeconds: 9, container: size, media: nil, allowsSwipe: true)
        guard case .swipe(_, _, let slowMs)? = slow else { return XCTFail("expected swipe") }
        XCTAssertEqual(slowMs, DevicePreviewGeometry.maxSwipeDurationMs)
        XCTAssertNil(DevicePreviewGeometry.command(start: .zero, end: CGPoint(x: 0, y: 200), durationSeconds: 0.3, container: size, media: nil, allowsSwipe: false))
    }

    func testPhysicalIosEndpointsBackoffAndActCommands() throws {
        XCTAssertEqual(PhysicalIosDeviceEndpoints.screenshotURL(httpBase: "https://h.example:3773/api/device-hub/", deviceId: "a b/c"),
                       "https://h.example:3773/api/device/physical-ios/a%20b%2Fc/screenshot")
        XCTAssertEqual(PhysicalIosDeviceEndpoints.actURL(httpBase: "http://10.0.0.2:3773", deviceId: "UDID", query: [("token", "x y&z"), ("empty", "")]),
                       "http://10.0.0.2:3773/api/device/physical-ios/UDID/act?token=x+y%26z")
        XCTAssertEqual([0, 1, 2, 3, 4, 5, 40].map { PhysicalIosDeviceEndpoints.retryDelayMs(consecutiveErrors: $0) },
                       [1_000, 1_000, 2_000, 4_000, 8_000, 10_000, 10_000])

        XCTAssertEqual(PhysicalIosActCommand(.button(.home)), .home)
        XCTAssertEqual(PhysicalIosActCommand(.button(.appSwitcher)), .swipe(x1: 0.5, y1: 0.98, x2: 0.5, y2: 0.55, durationMs: 450))
        XCTAssertNil(PhysicalIosActCommand(.button(.back)))
        XCTAssertNil(PhysicalIosActCommand(.button(.rotate)))
        XCTAssertEqual(PhysicalIosActCommand(.tap(DeviceNormalizedPoint(x: 0.25, y: 0.75))), .tap(x: 0.25, y: 0.75))

        let url = try XCTUnwrap(URL(string: "http://h/api/device/physical-ios/U/act"))
        let request = try PhysicalIosDeviceEndpoints.actRequest(url: url, command: .home, authToken: "tok")
        XCTAssertEqual(request.httpMethod, "POST")
        XCTAssertEqual(request.value(forHTTPHeaderField: "authorization"), "Bearer tok")
        let body = try XCTUnwrap(request.httpBody)
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: body) as? [String: [String: String]])
        XCTAssertEqual(json["command"], ["type": "button", "name": "home"])
        let noToken = try PhysicalIosDeviceEndpoints.actRequest(url: url, command: .tap(x: 0.5, y: 0.5), authToken: nil)
        XCTAssertNil(noToken.value(forHTTPHeaderField: "authorization"))
    }

    func testImageDimensionsFromPngAndJpegHeaders() throws {
        let png = DevicePreviewFixtures.png(width: 37, height: 81)
        let size = try XCTUnwrap(PhysicalIosDeviceEndpoints.imageDimensions(png))
        XCTAssertEqual(size.width, 37)
        XCTAssertEqual(size.height, 81)
        // SOI, APP0 (length 4), SOF0 with height 0x0500 and width 0x02D0.
        let jpeg = Data([0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x05, 0x00, 0x02, 0xD0, 0x03,
                         0x01, 0x22, 0x00, 0x02, 0x11, 0x01, 0x03, 0x11, 0x01, 0x00, 0x00])
        let jpegSize = try XCTUnwrap(PhysicalIosDeviceEndpoints.imageDimensions(jpeg))
        XCTAssertEqual(jpegSize.width, 720)
        XCTAssertEqual(jpegSize.height, 1280)
        XCTAssertNil(PhysicalIosDeviceEndpoints.imageDimensions(Data([1, 2, 3])))
    }

    func testHubWireTableAndDoubleTapHome() {
        XCTAssertEqual(DeviceHardwareButton.allCases.map { DeviceHubWire.buttonMessage($0, platform: .ios) }, ["home", nil, "app_switcher", nil])
        XCTAssertEqual(DeviceHardwareButton.allCases.map { DeviceHubWire.buttonMessage($0, platform: .android) }, ["home", "back", "recents", nil])
        XCTAssertEqual(DeviceHubWire.nextOrientation(after: "portrait"), "landscape_left")
        XCTAssertEqual(DeviceHubWire.nextOrientation(after: "landscape_right"), "portrait")

        var detector = HomeDoubleTapDetector()
        XCTAssertEqual(detector.resolve(.home, nowMs: 1_000), .home)
        XCTAssertEqual(detector.resolve(.home, nowMs: 1_399), .appSwitcher)
        XCTAssertEqual(detector.resolve(.home, nowMs: 1_500), .home, "the press after a double tap starts over")
        XCTAssertEqual(detector.resolve(.home, nowMs: 1_900), .home, "400 ms apart is two single presses")
        XCTAssertEqual(detector.resolve(.back, nowMs: 1_950), .back)
        XCTAssertEqual(detector.resolve(.home, nowMs: 1_960), .home, "another key in between resets the window")
    }

    func testToolVersionTextMatchesClientRuntime() {
        XCTAssertEqual(DeviceToolVersionText.labels(nil), ["Device tool versions have not been checked."])
        XCTAssertEqual(DeviceToolVersionText.policy(nil), "Versions have not been checked. Reconnect the host and check versions.")
        let current = DeviceToolVersions(
            hub: DeviceToolVersion(requiredVersion: "1.2.0", installedVersions: ["1.1.0", "1.2.0"], runningVersion: "1.2.0"),
            agent: DeviceToolVersion(requiredVersion: "", installedVersions: [], runningVersion: nil)
        )
        XCTAssertEqual(DeviceToolVersionText.labels(current), ["Device hub: installed 1.1.0, 1.2.0; required 1.2.0; running 1.2.0."])
        XCTAssertTrue(DeviceToolVersionText.policy(current).hasPrefix("Required tools are installed automatically"))
        let outdated = DeviceToolVersions(
            hub: DeviceToolVersion(requiredVersion: "1.3.0", installedVersions: ["1.2.0"], runningVersion: nil),
            agent: DeviceToolVersion(requiredVersion: "2.0.0", installedVersions: [], runningVersion: nil)
        )
        XCTAssertEqual(DeviceToolVersionText.labels(outdated), [
            "Device hub: installed 1.2.0; required 1.3.0.", "Agent tools: installed none; required 2.0.0.",
        ])
        XCTAssertTrue(DeviceToolVersionText.policy(outdated).hasPrefix("Update pending."))
        var snapshot = DeviceServiceSnapshot.preview
        snapshot.hosts[0] = DeviceHostRecord(id: "local", label: "mac-studio", tools: outdated, toolInspectionError: "ssh: timeout")
        let message = DeviceToolVersionText.dialogMessage(snapshot: snapshot, hostId: "local")
        XCTAssertTrue(message.hasPrefix(DeviceToolVersionText.ownership + "\n\nUpdate pending."))
        XCTAssertTrue(message.hasSuffix("Agent tools: installed none; required 2.0.0.\nssh: timeout"))
    }

    func testShakeDetectorNeedsTwoJoltsThenCoolsDown() {
        var detector = DeviceShakeDetector()
        XCTAssertFalse(detector.isShake(x: 0, y: 0, z: 1, timestampMs: 0), "gravity alone is not a jolt")
        XCTAssertFalse(detector.isShake(x: 2, y: 0, z: 0, timestampMs: 100))
        XCTAssertTrue(detector.isShake(x: 0, y: 2, z: 0, timestampMs: 300))
        XCTAssertFalse(detector.isShake(x: 2, y: 0, z: 0, timestampMs: 900), "cooldown")
        XCTAssertFalse(detector.isShake(x: 2, y: 0, z: 0, timestampMs: 1_400))
        XCTAssertFalse(detector.isShake(x: 2, y: 0, z: 0, timestampMs: 2_100), "jolts 700 ms apart are not one shake")
        XCTAssertTrue(detector.isShake(x: 2, y: 0, z: 0, timestampMs: 2_500))
    }

    func testUnconfiguredClientRefusesEveryCall() async {
        let client = UnconfiguredDevicePreviewClient()
        do {
            _ = try await client.loadSnapshot(threadId: "t")
            XCTFail("expected bridgeUnavailable")
        } catch {
            XCTAssertEqual(error as? DevicePreviewError, .bridgeUnavailable(operation: "loadSnapshot"))
        }
        do {
            try await client.send(.button(.home), deviceKey: "k")
            XCTFail("expected bridgeUnavailable")
        } catch {
            XCTAssertEqual(error as? DevicePreviewError, .bridgeUnavailable(operation: "send"))
        }
        let reading = await client.liveAccess()
        XCTAssertEqual(reading, .unavailable)
    }

    func testDevicePreviewSourcesPassNativeDesignGate() throws {
        let directory = NativeDesignGateTests.sourcesDirectory.appendingPathComponent("Features/DevicePreview", isDirectory: true)
        let files = try FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: nil).filter { $0.pathExtension == "swift" }
        XCTAssertEqual(files.count, 6)
        var violations: [String] = []
        for file in files {
            violations += try NativeDesignGateTests.violations(in: String(contentsOf: file, encoding: .utf8), path: file.lastPathComponent)
        }
        XCTAssertEqual(violations, [])
    }

    func testDisabledControlsAndMessagesKeepReadableContrast() {
        for palette in [GoatColorPalette.light, GoatColorPalette.dark] {
            // Disabled Home on the floating bar: iconMuted on the groupedCard circle inside the card.
            XCTAssertGreaterThanOrEqual(palette.iconMuted.contrastRatio(against: palette.groupedCard), 3.0)
            XCTAssertGreaterThanOrEqual(palette.iconMuted.contrastRatio(against: palette.card), 3.0)
            // Status text on the sheet and banner text on its fill.
            XCTAssertGreaterThanOrEqual(palette.foregroundMuted.contrastRatio(against: palette.sheet), 4.5)
            XCTAssertGreaterThanOrEqual(palette.foregroundMuted.contrastRatio(against: palette.groupedCard), 4.5)
            XCTAssertGreaterThanOrEqual(palette.foreground.contrastRatio(against: palette.card), 4.5)
        }
    }

    /// The frosted bar is the card tint over whatever the device shows. Worst cases: a black or a white picture
    /// (material blur ignored, as when a renderer skips it).
    @MainActor
    func testFrostedBarTintKeepsInkReadableOverAnyPicture() {
        func blend(_ top: GoatHexColor, over bottom: GoatHexColor, alpha: Double) -> GoatHexColor {
            func mix(_ a: UInt8, _ b: UInt8) -> UInt8 { UInt8((Double(a) * alpha + Double(b) * (1 - alpha)).rounded()) }
            return GoatHexColor(red: mix(top.red, bottom.red), green: mix(top.green, bottom.green), blue: mix(top.blue, bottom.blue))
        }
        let alpha = DevicePreviewFloatingBarStyle.frostedTintOpacity
        for (name, palette) in [("light", GoatColorPalette.light), ("dark", GoatColorPalette.dark)] {
            for backdrop in [GoatHexColor(hex: 0x000000), GoatHexColor(hex: 0xFFFFFF)] {
                let bar = blend(palette.card, over: backdrop, alpha: alpha)
                XCTAssertGreaterThanOrEqual(palette.foreground.contrastRatio(against: bar), 4.5, "\(name) title over \(backdrop.hexString)")
                XCTAssertGreaterThanOrEqual(palette.icon.contrastRatio(against: bar), 3.0, "\(name) icon over \(backdrop.hexString)")
            }
        }
    }
}
