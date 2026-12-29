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
    /// Tabs whose preview the person hid on this phone. The tab stays open on the computer.
    public var hidden: Set<String> = []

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
}

/// One card per agent tab that is open now and not hidden here, and none when there is no such tab. The person's own
/// browser tabs never show: the preview follows what the agent does.
public struct RemoteBrowserThreadFloatModel: Sendable {
    public private(set) var cards: [RemoteBrowserThreadFloatCard] = []
    private var threadKey: String?
    private var disconnectedSequences: [String: Int] = [:]
    private var observedSequences: [String: Int] = [:]

    public init() {}

    /// The one card on screen. The others are counted on it ("+N") and reached from the live view's tab menu.
    public var visibleCard: RemoteBrowserThreadFloatCard? { cards.first }
    public var overflowCount: Int { max(0, cards.count - 1) }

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
        cards = Self.previewTabs(input.tabs, hidden: input.hidden).map { tab in
            let reason = input.unavailable[tab.id]
            let candidate = input.frames[tab.id]
            let fresh = candidate.map { $0.seq > (disconnectedSequences[tab.id] ?? Int.min) } ?? false
            let frame = reason == nil && fresh ? candidate : nil
            let point = frame?.cursor
            let valid = point.map { $0.x.isFinite && $0.y.isFinite && (0...1).contains($0.x) && (0...1).contains($0.y) } ?? false
            let cursor = input.ready && frame?.cursorPhase != "hidden" && frame?.cursorPhase != "yielded" && valid ? point : nil
            return .init(tabId: tab.id, machine: input.machine, frame: frame, cursor: cursor,
                         masked: reason == .privacyCurtain || reason == .permissionDenied,
                         errorMessage: input.errors[tab.id].flatMap { $0.isEmpty ? nil : $0 })
        }
    }

    /// The tabs that get a preview: the agent's, minus those hidden on this phone, in the order given.
    public static func previewTabs(_ tabs: [RemoteBrowserTab], hidden: Set<String>) -> [RemoteBrowserTab] {
        tabs.filter { $0.owner == .agent && !hidden.contains($0.id) }
    }
}

/// Mount in the transcript's top-trailing overlay (ThreadDetailScreen.tsx:1563-1576). One card at most. Its close mark hides
/// the preview on this phone and never closes the tab on the computer; closing is in the live view, behind a confirmation.
public struct RemoteBrowserThreadFloat: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    public let model: RemoteBrowserThreadFloatModel
    public let onOpen: (String) -> Void
    public let onRelease: (String) -> Void
    public let onHide: (String) -> Void

    public init(
        model: RemoteBrowserThreadFloatModel, onOpen: @escaping (String) -> Void,
        onRelease: @escaping (String) -> Void, onHide: @escaping (String) -> Void
    ) {
        self.model = model
        self.onOpen = onOpen
        self.onRelease = onRelease
        self.onHide = onHide
    }

    private var language: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    private func t(_ key: RemoteBrowserL10n.Key) -> String {
        RemoteBrowserL10n.string(key, locale: language)
    }

    public var body: some View {
        RemoteBrowserGlassGroup(spacing: 8) {
            if let card = model.visibleCard {
                cardView(card, overflow: model.overflowCount)
                    .frame(width: 184)
            }
        }
    }

    private func cardView(_ card: RemoteBrowserThreadFloatCard, overflow: Int) -> some View {
        VStack(spacing: 0) {
            Button { onOpen(card.tabId) } label: {
                ZStack(alignment: .topLeading) {
                    RemoteBrowserFloatFrameImage(tabId: card.tabId, frame: card.frame, masked: card.masked)
                    label(card)
                    if let cursor = card.cursor {
                        GeometryReader { geometry in
                            Image(systemName: "cursorarrow")
                                .foregroundStyle(palette.foreground.color)
                                .position(x: geometry.size.width * cursor.x, y: geometry.size.height * cursor.y)
                                .accessibilityLabel(t(.agentCursor))
                        }.allowsHitTesting(false)
                    }
                }
                .frame(maxWidth: .infinity, minHeight: 112, maxHeight: 112, alignment: .topLeading)
                .overlay(alignment: .bottomTrailing) {
                    if overflow > 0 { overflowBadge(overflow) }
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(t(.openLiveView))
            .accessibilityValue(overflow > 0 ? RemoteBrowserL10n.floatMoreTabs(overflow, locale: language) : "")
            .overlay(alignment: .topTrailing) { hideButton(card) }
            if let error = card.errorMessage {
                VStack(alignment: .leading, spacing: 6) {
                    Text(error).font(.caption).lineLimit(2).foregroundStyle(palette.foreground.color)
                    Button(t(.releaseControl)) { onRelease(card.tabId) }
                        .font(.caption.weight(.medium))
                        .frame(maxWidth: .infinity, minHeight: 44)
                        .foregroundStyle(palette.foreground.color)
                }.padding(12)
            }
        }
        .background(palette.card.color, in: RoundedRectangle(cornerRadius: 16))
        .clipShape(RoundedRectangle(cornerRadius: 16))
        .remoteBrowserFloatingChrome(RoundedRectangle(cornerRadius: 16))
    }

    /// What the card is, on a band of the card's own opaque colour, like the hide button, so it reads over any page in Light
    /// and Dark. Without a page the placeholder is already that quiet and nothing is drawn behind it.
    private func label(_ card: RemoteBrowserThreadFloatCard) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            HStack(spacing: 8) {
                Image(systemName: card.masked ? "lock" : "globe")
                Text(t(.titleBrowser)).font(.subheadline.weight(.medium)).lineLimit(1)
            }
            Text(card.machine.map { String(format: t(.floatPlaceOn), $0) } ?? t(.floatPlace))
                .font(.caption).lineLimit(1).minimumScaleFactor(0.8).foregroundStyle(palette.foregroundMuted.color)
        }
        .foregroundStyle(palette.foreground.color)
        .padding(.leading, 12)
        // The hide button's 24 pt mark and its margin.
        .padding(.trailing, 36)
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(card.frame == nil ? Color.clear : palette.card.color)
    }

    /// "+N": more agent tabs than the one card shows (`INV-07`: >= 12pt floor).
    private func overflowBadge(_ count: Int) -> some View {
        Text(verbatim: "+\(count)")
            .font(.system(size: 12, weight: .semibold))
            .goatTabularDigits()
            .foregroundStyle(palette.foreground.color)
            .padding(.horizontal, 8)
            .padding(.vertical, 3)
            .background(palette.groupedCard.color, in: RoundedRectangle(cornerRadius: 6, style: .continuous))
            .padding(8)
            .accessibilityHidden(true)
    }

    /// Collapse chevron in a full 44 pt touch area (unified close grammar: `chevron.down` hides preview without ending tab).
    private func hideButton(_ card: RemoteBrowserThreadFloatCard) -> some View {
        Button { onHide(card.tabId) } label: {
            Image(systemName: "chevron.down")
                .font(.system(size: 11, weight: .bold))
                .foregroundStyle(palette.foreground.color)
                .frame(width: 24, height: 24)
                .background(palette.card.color, in: Circle())
                .overlay(Circle().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(RemoteBrowserL10n.hidePreview(locale: language))
    }
}

/// Decodes ephemeral live remote-browser float frames off the main thread with bounded thumbnail sizing
/// (never disk-cached; clears immediately when `frame == nil` for privacy curtain). Until a frame has decoded, and while
/// the page is curtained, it shows a quiet placeholder so the card is never an empty white box.
struct RemoteBrowserFloatFrameImage: View {
    struct FrameKey: Equatable {
        let tabId: String
        let seq: Int?
        let byteCount: Int
    }

    @Environment(\.goatPalette) private var palette
    let tabId: String
    let frame: RemoteBrowserFrame?
    var masked = false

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
            } else {
                placeholder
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

    /// The glyph the placeholder shows: a lock behind the privacy curtain, otherwise the browser's globe.
    static func placeholderSymbol(masked: Bool) -> String { masked ? "lock.fill" : "globe" }

    private var placeholder: some View {
        ZStack {
            palette.groupedCard.color
            Image(systemName: Self.placeholderSymbol(masked: masked))
                .font(.system(size: 22, weight: .regular))
                .foregroundStyle(palette.iconMuted.color)
                .padding(.top, 28)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .accessibilityHidden(true)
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
