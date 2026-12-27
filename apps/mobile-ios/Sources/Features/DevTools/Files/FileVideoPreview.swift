import AVFoundation
import AVKit
import Foundation
import Observation
import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Playback controller matching RN `components/MediaVideoPlayer.tsx:85-156` & `lib/useMediaVideoPlayback.ts`:
/// re-resolves playback URL on play, performs one automatic retry on failure, restores position/audio state
/// after retry, pauses on background (when not fullscreen) or while sharing, and notifies fullscreen state.
@Observable
@MainActor
public final class FileVideoPlaybackController {
    public enum Phase: Equatable, Sendable {
        case poster
        case loading
        case ready
        case failed
    }

    public struct PlaybackSnapshot: Sendable, Equatable {
        public let currentTime: Double
        public let wasPlaying: Bool
        public let volume: Float
        public let isMuted: Bool
        public let playbackRate: Float
    }

    private nonisolated static let minAspectRatio: Double = 9.0 / 16.0
    private nonisolated static let maxAspectRatio: Double = 16.0 / 9.0
    private nonisolated static let defaultAspectRatio: Double = 16.0 / 9.0
    private nonisolated static let maxInlineWidth: Double = 480.0
    private nonisolated static let maxInlineHeight: Double = 360.0

    public let player: AVPlayer = AVPlayer()
    public private(set) var phase: Phase = .poster
    public private(set) var resolveCount: Int = 0
    public private(set) var automaticRetryUsed: Bool = false
    public private(set) var pendingRestore: PlaybackSnapshot?
    public private(set) var resolvedURL: URL?
    public private(set) var isFullscreen: Bool = false
    public private(set) var aspectRatio: Double = 16.0 / 9.0

    private let resolveURL: () async throws -> URL
    private let notificationCenter: NotificationCenter
    private let coordinator: FileMediaPlaybackCoordinator
    private var lastKnownPlaying: Bool = true
    private var externallyPaused: Bool = false
    private var loadGeneration: Int = 0
    private var itemStatusObservation: NSKeyValueObservation?
    private var timeControlObservation: NSKeyValueObservation?
    private var notificationObservers: [any NSObjectProtocol] = []
    private var itemNotificationObservers: [any NSObjectProtocol] = []

    public init(
        resolveURL: @escaping () async throws -> URL,
        notificationCenter: NotificationCenter = .default,
        coordinator: FileMediaPlaybackCoordinator = .shared
    ) {
        self.resolveURL = resolveURL
        self.notificationCenter = notificationCenter
        self.coordinator = coordinator
    }

    /// RN `MediaVideoPlayer.tsx:222-227`.
    public nonisolated static func clampVideoAspectRatio(_ ratio: Double?) -> Double {
        guard let ratio, ratio.isFinite, ratio > 0 else {
            return defaultAspectRatio
        }
        return min(maxAspectRatio, max(minAspectRatio, ratio))
    }

    /// RN `MediaVideoPlayer.tsx:229-231`.
    public nonisolated static func resolveInlineVideoMaxWidth(aspectRatio: Double) -> Double {
        min(maxInlineWidth, (maxInlineHeight * aspectRatio).rounded())
    }

    public func startPlayback() async {
        lastKnownPlaying = true
        automaticRetryUsed = false
        pendingRestore = nil
        phase = .loading
        await loadFromResolver()
    }

    public func handlePlaybackFailure() async {
        rememberPlayback()
        player.pause()
        if !automaticRetryUsed {
            automaticRetryUsed = true
            phase = .loading
            await loadFromResolver()
        } else {
            phase = .failed
        }
    }

    public func manualRetry() async {
        rememberPlayback()
        phase = .loading
        await loadFromResolver()
    }

    public func pause() {
        player.pause()
    }

    public func setExternallyPaused(_ paused: Bool) {
        externallyPaused = paused
        if paused && !isFullscreen {
            player.pause()
        }
    }

    public func didEnterFullscreen() {
        guard !isFullscreen else { return }
        isFullscreen = true
        coordinator.fullscreenVideoOpened()
    }

    public func didExitFullscreen() {
        guard isFullscreen else { return }
        isFullscreen = false
        coordinator.fullscreenVideoClosed()
        if externallyPaused {
            player.pause()
        }
    }

    public func teardown() {
        loadGeneration += 1
        if isFullscreen {
            isFullscreen = false
            coordinator.fullscreenVideoClosed()
        }
        player.pause()
        clearItemObservers()
        timeControlObservation?.invalidate()
        timeControlObservation = nil
        for observer in notificationObservers {
            notificationCenter.removeObserver(observer)
        }
        notificationObservers.removeAll()
        player.replaceCurrentItem(with: nil)
        // RN remounts with the poster; a reappearing view starts there, not on an emptied player.
        phase = .poster
    }

    private func rememberPlayback() {
        guard pendingRestore == nil else { return }
        let seconds = CMTimeGetSeconds(player.currentTime())
        let rate = player.rate
        pendingRestore = PlaybackSnapshot(
            currentTime: seconds.isFinite && seconds >= 0 ? seconds : 0,
            wasPlaying: lastKnownPlaying,
            volume: player.volume.isFinite ? player.volume : 1,
            isMuted: player.isMuted,
            playbackRate: rate.isFinite && rate > 0 ? rate : 1
        )
    }

    private func loadFromResolver() async {
        // Observers live from the first load to teardown; an initializer SwiftUI re-runs on every rebuild adds none.
        installGlobalObserversIfNeeded()
        loadGeneration += 1
        let expectedGeneration = loadGeneration
        resolveCount += 1

        let url: URL
        do {
            url = try await resolveURL()
        } catch {
            guard loadGeneration == expectedGeneration, !Task.isCancelled else { return }
            if !automaticRetryUsed {
                automaticRetryUsed = true
                await loadFromResolver()
            } else {
                phase = .failed
            }
            return
        }

        guard loadGeneration == expectedGeneration, !Task.isCancelled else { return }
        resolvedURL = url
        clearItemObservers()
        player.pause()
        let item = AVPlayerItem(url: url)
        player.replaceCurrentItem(with: item)
        attachObservers(for: item, generation: expectedGeneration)
    }

    private func attachObservers(for item: AVPlayerItem, generation: Int) {
        itemStatusObservation = item.observe(\.status, options: [.initial, .new]) { [weak self] observedItem, _ in
            let status = observedItem.status
            Task { @MainActor [weak self] in
                guard let self, self.loadGeneration == generation, self.player.currentItem === observedItem else {
                    return
                }
                switch status {
                case .readyToPlay:
                    self.handleItemReady(observedItem, generation: generation)
                case .failed:
                    await self.handlePlaybackFailure()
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
                guard let self, self.loadGeneration == generation else { return }
                self.player.pause()
                self.lastKnownPlaying = false
            }
        }
        let failed = NotificationCenter.default.addObserver(
            forName: .AVPlayerItemFailedToPlayToEndTime,
            object: item,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor [weak self] in
                guard let self, self.loadGeneration == generation else { return }
                await self.handlePlaybackFailure()
            }
        }
        itemNotificationObservers = [ended, failed]
    }

    private func handleItemReady(_ item: AVPlayerItem, generation: Int) {
        let size = item.presentationSize
        if size.width > 0 && size.height > 0 {
            aspectRatio = Self.clampVideoAspectRatio(Double(size.width / size.height))
        }

        if let restore = pendingRestore {
            player.volume = restore.volume
            player.isMuted = restore.isMuted
            let target = CMTime(seconds: restore.currentTime, preferredTimescale: 600)
            player.seek(to: target, toleranceBefore: .zero, toleranceAfter: .zero) { [weak self] _ in
                Task { @MainActor [weak self] in
                    guard let self, self.loadGeneration == generation else { return }
                    self.pendingRestore = nil
                    self.phase = .ready
                    if restore.wasPlaying && !self.externallyPaused {
                        if restore.playbackRate != 1 {
                            self.player.playImmediately(atRate: restore.playbackRate)
                        } else {
                            self.player.play()
                        }
                    }
                }
            }
        } else {
            phase = .ready
            if lastKnownPlaying && !externallyPaused {
                player.play()
            }
        }
    }

    /// True from the first load until teardown.
    var hasGlobalObservers: Bool { timeControlObservation != nil }

    private func installGlobalObserversIfNeeded() {
        guard timeControlObservation == nil else { return }
        timeControlObservation = player.observe(\.timeControlStatus, options: [.new]) { [weak self] _, _ in
            Task { @MainActor [weak self] in
                guard let self else { return }
                let status = self.player.timeControlStatus
                if self.phase != .failed && self.pendingRestore == nil {
                    if status == .playing {
                        self.lastKnownPlaying = true
                    } else if status == .paused {
                        self.lastKnownPlaying = false
                    }
                }
            }
        }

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
                    guard let self, !self.isFullscreen else { return }
                    self.player.pause()
                }
            }
            notificationObservers.append(observer)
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
}

/// RN `features/files/WorkspaceFileVideoPreview.tsx` & `components/MediaVideoPlayer.tsx:85-156,246-327`:
/// poster with play button, AVKit playback, URL re-resolution on play, one automatic retry with position
/// restoration, and long-press media actions menu.
public struct FileVideoPreview: View {
    @Environment(\.locale) private var locale
    @Environment(\.goatPalette) private var palette
    @Environment(\.scenePhase) private var scenePhase

    public let name: String
    public let resolveURL: () async throws -> URL
    public let actions: FileMediaActionsModel?
    @State private var controller: FileVideoPlaybackController
    @State private var poster = FileVideoPoster()

    public init(
        name: String,
        resolveURL: @escaping () async throws -> URL,
        actions: FileMediaActionsModel?
    ) {
        self.name = name
        self.resolveURL = resolveURL
        self.actions = actions
        self._controller = State(initialValue: FileVideoPlaybackController(resolveURL: resolveURL))
    }

    internal init(
        name: String,
        resolveURL: @escaping () async throws -> URL,
        actions: FileMediaActionsModel?,
        controller: FileVideoPlaybackController
    ) {
        self.name = name
        self.resolveURL = resolveURL
        self.actions = actions
        self._controller = State(initialValue: controller)
    }

    public var body: some View {
        let ratio = controller.phase == .poster ? poster.aspectRatio : controller.aspectRatio
        let maxWidth = CGFloat(FileVideoPlaybackController.resolveInlineVideoMaxWidth(aspectRatio: ratio))

        VStack {
            videoCard
                .frame(maxWidth: maxWidth)
                .aspectRatio(CGFloat(ratio), contentMode: .fit)
                .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                        .strokeBorder(palette.border.color.opacity(0.6), lineWidth: GoatTokens.Layout.hairlineWidth)
                )
        }
        .padding(16)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(palette.sheet.color)
        .task { await poster.load(resolveURL: resolveURL) }
        .onChange(of: scenePhase) { _, newPhase in
            if newPhase != .active && !controller.isFullscreen {
                controller.pause()
            }
        }
        .onChange(of: actions?.isSharing ?? false) { _, sharing in
            controller.setExternallyPaused(sharing)
        }
        .onDisappear {
            controller.teardown()
            actions?.cancelPending()
        }
    }

    @ViewBuilder
    private var videoCard: some View {
        if controller.phase == .poster {
            posterView
                .fileMediaActionsMenu(actions)
        } else {
            ZStack {
                Color.black
                FileVideoPlayerSurface(
                    player: controller.player,
                    onFullscreenEnter: { controller.didEnterFullscreen() },
                    onFullscreenExit: { controller.didExitFullscreen() }
                )
                .accessibilityLabel(name.isEmpty ? GoatL10n.sourceText("Video", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) : name)

                if controller.phase == .failed {
                    VStack(spacing: 10) {
                        Text(GoatL10n.sourceText("Video unavailable", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                            .font(GoatTokens.Typography.body)
                            .foregroundStyle(Color.white.opacity(0.8))
                            .multilineTextAlignment(.center)
                        Button {
                            Task { await controller.manualRetry() }
                        } label: {
                            Text(GoatL10n.sourceText("Retry", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                                .font(GoatTokens.Typography.pill)
                                .foregroundStyle(Color.white)
                                .padding(.horizontal, 16)
                                .goatMinTouchTarget()
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(GoatL10n.sourceText("Retry video", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                    }
                    .padding(16)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(Color.black)
                } else if controller.phase == .loading {
                    ProgressView()
                        .tint(.white)
                        .accessibilityLabel(GoatL10n.sourceText("Loading video", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                }
            }
            .fileMediaActionsMenu(actions)
        }
    }

    private var posterView: some View {
        Button {
            Task { await controller.startPlayback() }
        } label: {
            ZStack {
                Color.black
                if let image = poster.image {
                    Image(decorative: image, scale: 1)
                        .resizable()
                        .aspectRatio(contentMode: .fit)
                }
                Circle()
                    .fill(Color.black.opacity(0.6))
                    .frame(width: 48, height: 48)
                    .overlay(
                        Circle()
                            .strokeBorder(Color.white.opacity(0.28), lineWidth: 1)
                    )
                    .overlay(
                        Image(systemName: "play.fill")
                            .font(.system(size: 20, weight: .semibold))
                            .foregroundStyle(Color.white)
                            .offset(x: 1.5)
                    )
                if !name.isEmpty {
                    VStack {
                        Spacer()
                        HStack {
                            Spacer()
                            Text(name)
                                .font(GoatTokens.Typography.badge)
                                .foregroundStyle(Color.white)
                                .lineLimit(1)
                                .padding(.horizontal, 8)
                                .padding(.vertical, 4)
                                .background(
                                    RoundedRectangle(cornerRadius: 6, style: .continuous)
                                        .fill(Color.black.opacity(0.6))
                                )
                        }
                    }
                    .padding(8)
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(GoatL10n.sourceText("Play \(name)", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
        .accessibilityHint(FileMediaActionsMenu.accessibilityHint(for: actions, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)) ?? "")
    }
}

#if os(iOS)
private struct FileVideoPlayerSurface: UIViewControllerRepresentable {
    let player: AVPlayer
    let onFullscreenEnter: @MainActor @Sendable () -> Void
    let onFullscreenExit: @MainActor @Sendable () -> Void

    final class Coordinator: NSObject, AVPlayerViewControllerDelegate {
        let onFullscreenEnter: @MainActor @Sendable () -> Void
        let onFullscreenExit: @MainActor @Sendable () -> Void

        init(
            onFullscreenEnter: @escaping @MainActor @Sendable () -> Void,
            onFullscreenExit: @escaping @MainActor @Sendable () -> Void
        ) {
            self.onFullscreenEnter = onFullscreenEnter
            self.onFullscreenExit = onFullscreenExit
        }

        nonisolated func playerViewController(
            _ playerViewController: AVPlayerViewController,
            willBeginFullScreenPresentationWithAnimationCoordinator coordinator: any UIViewControllerTransitionCoordinator
        ) {
            let enter = onFullscreenEnter
            Task { @MainActor in
                enter()
            }
        }

        nonisolated func playerViewController(
            _ playerViewController: AVPlayerViewController,
            willEndFullScreenPresentationWithAnimationCoordinator coordinator: any UIViewControllerTransitionCoordinator
        ) {
            let exit = onFullscreenExit
            Task { @MainActor in
                exit()
            }
        }
    }

    func makeCoordinator() -> Coordinator {
        Coordinator(onFullscreenEnter: onFullscreenEnter, onFullscreenExit: onFullscreenExit)
    }

    func makeUIViewController(context: Context) -> AVPlayerViewController {
        let controller = AVPlayerViewController()
        controller.player = player
        controller.showsPlaybackControls = true
        controller.allowsPictureInPicturePlayback = false
        controller.delegate = context.coordinator
        return controller
    }

    func updateUIViewController(_ uiViewController: AVPlayerViewController, context: Context) {
        if uiViewController.player !== player {
            uiViewController.player = player
        }
    }
}
#else
private struct FileVideoPlayerSurface: View {
    let player: AVPlayer
    let onFullscreenEnter: @MainActor () -> Void
    let onFullscreenExit: @MainActor () -> Void

    var body: some View {
        VideoPlayer(player: player)
    }
}
#endif
