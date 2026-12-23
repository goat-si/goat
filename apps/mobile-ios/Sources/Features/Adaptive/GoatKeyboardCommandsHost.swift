import Foundation
import SwiftUI
#if canImport(UIKit) && os(iOS)
import UIKit
#endif

@MainActor
struct AdaptiveWorkspaceKeyboardHost: View {
    let binding: AdaptiveKeyboardBinding
    let sidebarPinned: Bool
    let usesSplitView: Bool
    let onToggleSidebar: () -> Void
    let onNewThread: () -> Void

    var body: some View {
        GoatHardwareKeyboardCommandsHost(
            enabledCommands: AdaptiveKeyboardBinding.enabledCommands(
                registered: binding.dispatcher.registeredCommands,
                pathname: binding.pathname,
                canGoBack: binding.canGoBack,
                showsLocalWorkspace: binding.showsLocalWorkspace,
                sidebarPinned: sidebarPinned
            ),
            onCommand: handle
        )
    }

    private func handle(_ command: GoatKeyboardCommand) {
        if command == .toggleSidebar {
            onToggleSidebar()
            return
        }
        let action = GoatKeyboardCommandRouter.route(
            command,
            context: GoatKeyboardRouteContext(
                pathname: binding.pathname,
                canGoBack: binding.canGoBack,
                showsLocalWorkspace: binding.showsLocalWorkspace,
                workspaceHasColumns: usesSplitView,
                firstDetailOpen: binding.firstDetailOpen,
                hasCopyTarget: binding.hasCopyTarget
            ),
            dispatcher: binding.dispatcher
        )
        if action == .newThreadDraft {
            onNewThread()
        } else {
            binding.onAction(action)
        }
    }
}

/// Whether an input method is composing text in the focused field, such as Japanese before it is confirmed.
@MainActor
enum GoatTextComposition {
    static var isActive: Bool {
        #if canImport(UIKit) && os(iOS)
        let windows = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.flatMap(\.windows)
        guard let input = windows.first(where: \.isKeyWindow)?.goatFirstResponder as? any UITextInput else { return false }
        return input.markedTextRange != nil
        #else
        return false
        #endif
    }
}

// iOS hardware keyboard host: port of origin/goat2:apps/mobile/modules/goat-native-controls/ios/GoatKeyboardCommandsModule.swift
// (UIKeyCommand table, IME marked-text guard, first-responder reclaim). macOS renders an empty view.

#if canImport(UIKit) && os(iOS)

extension GoatKeyChord {
    fileprivate var keyCommandInput: String {
        switch input {
        case .character(let value):
            return value
        case .upArrow:
            return UIKeyCommand.inputUpArrow
        case .downArrow:
            return UIKeyCommand.inputDownArrow
        case .escape:
            return UIKeyCommand.inputEscape
        }
    }

    fileprivate var keyCommandModifiers: UIKeyModifierFlags {
        var flags: UIKeyModifierFlags = []
        if modifiers.contains(.control) { flags.insert(.control) }
        if modifiers.contains(.option) { flags.insert(.alternate) }
        if modifiers.contains(.shift) { flags.insert(.shift) }
        if modifiers.contains(.command) { flags.insert(.command) }
        return flags
    }
}

@MainActor
public final class GoatKeyboardCommandsUIView: UIView {
    public var onCommand: ((GoatKeyboardCommand) -> Void)?
    fileprivate var enabledCommands: Set<GoatKeyboardCommand> = []

    private let shortcutInputView = UIView(frame: .zero)
    private var reclaimScheduled = false

    public override init(frame: CGRect) {
        super.init(frame: frame)
        configure()
    }

    public required init?(coder: NSCoder) {
        super.init(coder: coder)
        configure()
    }

    deinit {
        NotificationCenter.default.removeObserver(self)
    }

    public override var canBecomeFirstResponder: Bool { true }

    public override var inputView: UIView? { shortcutInputView }

    public override var keyCommands: [UIKeyCommand]? {
        let idiom: GoatKeyboardIdiom = UIDevice.current.userInterfaceIdiom == .pad ? .pad : .phone
        return GoatKeyboardShortcutRegistry.activeShortcuts(for: idiom, enabled: enabledCommands).map { row in
            let command = UIKeyCommand(
                title: row.title,
                action: #selector(handleKeyCommand(_:)),
                input: row.chord.keyCommandInput,
                modifierFlags: row.chord.keyCommandModifiers,
                propertyList: row.command.identifier,
                discoverabilityTitle: row.title
            )
            command.wantsPriorityOverSystemBehavior = row.wantsPriorityOverSystemBehavior
            return command
        }
    }

    public override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
        if action == #selector(handleKeyCommand(_:)),
           let keyCommand = sender as? UIKeyCommand,
           let command = command(from: keyCommand),
           GoatKeyboardShortcutRegistry.blocksDuringMarkedText(command),
           let responder = window?.goatFirstResponder,
           let input = responder as? any UITextInput,
           input.markedTextRange != nil {
            return false
        }
        return super.canPerformAction(action, withSender: sender)
    }

    public override func didMoveToWindow() {
        super.didMoveToWindow()
        reclaimFirstResponderIfAvailable()
    }

    public override func layoutSubviews() {
        super.layoutSubviews()
        reclaimFirstResponderIfAvailable()
    }

    public override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? {
        nil
    }

    public func setEnabledCommands(_ commands: Set<GoatKeyboardCommand>) {
        enabledCommands = commands
        if isFirstResponder {
            resignFirstResponder()
        }
        reclaimFirstResponderIfAvailable()
    }

    private func configure() {
        inputAssistantItem.leadingBarButtonGroups = []
        inputAssistantItem.trailingBarButtonGroups = []
        isAccessibilityElement = false
        let center = NotificationCenter.default
        center.addObserver(
            self,
            selector: #selector(reclaimFirstResponderIfAvailable),
            name: UITextView.textDidEndEditingNotification,
            object: nil
        )
        center.addObserver(
            self,
            selector: #selector(reclaimFirstResponderIfAvailable),
            name: UITextField.textDidEndEditingNotification,
            object: nil
        )
        center.addObserver(
            self,
            selector: #selector(reclaimFirstResponderIfAvailable),
            name: UIApplication.didBecomeActiveNotification,
            object: nil
        )
    }

    @objc private func handleKeyCommand(_ sender: UIKeyCommand) {
        guard let command = command(from: sender) else { return }
        onCommand?(command)
    }

    @objc fileprivate func reclaimFirstResponderIfAvailable() {
        guard !reclaimScheduled else { return }
        reclaimScheduled = true
        Task { @MainActor [weak self] in
            guard let self else { return }
            self.reclaimScheduled = false
            guard self.window?.isKeyWindow == true, self.window?.goatFirstResponder == nil else { return }
            self.becomeFirstResponder()
        }
    }

    private func command(from keyCommand: UIKeyCommand) -> GoatKeyboardCommand? {
        if let identifier = keyCommand.propertyList as? String,
           let command = GoatKeyboardCommand(identifier: identifier) {
            return command
        }
        guard let input = keyCommand.input else { return nil }
        let idiom: GoatKeyboardIdiom = UIDevice.current.userInterfaceIdiom == .pad ? .pad : .phone
        return GoatKeyboardShortcutRegistry.activeShortcuts(for: idiom, enabled: enabledCommands).first { row in
            row.chord.keyCommandInput == input && row.chord.keyCommandModifiers == keyCommand.modifierFlags
        }?.command
    }
}

extension UIView {
    fileprivate var goatFirstResponder: UIResponder? {
        if isFirstResponder { return self }
        for subview in subviews {
            if let responder = subview.goatFirstResponder { return responder }
        }
        return nil
    }
}

public struct GoatHardwareKeyboardCommandsHost: UIViewRepresentable {
    private let enabledCommands: Set<GoatKeyboardCommand>
    private let onCommand: (GoatKeyboardCommand) -> Void

    public init(
        enabledCommands: Set<GoatKeyboardCommand>,
        onCommand: @escaping (GoatKeyboardCommand) -> Void
    ) {
        self.enabledCommands = enabledCommands
        self.onCommand = onCommand
    }

    public func makeUIView(context _: Context) -> GoatKeyboardCommandsUIView {
        let view = GoatKeyboardCommandsUIView(frame: .zero)
        view.onCommand = onCommand
        view.setEnabledCommands(enabledCommands)
        return view
    }

    public func updateUIView(_ uiView: GoatKeyboardCommandsUIView, context _: Context) {
        uiView.onCommand = onCommand
        if uiView.enabledCommands != enabledCommands {
            uiView.setEnabledCommands(enabledCommands)
        }
    }

    public func sizeThatFits(
        _ proposal: ProposedViewSize,
        uiView _: GoatKeyboardCommandsUIView,
        context _: Context
    ) -> CGSize? {
        _ = proposal
        return .zero
    }
}

#else

public struct GoatHardwareKeyboardCommandsHost: View {
    public init(
        enabledCommands _: Set<GoatKeyboardCommand>,
        onCommand _: @escaping (GoatKeyboardCommand) -> Void
    ) {}

    public var body: some View {
        EmptyView()
    }
}

#endif
