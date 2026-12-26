import AVFoundation
import Foundation
import Observation
import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

public extension Notification.Name {
    /// Posted when any inline video enters fullscreen presentation so active audio previews pause immediately.
    static let goatMediaFullscreenVideoDidOpen = Notification.Name("si.goat.mobile.media.fullscreenVideoDidOpen")
    /// Posted when a fullscreen video finishes dismissing.
    static let goatMediaFullscreenVideoDidClose = Notification.Name("si.goat.mobile.media.fullscreenVideoDidClose")
}

/// Reference-counted coordinator mirroring RN `lib/videoAudioSession.ts:27-49`.
@Observable
@MainActor
public final class FileMediaPlaybackCoordinator {
    public static let shared = FileMediaPlaybackCoordinator()

    public private(set) var fullscreenVideoCount: Int = 0
    public var isFullscreenVideoOpen: Bool { fullscreenVideoCount > 0 }

    private let notificationCenter: NotificationCenter

    public init(notificationCenter: NotificationCenter = .default) {
        self.notificationCenter = notificationCenter
    }

    public func fullscreenVideoOpened() {
        fullscreenVideoCount += 1
        notificationCenter.post(name: .goatMediaFullscreenVideoDidOpen, object: self)
    }

    public func fullscreenVideoClosed() {
        fullscreenVideoCount = max(0, fullscreenVideoCount - 1)
        notificationCenter.post(name: .goatMediaFullscreenVideoDidClose, object: self)
    }
}

/// AVPlayer-backed audio playback controller matching RN `features/files/AudioFilePreview.tsx:25-99`.
@Observable
@MainActor
public final class FileAudioPreviewController {
    public nonisolated static let loadingMessage = "Loading file..."
    public nonisolated static let playbackErrorMessage =
        "This audio could not be played. Try again or save it to open in another app."

    public let player: AVPlayer = AVPlayer()
    public private(set) var isLoaded: Bool = false
    public private(set) var isPlaying: Bool = false
    public private(set) var playbackRequested: Bool = false
    public private(set) var currentTime: Double = 0
    public private(set) var duration: Double = 0
    public private(set) var didJustFinish: Bool = false
    public private(set) var hasPlayerError: Bool = false
    public private(set) var hasSeekError: Bool = false

    private let notificationCenter: NotificationCenter
    private let coordinator: FileMediaPlaybackCoordinator
    private var loadedURL: URL?
    private var seekGeneration: Int = 0
    private var itemStatusObservation: NSKeyValueObservation?
    private var timeControlObservation: NSKeyValueObservation?
    private var timeObserverToken: Any?
    private var notificationObservers: [any NSObjectProtocol] = []
    private var itemNotificationObservers: [any NSObjectProtocol] = []
    private var durationTask: Task<Void, Never>?

    public var showsError: Bool {
        hasPlayerError || hasSeekError
    }

    public var primaryButtonLabel: String {
        if playbackRequested || isPlaying {
            return "Pause"
        }
        return isLoaded ? "Play" : "Loading…"
    }

    public init(
        notificationCenter: NotificationCenter = .default,
        coordinator: FileMediaPlaybackCoordinator = .shared
    ) {
        self.notificationCenter = notificationCenter
        self.coordinator = coordinator
    }

    /// Snapshot-only convenience initializer for rendering populated states without touching AVPlayer I/O.
    internal convenience init(
        previewCurrentTime: Double,
        previewDuration: Double,
        isLoaded: Bool = true,
        isPlaying: Bool = false,
        hasError: Bool = false
    ) {
        self.init(notificationCenter: NotificationCenter(), coordinator: FileMediaPlaybackCoordinator())
        self.currentTime = previewCurrentTime
        self.duration = previewDuration
        self.isLoaded = isLoaded
        self.isPlaying = isPlaying
        self.playbackRequested = isPlaying
        self.hasPlayerError = hasError
    }

    /// RN `AudioFilePreview.tsx:11-14`.
    public nonisolated static func formatTimestamp(_ seconds: Double) -> String {
        let value = seconds.isFinite ? max(0, Int(floor(seconds))) : 0
        let minutes = value / 60
        let remainder = value % 60
        return "\(minutes):\(remainder < 10 ? "0" : "")\(remainder)"
    }

    public func load(url: URL?) {
        // Observers live from the first load to teardown; an initializer SwiftUI re-runs on every rebuild adds none.
        installGlobalObserversIfNeeded()
        guard url != loadedURL || (url != nil && player.currentItem == nil) else { return }
        loadedURL = url
        clearItemObservers()
        durationTask?.cancel()
        durationTask = nil
        pause()
        isLoaded = false
        currentTime = 0
        duration = 0
        didJustFinish = false
        hasPlayerError = false
        hasSeekError = false

        guard let url else {
            player.replaceCurrentItem(with: nil)
            return
        }

        let item = AVPlayerItem(url: url)
        player.replaceCurrentItem(with: item)
        attachObservers(for: item)
    }

    public func togglePlayPause() {
        if isPlaying || playbackRequested {
            pause()
            return
        }
        if coordinator.isFullscreenVideoOpen {
            pause()
            return
        }
        guard player.currentItem != nil, player.currentItem?.status != .failed else {
            hasPlayerError = true
            pause()
            return
        }

        hasSeekError = false
        hasPlayerError = false
        playbackRequested = true
        configureAudioSessionForPlayback()

        let shouldRestart = didJustFinish || (duration > 0 && currentTime >= duration)
        if shouldRestart {
            didJustFinish = false
            seekGeneration += 1
            let expectedGeneration = seekGeneration
            player.seek(to: .zero, toleranceBefore: .zero, toleranceAfter: .zero) { [weak self] finished in
                Task { @MainActor [weak self] in
                    guard let self, self.seekGeneration == expectedGeneration else { return }
                    guard self.playbackRequested, !self.coordinator.isFullscreenVideoOpen else { return }
                    if finished && self.player.currentItem?.status != .failed {
                        self.currentTime = 0
                        self.player.play()
                    } else {
                        self.hasSeekError = true
                        self.pause()
                    }
                }
            }
        } else {
            player.play()
        }
    }

    public func pause() {
        playbackRequested = false
        player.pause()
        isPlaying = false
    }

    public func seek(by delta: Double) {
        seek(to: currentTime + delta)
    }

    public func seek(to seconds: Double) {
        guard let item = player.currentItem, item.status != .failed else {
            hasSeekError = true
            return
        }
        let clamped: Double
        if duration > 0 && duration.isFinite {
            clamped = min(duration, max(0, seconds))
        } else {
            clamped = max(0, seconds)
        }
        hasSeekError = false
        didJustFinish = false
        seekGeneration += 1
        let expectedGeneration = seekGeneration
        let target = CMTime(seconds: clamped, preferredTimescale: 600)
        player.seek(to: target, toleranceBefore: .zero, toleranceAfter: .zero) { [weak self] finished in
            Task { @MainActor [weak self] in
                guard let self, self.seekGeneration == expectedGeneration else { return }
                if finished && self.player.currentItem?.status != .failed {
                    self.currentTime = clamped
                } else {
                    self.hasSeekError = true
                }
            }
        }
    }

    public func teardown() {
        pause()
        durationTask?.cancel()
        durationTask = nil
        clearItemObservers()
        if let timeObserverToken {
            player.removeTimeObserver(timeObserverToken)
            self.timeObserverToken = nil
        }
        timeControlObservation?.invalidate()
        timeControlObservation = nil
        for observer in notificationObservers {
            notificationCenter.removeObserver(observer)
        }
        notificationObservers.removeAll()
        player.replaceCurrentItem(with: nil)
    }

    /// True from the first load until teardown.
    var hasGlobalObservers: Bool { timeControlObservation != nil }

    private func installGlobalObserversIfNeeded() {
        guard timeControlObservation == nil else { return }
        timeControlObservation = player.observe(\.timeControlStatus, options: [.new]) { [weak self] _, _ in
            Task { @MainActor [weak self] in
                guard let self else { return }
                let status = self.player.timeControlStatus
                if status == .playing {
                    if !self.playbackRequested || self.coordinator.isFullscreenVideoOpen || self.hasPlayerError {
                        self.pause()
                    } else {
                        self.isPlaying = true
                    }
                } else if status == .paused {
                    self.isPlaying = false
                }
            }
        }

        timeObserverToken = player.addPeriodicTimeObserver(
            forInterval: CMTime(seconds: 0.25, preferredTimescale: 600),
            queue: .main
        ) { [weak self] time in
            let seconds = CMTimeGetSeconds(time)
            Task { @MainActor [weak self] in
                guard let self else { return }
                if seconds.isFinite {
                    self.currentTime = max(0, seconds)
                }
                if let item = self.player.currentItem {
                    let dur = CMTimeGetSeconds(item.duration)
                    if dur.isFinite && dur > 0 {
                        self.duration = dur
                    }
                }
            }
        }

        let fullscreenObserver = notificationCenter.addObserver(
            forName: .goatMediaFullscreenVideoDidOpen,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.pause()
            }
        }
        notificationObservers.append(fullscreenObserver)

        #if canImport(UIKit)
        let backgroundNames: [Notification.Name] = [
            UIApplication.willResignActiveNotification,
            UIApplication.didEnterBackgroundNotification,
        ]
        #elseif canImport(AppKit)
        let backgroundNames: [Notification.Name] = [
            NSApplication.willResignActiveNotification,
        ]
        #else
        let backgroundNames: [Notification.Name] = []
        #endif
        for name in backgroundNames {
            let observer = notificationCenter.addObserver(
                forName: name,
                object: nil,
                queue: .main
            ) { [weak self] _ in
                MainActor.assumeIsolated {
                    self?.pause()
                }
            }
            notificationObservers.append(observer)
        }
    }

    private func attachObservers(for item: AVPlayerItem) {
        itemStatusObservation = item.observe(\.status, options: [.initial, .new]) { [weak self] observedItem, _ in
            let status = observedItem.status
            let itemDuration = CMTimeGetSeconds(observedItem.duration)
            Task { @MainActor [weak self] in
                guard let self, self.player.currentItem === observedItem else { return }
                switch status {
                case .readyToPlay:
                    self.isLoaded = true
                    self.hasPlayerError = false
                    if itemDuration.isFinite && itemDuration > 0 {
                        self.duration = itemDuration
                    } else {
                        self.loadAssetDuration(for: observedItem)
                    }
                case .failed:
                    self.isLoaded = false
                    self.hasPlayerError = true
                    self.pause()
                case .unknown:
                    break
                @unknown default:
                    break
                }
            }
        }

        let ended = NotificationCenter.default.addObserver(
            forName: .AVPlayerItemDidPlayToEndTime,
            object: item,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor [weak self] in
                guard let self else { return }
                self.didJustFinish = true
                if self.duration > 0 {
                    self.currentTime = self.duration
                }
                self.pause()
            }
        }
        let failed = NotificationCenter.default.addObserver(
            forName: .AVPlayerItemFailedToPlayToEndTime,
            object: item,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor [weak self] in
                guard let self else { return }
                self.hasPlayerError = true
                self.pause()
            }
        }
        itemNotificationObservers = [ended, failed]
    }

    private func loadAssetDuration(for item: AVPlayerItem) {
        durationTask?.cancel()
        durationTask = Task { [weak self] in
            guard let loaded = try? await item.asset.load(.duration) else { return }
            let seconds = CMTimeGetSeconds(loaded)
            guard !Task.isCancelled, seconds.isFinite, seconds > 0 else { return }
            self?.duration = seconds
        }
    }

    private func clearItemObservers() {
        itemStatusObservation?.invalidate()
        itemStatusObservation = nil
        for observer in itemNotificationObservers {
            NotificationCenter.default.removeObserver(observer)
        }
        itemNotificationObservers.removeAll()
    }

    private func configureAudioSessionForPlayback() {
        #if os(iOS)
        let session = AVAudioSession.sharedInstance()
        try? session.setCategory(.playback, mode: .default)
        try? session.setActive(true)
        #endif
    }
}

/// RN `features/files/AudioFilePreview.tsx:25-99`: audio preview with play/pause and +/-15s controls,
/// no scrubber, loading copy `"Loading file..."`, background/fullscreen pause, and RN audio error copy.
public struct FileAudioPreview: View {
    @Environment(\.locale) private var locale
    @Environment(\.goatPalette) private var palette
    @Environment(\.scenePhase) private var scenePhase

    public let url: URL?
    public let onRetry: () -> Void
    @State private var controller: FileAudioPreviewController
    private let managesLifecycle: Bool

    public init(url: URL?, onRetry: @escaping () -> Void) {
        self.url = url
        self.onRetry = onRetry
        self._controller = State(initialValue: FileAudioPreviewController())
        self.managesLifecycle = true
    }

    internal init(
        url: URL?,
        controller: FileAudioPreviewController,
        onRetry: @escaping () -> Void
    ) {
        self.url = url
        self.onRetry = onRetry
        self._controller = State(initialValue: controller)
        self.managesLifecycle = false
    }

    public var body: some View {
        Group {
            if url == nil {
                VStack(spacing: 12) {
                    ProgressView()
                        .tint(palette.primary.color)
                    Text(GoatL10n.sourceText("Loading file...", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .accessibilityElement(children: .combine)
                .accessibilityLabel(GoatL10n.sourceText("Loading file...", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            } else {
                VStack(spacing: 20) {
                    Text(
                        "\(FileAudioPreviewController.formatTimestamp(controller.currentTime)) / \(FileAudioPreviewController.formatTimestamp(controller.duration))"
                    )
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()

                    HStack(spacing: 16) {
                        seekButton(
                            label: "−15s",
                            accessibilityLabel: GoatL10n.sourceText("Back 15 seconds", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)),
                            delta: -15
                        )
                        GoatSecondaryButton(
                            controller.isPlaying || controller.playbackRequested ? GoatL10n.sourceText("Pause", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) : (controller.isLoaded ? GoatL10n.sourceText("Play", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) : GoatL10n.sourceText("Loading…", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))),
                            isDisabled: !controller.isLoaded && !controller.playbackRequested
                        ) {
                            controller.togglePlayPause()
                        }
                        seekButton(
                            label: "+15s",
                            accessibilityLabel: GoatL10n.sourceText("Forward 15 seconds", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)),
                            delta: 15
                        )
                    }

                    if controller.showsError {
                        VStack(spacing: 12) {
                            Text(GoatL10n.sourceText("This audio could not be played. Try again or save it to open in another app.", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                                .font(GoatTokens.Typography.body)
                                .foregroundStyle(palette.foreground.color)
                                .multilineTextAlignment(.center)
                                .frame(maxWidth: 320)
                            GoatSecondaryButton(GoatL10n.sourceText("Try again", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))) {
                                onRetry()
                            }
                        }
                    }
                }
            }
        }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(palette.sheet.color)
        .onAppear {
            if managesLifecycle {
                controller.load(url: url)
            }
        }
        .onChange(of: url) { _, newURL in
            if managesLifecycle {
                controller.load(url: newURL)
            }
        }
        .onChange(of: scenePhase) { _, newPhase in
            if newPhase != .active {
                controller.pause()
            }
        }
        .onDisappear {
            if managesLifecycle {
                controller.teardown()
            }
        }
    }

    private func seekButton(label: String, accessibilityLabel: String, delta: Double) -> some View {
        Button {
            controller.seek(by: delta)
        } label: {
            Text(label)
                .font(GoatTokens.Typography.pill)
                .foregroundStyle(
                    controller.isLoaded ? palette.foreground.color : palette.iconMuted.color
                )
                .goatTabularDigits()
                .padding(.horizontal, 10)
                .goatMinTouchTarget()
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .disabled(!controller.isLoaded)
        .accessibilityLabel(accessibilityLabel)
    }
}
