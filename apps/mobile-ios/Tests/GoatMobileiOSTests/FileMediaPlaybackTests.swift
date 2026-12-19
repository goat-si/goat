import AVFoundation
import CoreGraphics
import CoreMedia
import CoreVideo
import Foundation
import XCTest
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif
@testable import GoatMobileiOSCore

@MainActor
final class FileMediaPlaybackTests: XCTestCase {
    private var tempDirectory: URL!

    override func setUp() async throws {
        try await super.setUp()
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-media-tests-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        tempDirectory = dir
    }

    override func tearDown() async throws {
        if let tempDirectory {
            try? FileManager.default.removeItem(at: tempDirectory)
        }
        try await super.tearDown()
    }

    // MARK: - Fixture Generators (< 100 KB each)

    /// Generates a valid 8 kHz 8-bit mono PCM WAV file (~32 KB for 4 s) with a 440 Hz tone.
    private func makeAudioFixture(durationSeconds: Int = 4) throws -> URL {
        let sampleRate: UInt32 = 8_000
        let sampleCount = Int(sampleRate) * durationSeconds
        let dataSize = UInt32(sampleCount)
        let riffSize = UInt32(36) + dataSize

        var data = Data()
        data.append(contentsOf: "RIFF".utf8)
        appendLE(&data, riffSize)
        data.append(contentsOf: "WAVE".utf8)
        data.append(contentsOf: "fmt ".utf8)
        appendLE(&data, UInt32(16)) // PCM fmt chunk size
        appendLE(&data, UInt16(1)) // PCM format
        appendLE(&data, UInt16(1)) // mono
        appendLE(&data, sampleRate)
        appendLE(&data, sampleRate) // byte rate (8-bit mono)
        appendLE(&data, UInt16(1)) // block align
        appendLE(&data, UInt16(8)) // bits per sample
        data.append(contentsOf: "data".utf8)
        appendLE(&data, dataSize)

        var pcm = Data(capacity: sampleCount)
        for i in 0..<sampleCount {
            let phase = 2.0 * Double.pi * 440.0 * Double(i) / Double(sampleRate)
            let sample = UInt8(clamping: Int(128.0 + 40.0 * sin(phase)))
            pcm.append(sample)
        }
        data.append(pcm)
        XCTAssertLessThan(data.count, 100_000)

        let url = tempDirectory.appendingPathComponent("fixture-\(UUID().uuidString).wav")
        try data.write(to: url)
        return url
    }

    /// Generates a valid H.264 MP4 fixture (< 100 KB) using AVAssetWriter.
    private func makeVideoFixture(durationSeconds: Int = 3, fps: Int32 = 10) async throws -> URL {
        let url = tempDirectory.appendingPathComponent("fixture-\(UUID().uuidString).mp4")
        let width = 64
        let height = 64
        let writer = try AVAssetWriter(outputURL: url, fileType: .mp4)
        let settings: [String: Any] = [
            AVVideoCodecKey: AVVideoCodecType.h264,
            AVVideoWidthKey: width,
            AVVideoHeightKey: height,
        ]
        let input = AVAssetWriterInput(mediaType: .video, outputSettings: settings)
        input.expectsMediaDataInRealTime = false
        let attrs: [String: Any] = [
            kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA,
            kCVPixelBufferWidthKey as String: width,
            kCVPixelBufferHeightKey as String: height,
        ]
        let adaptor = AVAssetWriterInputPixelBufferAdaptor(
            assetWriterInput: input,
            sourcePixelBufferAttributes: attrs
        )
        XCTAssertTrue(writer.canAdd(input))
        writer.add(input)
        XCTAssertTrue(writer.startWriting())
        writer.startSession(atSourceTime: .zero)

        let totalFrames = durationSeconds * Int(fps)
        for frame in 0..<totalFrames {
            while !input.isReadyForMoreMediaData {
                await yieldBriefly()
            }
            var pixelBuffer: CVPixelBuffer?
            let status = CVPixelBufferCreate(
                kCFAllocatorDefault,
                width,
                height,
                kCVPixelFormatType_32BGRA,
                attrs as CFDictionary,
                &pixelBuffer
            )
            XCTAssertEqual(status, kCVReturnSuccess)
            let buffer = try XCTUnwrap(pixelBuffer)
            CVPixelBufferLockBaseAddress(buffer, [])
            if let base = CVPixelBufferGetBaseAddress(buffer) {
                let bytesPerRow = CVPixelBufferGetBytesPerRow(buffer)
                memset(base, Int32(40 + (frame * 5) % 180), bytesPerRow * height)
            }
            CVPixelBufferUnlockBaseAddress(buffer, [])
            let pts = CMTime(value: CMTimeValue(frame), timescale: fps)
            XCTAssertTrue(adaptor.append(buffer, withPresentationTime: pts))
        }
        input.markAsFinished()
        await writer.finishWriting()
        XCTAssertEqual(writer.status, .completed)

        let size = try XCTUnwrap(FileManager.default.attributesOfItem(atPath: url.path)[.size] as? Int)
        XCTAssertGreaterThan(size, 0)
        XCTAssertLessThan(size, 100_000)
        return url
    }

    private func appendLE<T: FixedWidthInteger>(_ data: inout Data, _ value: T) {
        var little = value.littleEndian
        withUnsafeBytes(of: &little) { data.append(contentsOf: $0) }
    }

    private func yieldBriefly() async {
        await withCheckedContinuation { continuation in
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.02) {
                continuation.resume()
            }
        }
    }

    private func waitUntil(
        timeout: TimeInterval = 5.0,
        condition: @MainActor () -> Bool
    ) async -> Bool {
        let deadline = Date(timeIntervalSinceNow: timeout)
        while Date() < deadline {
            if condition() { return true }
            await yieldBriefly()
        }
        return condition()
    }

    private struct FakeResolveError: LocalizedError {
        var errorDescription: String? { "Expired asset URL" }
    }

    // MARK: - Audio Preview Lifecycle Tests

    func testAudioTimestampFormattingAndCopyMatchRN() {
        XCTAssertEqual(FileAudioPreviewController.formatTimestamp(0), "0:00")
        XCTAssertEqual(FileAudioPreviewController.formatTimestamp(5.9), "0:05")
        XCTAssertEqual(FileAudioPreviewController.formatTimestamp(65), "1:05")
        XCTAssertEqual(FileAudioPreviewController.formatTimestamp(-4), "0:00")
        XCTAssertEqual(FileAudioPreviewController.formatTimestamp(.nan), "0:00")
        XCTAssertEqual(FileAudioPreviewController.formatTimestamp(.infinity), "0:00")
        XCTAssertEqual(FileAudioPreviewController.loadingMessage, "Loading file...")
        XCTAssertEqual(
            FileAudioPreviewController.playbackErrorMessage,
            "This audio could not be played. Try again or save it to open in another app."
        )
    }

    func testAudioLoadsFixturePlaysPausesAndSeeks() async throws {
        let url = try makeAudioFixture(durationSeconds: 4)
        let center = NotificationCenter()
        let coordinator = FileMediaPlaybackCoordinator(notificationCenter: center)
        let controller = FileAudioPreviewController(notificationCenter: center, coordinator: coordinator)
        defer { controller.teardown() }

        XCTAssertEqual(controller.primaryButtonLabel, "Loading…")
        controller.load(url: url)

        let loaded = await waitUntil { controller.isLoaded && controller.duration >= 3.5 }
        XCTAssertTrue(loaded)
        XCTAssertEqual(controller.primaryButtonLabel, "Play")
        XCTAssertFalse(controller.showsError)

        controller.togglePlayPause()
        XCTAssertTrue(controller.playbackRequested)
        XCTAssertEqual(controller.primaryButtonLabel, "Pause")

        controller.seek(to: 2.0)
        let sought = await waitUntil { abs(controller.currentTime - 2.0) < 0.5 }
        XCTAssertTrue(sought)

        // Back 15s clamps to 0; forward 15s clamps to duration
        controller.seek(by: -15)
        let clampedZero = await waitUntil { controller.currentTime < 0.5 }
        XCTAssertTrue(clampedZero)

        controller.seek(by: 15)
        let clampedEnd = await waitUntil { controller.currentTime >= controller.duration - 0.5 }
        XCTAssertTrue(clampedEnd)

        controller.togglePlayPause()
        XCTAssertFalse(controller.playbackRequested)
        XCTAssertEqual(controller.player.timeControlStatus, .paused)
    }

    func testAudioPausesOnBackgroundAndWhenFullscreenVideoOpens() async throws {
        let url = try makeAudioFixture(durationSeconds: 4)
        let center = NotificationCenter()
        let coordinator = FileMediaPlaybackCoordinator(notificationCenter: center)
        let controller = FileAudioPreviewController(notificationCenter: center, coordinator: coordinator)
        defer { controller.teardown() }

        controller.load(url: url)
        let loaded = await waitUntil { controller.isLoaded }
        XCTAssertTrue(loaded)

        // Background notification pauses playback
        controller.togglePlayPause()
        XCTAssertTrue(controller.playbackRequested)
        #if canImport(UIKit)
        center.post(name: UIApplication.didEnterBackgroundNotification, object: nil)
        #elseif canImport(AppKit)
        center.post(name: NSApplication.willResignActiveNotification, object: nil)
        #endif
        let pausedOnBg = await waitUntil { !controller.playbackRequested && controller.player.timeControlStatus == .paused }
        XCTAssertTrue(pausedOnBg)

        // Fullscreen video signal pauses playback
        controller.togglePlayPause()
        XCTAssertTrue(controller.playbackRequested)
        coordinator.fullscreenVideoOpened()
        XCTAssertTrue(coordinator.isFullscreenVideoOpen)
        let pausedOnFS = await waitUntil { !controller.playbackRequested && controller.player.timeControlStatus == .paused }
        XCTAssertTrue(pausedOnFS)
        coordinator.fullscreenVideoClosed()
        XCTAssertFalse(coordinator.isFullscreenVideoOpen)
    }

    func testAudioInvalidFileAndSeekErrorExposeDistinctErrorState() async throws {
        let badURL = tempDirectory.appendingPathComponent("corrupt.wav")
        try Data("not-a-valid-audio-stream".utf8).write(to: badURL)

        let center = NotificationCenter()
        let controller = FileAudioPreviewController(
            notificationCenter: center,
            coordinator: FileMediaPlaybackCoordinator(notificationCenter: center)
        )
        defer { controller.teardown() }

        // Seek without a loaded item triggers seek error
        controller.seek(to: 10)
        XCTAssertTrue(controller.hasSeekError)
        XCTAssertTrue(controller.showsError)

        // Loading corrupt audio triggers player item error
        controller.load(url: badURL)
        let failed = await waitUntil { controller.hasPlayerError && controller.showsError }
        XCTAssertTrue(failed)
    }

    // MARK: - Video Preview Lifecycle Tests

    func testVideoPosterExtractsFirstFrameAndAspectBeforePlayback() async throws {
        let url = try await makeVideoFixture()
        let poster = FileVideoPoster()
        await poster.load(resolveURL: { url })
        let image = try XCTUnwrap(poster.image)
        XCTAssertEqual(image.width, 64)
        XCTAssertEqual(image.height, 64)
        XCTAssertEqual(poster.aspectRatio, 1, accuracy: 0.001)
    }

    func testVideoAspectRatioAndMaxWidthMatchRN() {
        XCTAssertEqual(FileVideoPlaybackController.clampVideoAspectRatio(nil), 16.0 / 9.0, accuracy: 0.001)
        XCTAssertEqual(FileVideoPlaybackController.clampVideoAspectRatio(0.1), 9.0 / 16.0, accuracy: 0.001)
        XCTAssertEqual(FileVideoPlaybackController.clampVideoAspectRatio(3.0), 16.0 / 9.0, accuracy: 0.001)
        XCTAssertEqual(FileVideoPlaybackController.resolveInlineVideoMaxWidth(aspectRatio: 16.0 / 9.0), 480, accuracy: 0.5)
        XCTAssertEqual(FileVideoPlaybackController.resolveInlineVideoMaxWidth(aspectRatio: 1.0), 360, accuracy: 0.5)
    }

    func testVideoStartsAsPosterAndReResolvesURLOnPlay() async throws {
        let videoURL = try await makeVideoFixture(durationSeconds: 3)
        let center = NotificationCenter()
        let coordinator = FileMediaPlaybackCoordinator(notificationCenter: center)
        let controller = FileVideoPlaybackController(
            resolveURL: { videoURL },
            notificationCenter: center,
            coordinator: coordinator
        )
        defer { controller.teardown() }

        XCTAssertEqual(controller.phase, .poster)
        XCTAssertEqual(controller.resolveCount, 0)

        await controller.startPlayback()
        let ready = await waitUntil { controller.phase == .ready }
        XCTAssertTrue(ready)
        XCTAssertEqual(controller.resolveCount, 1)
        XCTAssertEqual(controller.resolvedURL, videoURL)
    }

    func testVideoAutomaticRetryOnceOnResolveFailureAndManualRetry() async throws {
        let videoURL = try await makeVideoFixture(durationSeconds: 2)
        var attempts = 0
        let controller = FileVideoPlaybackController(
            resolveURL: {
                attempts += 1
                if attempts == 1 { throw FakeResolveError() }
                return videoURL
            }
        )
        defer { controller.teardown() }

        await controller.startPlayback()
        let recovered = await waitUntil { controller.phase == .ready }
        XCTAssertTrue(recovered)
        XCTAssertEqual(controller.resolveCount, 2)
        XCTAssertTrue(controller.automaticRetryUsed)

        // When both initial and single automatic retry fail, stay in .failed until manualRetry
        var failAttempts = 0
        let failingController = FileVideoPlaybackController(
            resolveURL: {
                failAttempts += 1
                if failAttempts <= 2 { throw FakeResolveError() }
                return videoURL
            }
        )
        defer { failingController.teardown() }

        await failingController.startPlayback()
        let didFail = await waitUntil { failingController.phase == .failed }
        XCTAssertTrue(didFail)
        XCTAssertEqual(failingController.resolveCount, 2)

        await failingController.manualRetry()
        let didRecover = await waitUntil { failingController.phase == .ready }
        XCTAssertTrue(didRecover)
        XCTAssertEqual(failingController.resolveCount, 3)
    }

    func testVideoAutomaticRetryRestoresPositionAndVolumeAfterFailure() async throws {
        let videoURL = try await makeVideoFixture(durationSeconds: 3)
        let controller = FileVideoPlaybackController(resolveURL: { videoURL })
        defer { controller.teardown() }

        await controller.startPlayback()
        let initiallyReady = await waitUntil { controller.phase == .ready }
        XCTAssertTrue(initiallyReady)

        // Seek to 1.5s and customize volume/mute before failure
        let target = CMTime(seconds: 1.5, preferredTimescale: 600)
        await controller.player.seek(to: target, toleranceBefore: .zero, toleranceAfter: .zero)
        controller.player.volume = 0.5
        controller.player.isMuted = true

        // Simulate failure -> automatic single retry re-resolves URL and restores position
        await controller.handlePlaybackFailure()
        let restored = await waitUntil {
            controller.phase == .ready
                && controller.resolveCount == 2
                && controller.pendingRestore == nil
        }
        XCTAssertTrue(restored)

        let restoredSeconds = CMTimeGetSeconds(controller.player.currentTime())
        XCTAssertGreaterThanOrEqual(restoredSeconds, 1.1)
        XCTAssertLessThanOrEqual(restoredSeconds, 2.2)
        XCTAssertEqual(controller.player.volume, 0.5, accuracy: 0.05)
        XCTAssertTrue(controller.player.isMuted)
        XCTAssertTrue(controller.automaticRetryUsed)
    }

    func testVideoFullscreenSignalsCoordinatorToPauseAudio() async throws {
        let audioURL = try makeAudioFixture(durationSeconds: 4)
        let center = NotificationCenter()
        let coordinator = FileMediaPlaybackCoordinator(notificationCenter: center)
        let audio = FileAudioPreviewController(notificationCenter: center, coordinator: coordinator)
        let video = FileVideoPlaybackController(
            resolveURL: { audioURL },
            notificationCenter: center,
            coordinator: coordinator
        )
        defer {
            audio.teardown()
            video.teardown()
        }

        audio.load(url: audioURL)
        let loaded = await waitUntil { audio.isLoaded }
        XCTAssertTrue(loaded)
        audio.togglePlayPause()
        XCTAssertTrue(audio.playbackRequested)

        video.didEnterFullscreen()
        XCTAssertTrue(video.isFullscreen)
        XCTAssertTrue(coordinator.isFullscreenVideoOpen)
        let paused = await waitUntil { !audio.playbackRequested && audio.player.timeControlStatus == .paused }
        XCTAssertTrue(paused)

        video.didExitFullscreen()
        XCTAssertFalse(video.isFullscreen)
        XCTAssertFalse(coordinator.isFullscreenVideoOpen)
    }

    // MARK: Review P1/P2: observers live from the first load to teardown, not from an initializer SwiftUI re-runs.

    func testAudioControllerHoldsObserversOnlyBetweenLoadAndTeardown() {
        let controller = FileAudioPreviewController(notificationCenter: NotificationCenter(), coordinator: FileMediaPlaybackCoordinator())
        XCTAssertFalse(controller.hasGlobalObservers, "a controller SwiftUI builds and drops registers nothing")
        let url = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("missing.wav")
        controller.load(url: url)
        XCTAssertTrue(controller.hasGlobalObservers)
        controller.teardown()
        XCTAssertFalse(controller.hasGlobalObservers)
        controller.load(url: url)
        XCTAssertTrue(controller.hasGlobalObservers, "a view that appears again gets its observers back")
        controller.teardown()
    }

    func testVideoControllerHoldsObserversOnlyBetweenPlayAndTeardownAndReturnsToThePoster() async {
        let url = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("missing.mp4")
        let controller = FileVideoPlaybackController(
            resolveURL: { url }, notificationCenter: NotificationCenter(), coordinator: FileMediaPlaybackCoordinator()
        )
        XCTAssertFalse(controller.hasGlobalObservers)
        await controller.startPlayback()
        XCTAssertTrue(controller.hasGlobalObservers)
        controller.teardown()
        XCTAssertFalse(controller.hasGlobalObservers)
        XCTAssertEqual(controller.phase, .poster)
    }
}

