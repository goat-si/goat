import Foundation
import ImageIO
import SwiftUI

/// Inputs belong to one environment/thread pair. Supply current per-tab live-view state on every update.
public struct RemoteBrowserThreadFloatInput: Sendable {
    public var threadKey: String
    public var focused = true
    public var foreground = true
    public var canRead = true
    public var connected = true
    public var ready = false
    public var tabs: [RemoteBrowserTab] = []
    public var machine: String?
    public var frames: [String: RemoteBrowserFrame] = [:]
    public var unavailable: [String: RemoteBrowserUnavailableReason] = [:]
    public var errors: [String: String] = [:]
    /// This phone may close tabs on the computer.
    public var canClose = false
    public var closing: Set<String> = []
    public var closeErrors: [String: String] = [:]

    public init(threadKey: String) { self.threadKey = threadKey }
}

public struct RemoteBrowserThreadFloatCard: Identifiable, Equatable, Sendable {
    public var id: String { tabId }
    public let tabId: String
    public let machine: String?
    public let frame: RemoteBrowserFrame?
    public let cursor: RemoteBrowserNormalizedPoint?
    public let masked: Bool
    public let errorMessage: String?
    public let canClose: Bool
    public let isClosing: Bool
    public let closeError: String?
}

/// One card per tab that is open now, and none when nothing is open.
public struct RemoteBrowserThreadFloatModel: Sendable {
    public private(set) var cards: [RemoteBrowserThreadFloatCard] = []
    private var threadKey: String?
    private var disconnectedSequences: [String: Int] = [:]
    private var observedSequences: [String: Int] = [:]

    public init() {}

    public mutating func update(_ input: RemoteBrowserThreadFloatInput) {
        if threadKey != input.threadKey {
            threadKey = input.threadKey
            disconnectedSequences = [:]
            observedSequences = [:]
        }
        if !input.connected {
            for (id, seq) in observedSequences {
                disconnectedSequences[id] = max(disconnectedSequences[id] ?? seq, seq)
            }
            for (id, frame) in input.frames {
                disconnectedSequences[id] = max(disconnectedSequences[id] ?? frame.seq, frame.seq)
            }
        } else {
            for (id, frame) in input.frames {
                observedSequences[id] = max(observedSequences[id] ?? frame.seq, frame.seq)
            }
        }
        guard input.focused, input.foreground, input.canRead, input.connected else {
            cards = []
            return
        }
        cards = RemoteBrowserTabs.shown(input.tabs).map { tab in
            let reason = input.unavailable[tab.id]
            let candidate = input.frames[tab.id]
            let fresh = candidate.map { $0.seq > (disconnectedSequences[tab.id] ?? Int.min) } ?? false
            let frame = reason == nil && fresh ? candidate : nil
            let point = frame?.cursor
            let valid = point.map { $0.x.isFinite && $0.y.isFinite && (0...1).contains($0.x) && (0...1).contains($0.y) } ?? false
            let cursor = input.ready && tab.owner == .agent && frame?.cursorPhase != "hidden" && frame?.cursorPhase != "yielded" && valid ? point : nil
            return .init(tabId: tab.id, machine: input.machine, frame: frame, cursor: cursor,
                         masked: reason == .privacyCurtain || reason == .permissionDenied,
                         errorMessage: input.errors[tab.id].flatMap { $0.isEmpty ? nil : $0 },
                         canClose: input.canClose, isClosing: input.closing.contains(tab.id),
                         closeError: input.closeErrors[tab.id].flatMap { $0.isEmpty ? nil : $0 })
        }
    }
}

/// Mount in the transcript's top-trailing overlay (ThreadDetailScreen.tsx:1563-1576).
public struct RemoteBrowserThreadFloat: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    public let model: RemoteBrowserThreadFloatModel
    public let onOpen: (String) -> Void
    public let onRelease: (String) -> Void
    public let onClose: (String) -> Void

    public init(
        model: RemoteBrowserThreadFloatModel, onOpen: @escaping (String) -> Void,
        onRelease: @escaping (String) -> Void, onClose: @escaping (String) -> Void
    ) {
        self.model = model
        self.onOpen = onOpen
        self.onRelease = onRelease
        self.onClose = onClose
    }

    private func t(_ key: RemoteBrowserL10n.Key) -> String {
        RemoteBrowserL10n.string(key, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }

    public var body: some View {
        RemoteBrowserGlassGroup(spacing: 8) {
            VStack(spacing: 8) {
                ForEach(model.cards) { card in
                    cardView(card)
                }
            }
            .frame(width: 184)
        }
    }

    private func cardView(_ card: RemoteBrowserThreadFloatCard) -> some View {
        VStack(spacing: 0) {
            Button { onOpen(card.tabId) } label: {
                ZStack(alignment: .topLeading) {
                    RemoteBrowserFloatFrameImage(tabId: card.tabId, frame: card.frame)
                    VStack(alignment: .leading, spacing: 8) {
                        HStack(spacing: 8) {
                            Image(systemName: card.masked ? "lock" : "globe")
                            Text(t(.titleBrowser)).font(.subheadline.weight(.medium)).lineLimit(1)
                        }
                        .padding(.trailing, card.canClose ? 28 : 0)
                        Text(card.machine.map { String(format: t(.floatPlaceOn), $0) } ?? t(.floatPlace))
                            .font(.caption).foregroundStyle(palette.foregroundMuted.color)
                    }.foregroundStyle(palette.foreground.color).padding(12)
                    if let cursor = card.cursor {
                        GeometryReader { geometry in
                            Image(systemName: "cursorarrow")
                                .foregroundStyle(palette.foreground.color)
                                .position(x: geometry.size.width * cursor.x, y: geometry.size.height * cursor.y)
                                .accessibilityLabel(t(.agentCursor))
                        }.allowsHitTesting(false)
                    }
                }.frame(maxWidth: .infinity, minHeight: 112, maxHeight: 112, alignment: .topLeading).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(t(.openLiveView))
            .overlay(alignment: .topTrailing) {
                if card.canClose { closeButton(card) }
            }
            if let error = card.errorMessage {
                VStack(alignment: .leading, spacing: 6) {
                    Text(error).font(.caption).lineLimit(2).foregroundStyle(palette.foreground.color)
                    Button(t(.releaseControl)) { onRelease(card.tabId) }
                        .font(.caption.weight(.medium))
                        .frame(maxWidth: .infinity, minHeight: 44)
                        .foregroundStyle(palette.foreground.color)
                }.padding(12)
            }
            if let error = card.closeError {
                Text(error).font(.caption).lineLimit(3)
                    .foregroundStyle(palette.danger.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(12)
            }
        }
        .background(palette.card.color, in: RoundedRectangle(cornerRadius: 16))
        .clipShape(RoundedRectangle(cornerRadius: 16))
        .remoteBrowserFloatingChrome(RoundedRectangle(cornerRadius: 16))
        .opacity(card.isClosing ? 0.5 : 1)
    }

    /// A small mark in a full 44 pt touch area. Its backing keeps it readable over any page.
    private func closeButton(_ card: RemoteBrowserThreadFloatCard) -> some View {
        Button { onClose(card.tabId) } label: {
            Image(systemName: "xmark")
                .font(.system(size: 11, weight: .bold))
                .foregroundStyle(palette.foreground.color)
                .frame(width: 24, height: 24)
                .background(palette.groupedCard.color, in: Circle())
                .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(card.isClosing)
        .accessibilityLabel(t(card.isClosing ? .closingTab : .closeTab))
    }
}

/// Decodes ephemeral live remote-browser float frames off the main thread with bounded thumbnail sizing
/// (never disk-cached; clears immediately when `frame == nil` for privacy curtain).
private struct RemoteBrowserFloatFrameImage: View {
    struct FrameKey: Equatable {
        let tabId: String
        let seq: Int?
        let byteCount: Int
    }

    let tabId: String
    let frame: RemoteBrowserFrame?

    @State private var decodedImage: CGImage?
    @State private var decodedTabId: String?

    private nonisolated static let maxPixelDimension = 552

    private var frameKey: FrameKey {
        FrameKey(tabId: tabId, seq: frame?.seq, byteCount: frame?.data.count ?? 0)
    }

    var body: some View {
        Group {
            if frame != nil, decodedTabId == tabId, let decodedImage {
                Image(decorative: decodedImage, scale: 1)
                    .resizable()
                    .aspectRatio(contentMode: .fit)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .clipped()
            }
        }
        .task(id: frameKey) {
            guard let frame, !frame.data.isEmpty else {
                decodedImage = nil
                decodedTabId = nil
                return
            }
            if decodedTabId != tabId {
                decodedImage = nil
            }
            let bytes = frame.data
            let currentTab = tabId
            let image = await Task.detached(priority: .userInitiated) {
                Self.decodeThumbnail(bytes, maxPixelDimension: Self.maxPixelDimension)
            }.value
            guard !Task.isCancelled else { return }
            decodedImage = image
            decodedTabId = currentTab
        }
    }

    private nonisolated static func decodeThumbnail(_ data: Data, maxPixelDimension: Int) -> CGImage? {
        guard !data.isEmpty,
              let source = CGImageSourceCreateWithData(
                  data as CFData,
                  [kCGImageSourceShouldCache: false] as CFDictionary
              ) else {
            return nil
        }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceThumbnailMaxPixelSize: maxPixelDimension,
        ]
        return CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary)
            ?? CGImageSourceCreateImageAtIndex(source, 0, [kCGImageSourceShouldCacheImmediately: true] as CFDictionary)
    }
}
