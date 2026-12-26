import SwiftUI

@MainActor
public struct FloatingControlActions {
    public var openDevicePreview: () -> Void
    public var openBrowserPreview: () -> Void
    public var openAgents: () -> Void
    public var stop: () -> Void
    public var scrollToEnd: () -> Void

    public init(
        openDevicePreview: @escaping () -> Void,
        openBrowserPreview: @escaping () -> Void,
        openAgents: @escaping () -> Void,
        stop: @escaping () -> Void,
        scrollToEnd: @escaping () -> Void
    ) {
        self.openDevicePreview = openDevicePreview
        self.openBrowserPreview = openBrowserPreview
        self.openAgents = openAgents
        self.stop = stop
        self.scrollToEnd = scrollToEnd
    }
}

public struct AgentCapsuleStopButtonStyle: ButtonStyle {
    @Environment(\.goatPalette) private var palette
    @Environment(\.isEnabled) private var isEnabled

    public init() {}

    public func makeBody(configuration: Configuration) -> some View {
        let ink = AgentCapsuleStopStyle.foreground(isPressed: configuration.isPressed, isEnabled: isEnabled)
        configuration.label
            .foregroundStyle(ink == .danger ? palette.danger.color : palette.foreground.color)
            .opacity(isEnabled ? 1 : 0.5)
            // RN's Stop is a 44 pt pressable with pl-3 pr-4 (floating-working-control.tsx:691-715). The label's padding
            // and 44 pt frame are transparent, so without a content shape only the glyphs took the tap (27 x 14 pt).
            .contentShape([.interaction, .accessibility], Rectangle())
    }
}

public struct SubagentFloatingCapsuleView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    private let state: FloatingControlState
    private let actions: FloatingControlActions
    private let status: AnyView?
    private let hasStatus: Bool

    public init(state: FloatingControlState, actions: FloatingControlActions) {
        self.state = state
        self.actions = actions
        self.status = nil
        self.hasStatus = false
    }

    public init<Status: View>(
        state: FloatingControlState,
        actions: FloatingControlActions,
        @ViewBuilder status: () -> Status
    ) {
        self.state = state
        self.actions = actions
        self.status = AnyView(status())
        self.hasStatus = true
    }

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    private var showCapsule: Bool { hasStatus || state.hasCapsule }

    public var body: some View {
        if !showCapsule && !state.showsScrollToEnd {
            EmptyView()
        } else if showCapsule && state.showsScrollToEnd {
            pairedChrome
        } else if showCapsule {
            AgentFloatingChrome(shape: Capsule()) { capsuleBody }
        } else {
            AgentFloatingChrome(shape: Circle()) { scrollButton }
        }
    }

    @ViewBuilder
    private var pairedChrome: some View {
        #if os(iOS)
        if #available(iOS 26.0, *), SubagentCapsuleChrome.resolve(isIOS26: true) == .liquidGlass {
            GlassEffectContainer(spacing: 12) {
                HStack(spacing: 16) {
                    capsuleBody.glassEffect(.regular.interactive(), in: Capsule())
                    scrollButton.glassEffect(.regular.interactive(), in: Circle())
                }
            }
        } else {
            frostedPair
        }
        #else
        frostedPair
        #endif
    }

    private var frostedPair: some View {
        HStack(spacing: 16) {
            AgentFloatingChrome(shape: Capsule()) { capsuleBody }
            AgentFloatingChrome(shape: Circle()) { scrollButton }
        }
    }

    private var capsuleBody: some View {
        HStack(spacing: 0) {
            if let status {
                status.frame(minHeight: 44)
            }
            ForEach(state.visibleSegments.indices, id: \.self) { index in
                segmentView(state.visibleSegments[index])
            }
        }
        .frame(minHeight: 44)
    }

    private var scrollButton: some View {
        Button(action: actions.scrollToEnd) {
            Image(systemName: "chevron.down")
                .font(.system(size: 16, weight: .semibold))
                .foregroundStyle(palette.foreground.color)
                .frame(width: 44, height: 44)
                .contentShape([.interaction, .accessibility], Circle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(GoatL10n.sourceText("Scroll to end", locale: effectiveLocale))
    }

    @ViewBuilder
    private func segmentView(_ segment: FloatingControlSegment) -> some View {
        switch segment {
        case .devicePreview(let count):
            previewButton(
                symbol: "iphone",
                count: count,
                compact: state.previewCompact(hasStatus: hasStatus),
                title: count == 1 ? GoatL10n.sourceText("One device open", locale: effectiveLocale) : GoatL10n.sourceText("\(count) devices open", locale: effectiveLocale),
                accessibility: count == 1 ? GoatL10n.sourceText("View device", locale: effectiveLocale) : GoatL10n.sourceText("View \(count) devices", locale: effectiveLocale),
                hint: GoatL10n.sourceText("Watch and control devices open in this thread", locale: effectiveLocale),
                action: actions.openDevicePreview
            )
        case .browserPreview(let count):
            previewButton(
                symbol: "globe",
                count: count,
                compact: state.previewCompact(hasStatus: hasStatus),
                title: count == 1 ? GoatL10n.sourceText("One tab open", locale: effectiveLocale) : GoatL10n.sourceText("\(count) tabs open", locale: effectiveLocale),
                accessibility: count == 1 ? GoatL10n.sourceText("View browser", locale: effectiveLocale) : GoatL10n.sourceText("View \(count) browser tabs", locale: effectiveLocale),
                hint: GoatL10n.sourceText("Watch and control browser tabs open in this thread", locale: effectiveLocale),
                action: actions.openBrowserPreview
            )
        case .agents(let pill):
            Button(action: actions.openAgents) {
                HStack(spacing: 6) {
                    Image(systemName: "person.2")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(palette.iconMuted.color)
                    Text(pill.localizedLabel(locale: effectiveLocale))
                        .agentText(size: 12, weight: .medium, relativeTo: .caption, digits: true)
                        .foregroundStyle(palette.foreground.color)
                }
                .padding(.horizontal, 14)
                .frame(minWidth: 44, minHeight: 44)
                .contentShape([.interaction, .accessibility], Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(pill.localizedAccessibilityLabel(locale: effectiveLocale))
            .accessibilityHint(GoatL10n.sourceText("Opens this turn's agents", locale: effectiveLocale))
        case .stop(let action):
            Button(action: actions.stop) {
                Text(action.label)
                    .agentText(size: 12, weight: .medium, relativeTo: .caption)
                    .padding(.leading, 12)
                    .padding(.trailing, 16)
                    .frame(minWidth: 44, minHeight: 44)
            }
            .buttonStyle(AgentCapsuleStopButtonStyle())
            .disabled(action.disabled)
            .accessibilityLabel(action.accessibilityLabel)
        }
    }

    private func previewButton(
        symbol: String,
        count: Int,
        compact: Bool,
        title: String,
        accessibility: String,
        hint: String,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            Group {
                if compact {
                    Image(systemName: symbol)
                        .font(.system(size: 20, weight: .regular))
                        .foregroundStyle(palette.icon.color)
                        .frame(width: 44, height: 44)
                        .overlay(alignment: .topTrailing) {
                            if count > 1 {
                                Text("\(count)")
                                    .agentText(size: 12, weight: .bold, relativeTo: .caption, digits: true)
                                    .foregroundStyle(palette.primaryForeground.color)
                                    .padding(.horizontal, 4)
                                    .frame(minWidth: 16, minHeight: 16)
                                    .background(palette.primary.color, in: Capsule())
                                    .padding(6)
                            }
                        }
                } else {
                    HStack(spacing: 8) {
                        Image(systemName: symbol)
                            .font(.system(size: 20, weight: .regular))
                            .foregroundStyle(palette.icon.color)
                        Text(title)
                            .agentText(size: 12, weight: .medium, relativeTo: .caption)
                            .foregroundStyle(palette.foreground.color)
                    }
                    .padding(.horizontal, 16)
                    .frame(minHeight: 44)
                }
            }
            .contentShape([.interaction, .accessibility], Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(accessibility)
        .accessibilityHint(hint)
    }
}
