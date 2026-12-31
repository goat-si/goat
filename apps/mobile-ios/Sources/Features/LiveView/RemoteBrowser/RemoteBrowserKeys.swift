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
        case titleBrowser = "remote_browser_title_browser"
        case titleDesktop = "remote_browser_title_desktop"
        case closeView = "remote_browser_close_view"
        case tabs = "remote_browser_tabs"
        case tabLabel = "remote_browser_tab_label"
        case closeTab = "remote_browser_close_tab"
        case closingTab = "remote_browser_closing_tab"
        case closeTabFailed = "remote_browser_close_tab_failed"
        case closeTabUnavailable = "remote_browser_close_tab_unavailable"
        case controlling = "remote_browser_controlling"
        case controllingHint = "remote_browser_controlling_hint"
        case back = "remote_browser_back"
        case forward = "remote_browser_forward"
        case reload = "remote_browser_reload"
        case stopBrowser = "remote_browser_stop_browser"
        case stopDesktop = "remote_browser_stop_desktop"
        case stopping = "remote_browser_stopping"
        case stopDisclosure = "remote_browser_stop_disclosure"
        case thisMachine = "remote_browser_this_machine"
        case stopFailedBrowser = "remote_browser_stop_failed_browser"
        case stopFailedDesktop = "remote_browser_stop_failed_desktop"
        case stoppedButHeld = "remote_browser_stopped_but_held"
        case browserStopped = "remote_browser_browser_stopped"
        case resumeBrowser = "remote_browser_resume_browser"
        case resumeDesktop = "remote_browser_resume_desktop"
        case takeControl = "remote_browser_take_control"
        case releaseControl = "remote_browser_release_control"
        case clearAddress = "remote_browser_clear_address"
        case go = "remote_browser_go"
        case send = "remote_browser_send"
        case typeBrowser = "remote_browser_type_browser"
        case typeDesktop = "remote_browser_type_desktop"
        case noPermission = "remote_browser_no_permission"
        case otherViewer = "remote_browser_other_viewer"
        case controlUnavailable = "remote_browser_control_unavailable"
        case cannotControl = "remote_browser_cannot_control"
        case controlInProgress = "remote_browser_control_in_progress"
        case notActive = "remote_browser_not_active"
        case takeFailed = "remote_browser_take_failed"
        case releaseFailed = "remote_browser_release_failed"
        case machineNotConnected = "remote_browser_machine_not_connected"
        case addressScheme = "remote_browser_address_scheme"
        case addressTooLong = "remote_browser_address_too_long"
        case noTabs = "remote_browser_no_tabs"
        case noWindow = "remote_browser_no_window"
        case curtain = "remote_browser_curtain"
        case personInControl = "remote_browser_person_in_control"
        case stoppedBrowser = "remote_browser_stopped_live_view"
        case stoppedDesktop = "remote_browser_stopped_desktop"
        case finishedBrowser = "remote_browser_finished_browser"
        case finishedDesktop = "remote_browser_finished_desktop"
        case tabClosed = "remote_browser_tab_closed"
        case waitingTab = "remote_browser_waiting_tab"
        case waitingWindow = "remote_browser_waiting_window"
        case screenRecording = "remote_browser_screen_recording"
        case appNotApproved = "remote_browser_app_not_approved"
        case unsupportedBrowser = "remote_browser_unsupported_browser"
        case unsupportedDesktop = "remote_browser_unsupported_desktop"
        case unsupportedRemote = "remote_browser_unsupported_remote"
        case permissionDenied = "remote_browser_permission_denied"
        case offBrowser = "remote_browser_off_browser"
        case offDesktop = "remote_browser_off_desktop"
        case viewOnlyBrowser = "remote_browser_view_only_browser"
        case viewOnlyDesktop = "remote_browser_view_only_desktop"
        case accessChanged = "remote_browser_access_changed"
        case reconnecting = "remote_browser_reconnecting"
        case loadFailed = "remote_browser_load_failed"
        case floatPlace = "remote_browser_float_place"
        case floatPlaceOn = "remote_browser_float_place_on"
        case openLiveView = "remote_browser_open_live_view"
        case agentCursor = "remote_browser_agent_cursor"
        case solve = "remote_browser_solve"
        case stepDone = "remote_browser_step_done"
        case needCaptcha = "remote_browser_need_captcha"
        case needPayment = "remote_browser_need_payment"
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
        if key == .enter || key == .tab, !textDraft.isEmpty { return sendText(then: key) }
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
                        let keyShape = RoundedRectangle(cornerRadius: 10, style: .continuous)
                        Group {
                            if let symbol = key.symbolName { Image(systemName: symbol) } else { Text(key.caption) }
                        }
                        .font(.system(size: 15, weight: .medium))
                        .foregroundStyle(palette.foreground.color)
                        .frame(minWidth: 48, minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(palette.groupedCard.color, in: keyShape)
                        .overlay(keyShape.strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                        .contentShape(keyShape)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(RemoteBrowserL10n.string(key.titleKey, locale: language))
                }
            }
        }
        .accessibilityIdentifier("remote-browser-keys")
    }
}
