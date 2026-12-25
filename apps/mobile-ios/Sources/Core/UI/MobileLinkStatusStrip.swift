import SwiftUI

/// The connection in one line, for a bot chat and a thread alike.
struct MobileLinkStatus: Equatable, Sendable {
    enum Kind: Equatable, Sendable {
        case phoneOffline
        case reconnecting
        case unreachable
        case slow
        case stale
        case signInRequired
    }

    let kind: Kind
    let title: String
    var detail: String?
    /// The words on the button; nil without one.
    var action: String?
    var actionLabel: String?

    var showsProgress: Bool { kind == .reconnecting }

    var symbolName: String? {
        switch kind {
        case .phoneOffline: "wifi.slash"
        case .unreachable: "moon"
        case .signInRequired: "person.crop.circle.badge.exclamationmark"
        case .reconnecting, .slow, .stale: nil
        }
    }
}

/// How the connection of a conversation with messages is named.
enum MobileLinkRules {
    /// A computer that did not come back for this long is called unreachable. Until then the phone is reconnecting to it.
    static let unreachableAfter: TimeInterval = 15

    static func phoneOffline(_ copy: ThreadOpenCopy, hasMessages: Bool) -> MobileLinkStatus {
        .init(kind: .phoneOffline, title: copy.phoneOffline, detail: hasMessages ? copy.savedKept : nil, action: copy.tryNow, actionLabel: copy.tryNowLabel)
    }

    static func unreachable(_ copy: ThreadOpenCopy, hasMessages: Bool) -> MobileLinkStatus {
        .init(kind: .unreachable, title: copy.unreachable, detail: hasMessages ? copy.savedKept : nil, action: copy.tryNow, actionLabel: copy.tryNowLabel)
    }

    /// `isAsked`: the person just asked for it, so there is nothing to press.
    static func reconnecting(_ copy: ThreadOpenCopy, isAsked: Bool) -> MobileLinkStatus {
        .init(
            kind: .reconnecting, title: copy.reconnectingToMachine, action: isAsked ? nil : copy.tryNow, actionLabel: isAsked ? nil : copy.tryNowLabel
        )
    }
}

/// A neutral surface with a thin border above the composer. The colour is in the small symbol alone.
struct MobileLinkStatusStrip: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    let status: MobileLinkStatus
    var onAction: (() -> Void)?

    var body: some View {
        // At accessibility sizes the words take the whole width and the button gets its own line.
        let layout = dynamicTypeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 0)) : AnyLayout(HStackLayout(spacing: 8))
        let shape = RoundedRectangle(cornerRadius: 12, style: .continuous)
        layout {
            HStack(spacing: 8) {
                indicator.frame(width: 16)
                VStack(alignment: .leading, spacing: 1) {
                    Text(status.title).foregroundStyle(palette.foreground.color)
                    if let detail = status.detail { Text(detail).foregroundStyle(palette.foregroundMuted.color) }
                }
                .font(GoatTokens.Typography.caption)
                .fixedSize(horizontal: false, vertical: true)
            }
            .padding(.vertical, 8)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel([status.title, status.detail].compactMap { $0 }.joined(separator: ". "))
            if let action = status.action, let onAction {
                Button(action: onAction) {
                    Text(action)
                        .font(GoatTokens.Typography.caption.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                        .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(status.actionLabel ?? action)
            }
        }
        .padding(.horizontal, 12)
        .background(palette.card.color, in: shape)
        .overlay(shape.strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.hairlineWidth))
    }

    @ViewBuilder
    private var indicator: some View {
        if status.showsProgress {
            ProgressView().controlSize(.mini)
        } else if let symbol = status.symbolName {
            Image(systemName: symbol)
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(status.kind == .signInRequired ? palette.danger.color : palette.warning.color)
        } else {
            Circle().fill(palette.warning.color).frame(width: 7, height: 7)
        }
    }
}

private struct LinkOutageExplainedKey: EnvironmentKey { static let defaultValue = false }

extension EnvironmentValues {
    /// A notice about another computer taking over already explains why this one does not answer.
    var linkOutageExplained: Bool {
        get { self[LinkOutageExplainedKey.self] }
        set { self[LinkOutageExplainedKey.self] = newValue }
    }
}
