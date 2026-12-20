import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Parse cache and the last valid streaming preview of one card (RN GenUiCardSurface.tsx:43-60). A reference held in
/// @State, so the body can remember what it parsed without a state change per streamed token.
final class GenUiCardParseCache {
    private var source: String?
    private var streaming = false
    private var result: Result<GenUiCardSpec, GenUiParseFailure>?
    /// The last spec that parsed while the card streamed.
    private(set) var lastValid: GenUiCardSpec?

    /// The spec to draw: this source when it parses, otherwise while streaming the last one that did. A settled invalid
    /// source clears the preview, so it never comes back (GenUiCardSurface.tsx:55-58).
    func activeSpec(code: String, isFinal: Bool) -> GenUiCardSpec? {
        // Swift String equality normalizes equivalent spellings. JSON field names are exact.
        if streaming != !isFinal || source?.utf8.elementsEqual(code.utf8) != true {
            source = code
            streaming = !isFinal
            result = GenUiValidator.parse(code, streaming: !isFinal)
        }
        switch result {
        case .success(let spec)?:
            lastValid = spec
            return spec
        default:
            if isFinal { lastValid = nil; return nil }
            return lastValid
        }
    }
}

/// The values a node view reads and the actions it calls (RN GenUiNodeViewProps).
struct GenUiNodeContext {
    let evaluated: GenUiEvaluatedBindings
    let interactive: Bool
    let copy: GenUiCardCopy
    let palette: GoatColorPalette
    let onStateChange: (String, GenUiStateValue) -> Void
    let onTriggerIntent: (String) -> Void
    let onCopyInline: (String) -> Void
    /// False for an intent this screen cannot carry out: its control renders disabled, never dead.
    let canTriggerIntent: (String) -> Bool
}

/// One GenUI card in a reply (RN GenUiCardHost + GenUiCardSurface): the streaming skeleton or preview, the card, its
/// dismissed bar, or, once settled and invalid, the fallback the caller gives (the fence as a code block). Pure
/// SwiftUI: no web view and no web view pool slot.
struct GenUiCardView<Fallback: View>: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatHaptics) private var haptics
    @Environment(\.genUiHost) private var host
    let code: String
    let isFinal: Bool
    let title: String?
    @ViewBuilder let fallback: () -> Fallback

    @State private var cache = GenUiCardParseCache()
    @State private var stateSlot: (cardId: String, state: GenUiCardState)?
    @State private var feedback: String?
    private let copy = GenUiCardCopy()

    var body: some View {
        if let spec = cache.activeSpec(code: code, isFinal: isFinal) {
            card(spec)
        } else if isFinal {
            fallback()
        } else {
            GenUiSkeletonView(label: Self.streamingLabel(title: title, copy: copy))
        }
    }

    /// RN: "{title} - Preparing", or "Preparing" (GenUiCardSurface.tsx:63-69).
    static func streamingLabel(title: String?, copy: GenUiCardCopy) -> String {
        let trimmed = title.map(GenUiValidator.jsTrimmed) ?? ""
        return trimmed.isEmpty ? copy.streamingLabel : "\(trimmed) - \(copy.streamingLabel)"
    }

    @ViewBuilder
    private func card(_ spec: GenUiCardSpec) -> some View {
        let state = stateSlot.flatMap { $0.cardId == spec.cardId ? $0.state : nil } ?? GenUiRuntime.initialState(spec)
        let interactive = isFinal
        if state.dismissed {
            GenUiDismissedBarView(label: spec.title ?? title ?? copy.dismissedLabel, restoreLabel: copy.restoreLabel,
                                  enabled: interactive) {
                var restored = state
                restored.dismissed = false
                stateSlot = (spec.cardId, restored)
            }
        } else {
            let context = nodeContext(spec, state: state, interactive: interactive)
            let headingTitle = spec.title ?? title.map(GenUiValidator.jsTrimmed).flatMap { $0.isEmpty ? nil : $0 }
            VStack(alignment: .leading, spacing: 12) {
                if headingTitle != nil || spec.subtitle != nil || spec.dismissible == true {
                    HStack(alignment: .top, spacing: 8) {
                        VStack(alignment: .leading, spacing: 2) {
                            if let headingTitle {
                                Text(headingTitle).font(.system(size: 16, weight: .semibold)).foregroundStyle(palette.foreground.color)
                            }
                            if let subtitle = spec.subtitle {
                                Text(subtitle).font(.system(size: 12)).foregroundStyle(palette.foregroundMuted.color)
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        if spec.dismissible == true {
                            Button {
                                stateSlot = (spec.cardId, GenUiRuntime.reduce(spec, state, .dismiss))
                            } label: {
                                Text(copy.dismissLabel).font(.system(size: 12, weight: .medium))
                                    .foregroundStyle(palette.foregroundMuted.color)
                                    .frame(minWidth: 48, minHeight: 48)
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .disabled(!interactive)
                        }
                    }
                }
                GenUiNodeView(node: spec.root, context: context)
                if let feedback {
                    Text(feedback).font(.system(size: 12)).foregroundStyle(palette.foregroundMuted.color)
                        .accessibilityAddTraits(.updatesFrequently)
                }
            }
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(palette.card.color, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(palette.border.color, lineWidth: 1))
            .padding(.vertical, 8)
        }
    }

    private func nodeContext(_ spec: GenUiCardSpec, state: GenUiCardState, interactive: Bool) -> GenUiNodeContext {
        let update: (GenUiCardState) -> Void = { stateSlot = (spec.cardId, $0) }
        return GenUiNodeContext(
            evaluated: GenUiRuntime.evaluate(spec, state),
            interactive: interactive,
            copy: copy,
            palette: palette,
            onStateChange: { key, value in
                guard interactive else { return }
                update(GenUiRuntime.reduce(spec, state, .set(key: key, value: value)))
            },
            onTriggerIntent: { intentId in
                guard interactive, let resolved = GenUiRuntime.resolve(intentId, spec, state) else { return }
                switch resolved {
                case .setState(let key, let value): update(GenUiRuntime.reduce(spec, state, .set(key: key, value: value)))
                case .resetState:
                    update(GenUiRuntime.reduce(spec, state, .reset))
                    announce(copy.resetLabel)
                case .dismiss: update(GenUiRuntime.reduce(spec, state, .dismiss))
                case .copyText(let text):
                    copyToPasteboard(text)
                    announce(copy.copiedLabel)
                default:
                    _ = host?.perform(resolved)
                }
            },
            onCopyInline: { text in
                guard interactive else { return }
                copyToPasteboard(text)
                announce(copy.copiedLabel)
            },
            canTriggerIntent: { intentId in
                guard let intent = spec.intents[intentId] else { return false }
                return Self.canTrigger(intent, host: host)
            }
        )
    }

    /// RN canTriggerIntent (GenUiCardSurface.tsx:133-140): card-local kinds always; host kinds only when the screen
    /// can carry them out.
    static func canTrigger(_ intent: GenUiIntent, host: GenUiHostActions?) -> Bool {
        switch intent {
        case .setState, .resetState, .dismiss, .copyText: return true
        default: return host?.canHandle(intent) ?? false
        }
    }

    private func announce(_ message: String) {
        feedback = message
        #if canImport(UIKit)
        UIAccessibility.post(notification: .announcement, argument: message)
        #endif
    }

    private func copyToPasteboard(_ value: String) {
        #if canImport(UIKit)
        UIPasteboard.general.string = value
        #elseif canImport(AppKit)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(value, forType: .string)
        #endif
        haptics?.selectionTick()
    }
}

/// RN genui-card-skeleton: the card while its first valid JSON has not streamed yet.
struct GenUiSkeletonView: View {
    @Environment(\.goatPalette) private var palette
    let label: String

    var body: some View {
        Text(label)
            .font(.system(size: 12))
            .foregroundStyle(palette.foregroundMuted.color)
            .padding(12)
            .frame(maxWidth: .infinity, minHeight: 48, alignment: .leading)
            .background(palette.card.color, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(palette.border.color, lineWidth: 1))
            .padding(.vertical, 8)
    }
}

/// RN genui-card-dismissed: the card's title and Restore.
struct GenUiDismissedBarView: View {
    @Environment(\.goatPalette) private var palette
    let label: String
    let restoreLabel: String
    let enabled: Bool
    let onRestore: () -> Void

    var body: some View {
        HStack(spacing: 8) {
            Text(label).font(.system(size: 12)).foregroundStyle(palette.foregroundMuted.color)
                .frame(maxWidth: .infinity, alignment: .leading)
            Button(action: onRestore) {
                Text(restoreLabel).font(.system(size: 12, weight: .medium)).foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 8)
                    .frame(minWidth: 48, minHeight: 48)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(!enabled)
        }
        .padding(.horizontal, 12)
        .frame(maxWidth: .infinity, minHeight: 48)
        .background(palette.card.color, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(palette.border.color, lineWidth: 1))
        .padding(.vertical, 8)
    }
}
