import SwiftUI

/// The keys a phone keyboard cannot type into a live view (LiveViewInputEvent::Key in preview_frames.rs). Names, codes and
/// key codes are the DOM ones a browser reports, which the host also maps for desktop windows (goat2-host-cua plan.rs).
public enum RemoteBrowserKey: String, CaseIterable, Equatable, Sendable {
    case enter = "Enter", backspace = "Backspace", tab = "Tab", escape = "Escape"
    case arrowLeft = "ArrowLeft", arrowUp = "ArrowUp", arrowDown = "ArrowDown", arrowRight = "ArrowRight"

    public var keyCode: Int {
        switch self {
        case .backspace: 8
        case .tab: 9
        case .enter: 13
        case .escape: 27
        case .arrowLeft: 37
        case .arrowUp: 38
        case .arrowRight: 39
        case .arrowDown: 40
        }
    }

    /// Enter types a carriage return, without which a page gets no key press and a form does not submit
    /// (goat2-host-screen direct_cdp/ops_keys.rs).
    public var text: String? { self == .enter ? "\r" : nil }

    /// The order of the key row.
    static let row: [RemoteBrowserKey] = [.enter, .backspace, .tab, .escape, .arrowLeft, .arrowUp, .arrowDown, .arrowRight]

    var symbolName: String? {
        switch self {
        case .enter: "return"
        case .backspace: "delete.left"
        case .arrowLeft: "arrow.left"
        case .arrowUp: "arrow.up"
        case .arrowDown: "arrow.down"
        case .arrowRight: "arrow.right"
        case .tab, .escape: nil
        }
    }

    var caption: String { self == .tab ? "tab" : "esc" }

    var titleKey: RemoteBrowserL10n.Key {
        switch self {
        case .enter: .keyEnter
        case .backspace: .keyBackspace
        case .tab: .keyTab
        case .escape: .keyEscape
        case .arrowLeft: .keyLeft
        case .arrowUp: .keyUp
        case .arrowDown: .keyDown
        case .arrowRight: .keyRight
        }
    }
}

public enum RemoteBrowserKeyAction: String, Equatable, Sendable {
    case down, up
}

extension RemoteBrowserL10n {
    /// Words with a translation in all nine languages (`Resources/Localizable.xcstrings`).
    enum Key: String, CaseIterable, Sendable {
        case newTab = "remote_browser_new_tab"
        case openPage = "remote_browser_open_page"
        case openPageHint = "remote_browser_open_page_hint"
        case address = "remote_browser_address"
        case enterURL = "remote_browser_enter_url"
        case openFailed = "remote_browser_open_failed"
        case newTabUnavailable = "remote_browser_new_tab_unavailable"
        case keyEnter = "remote_browser_key_enter"
        case keyBackspace = "remote_browser_key_backspace"
        case keyTab = "remote_browser_key_tab"
        case keyEscape = "remote_browser_key_escape"
        case keyUp = "remote_browser_key_up"
        case keyDown = "remote_browser_key_down"
        case keyLeft = "remote_browser_key_left"
        case keyRight = "remote_browser_key_right"
    }

    static func string(_ key: Key, locale: Locale = GoatL10n.activeLocale) -> String {
        GoatL10n.string(forKey: key.rawValue, defaultValue: key.rawValue, locale: locale)
    }
}

extension RemoteBrowserViewModel {
    /// Presses and lets go of one key. Text still in the text field goes first when the key would act on it, so typing a word
    /// and tapping Enter submits that word.
    public func pressKey(_ key: RemoteBrowserKey) {
        guard hasControlLease else {
            blockedActionCount += 1
            return
        }
        if key == .enter || key == .tab, !textDraft.isEmpty { sendText() }
        enqueueAction([.key(action: .down, key: key), .key(action: .up, key: key)])
    }

    /// Return on the keyboard sends the text field, and presses Enter once the field is empty.
    public func submitText() {
        if textDraft.isEmpty { pressKey(.enter) } else { sendText() }
    }
}

/// The key row under the live picture while this phone is in control, drawn like the terminal's key bar.
struct RemoteBrowserKeyRow: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let onPress: (RemoteBrowserKey) -> Void

    var body: some View {
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                ForEach(RemoteBrowserKey.row, id: \.self) { key in
                    Button { onPress(key) } label: {
                        Group {
                            if let symbol = key.symbolName { Image(systemName: symbol) } else { Text(key.caption) }
                        }
                        .font(.system(size: 15, weight: .medium))
                        .foregroundStyle(palette.foreground.color)
                        .frame(minWidth: 48, minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(palette.groupedCard.color, in: Capsule())
                        .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                        .contentShape(Capsule())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(RemoteBrowserL10n.string(key.titleKey, locale: language))
                }
            }
        }
        .accessibilityIdentifier("remote-browser-keys")
    }
}
