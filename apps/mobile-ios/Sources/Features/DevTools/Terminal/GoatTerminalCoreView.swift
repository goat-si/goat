#if canImport(UIKit) && canImport(GhosttyKit)
import Foundation
import GhosttyKit
import QuartzCore
import UIKit

public final class GoatTerminalCoreView: UIView, UITextFieldDelegate, @preconcurrency UIEditMenuInteractionDelegate {
  static let minimumVerticalScrollStepPoints: CGFloat = 18
  static let verticalScrollStepMultiplier: CGFloat = 1.15

  let terminalViewport = UIView()
  let inputField = GhosttyTerminalInputField()
  let focusTapGesture = UITapGestureRecognizer()
  let scrollPanGesture = UIPanGestureRecognizer()
  let selectionGesture = UILongPressGestureRecognizer()
  let pinchGesture = UIPinchGestureRecognizer()
  var isPinching = false
  lazy var selectionMenu = UIEditMenuInteraction(delegate: self)
  static let linkMenuIdentifier = "goat-terminal-link" as NSString
  /// Set by Ghostty while a hover runs (TerminalCoreSupport.swift).
  var hoveredLink: String?
  var programClipboard = TerminalProgramClipboard()
  var copyToClipboard: (String) -> Void = { _ = GoatSecurePasteboard.copy($0, sensitivity: .sensitive()) }
  var menuLink: URL?
  var menuActions: [TerminalLinkAction] = []
  /// Where the screen can open a link. A localhost address means the thread's computer, so the phone never opens it itself.
  var linkActions: ((URL) async -> [TerminalLinkAction])?
  var lastViewportSize: CGSize = .zero
  var lastContentScale: CGFloat = 0
  var lastReportedGrid: (cols: Int, rows: Int)?
  var lastAppliedBuffer = ""
  var streamedOutput: TerminalOutputBuffer?
  var pendingVerticalScrollPoints: CGFloat = 0
  var app: ghostty_app_t?
  var surface: ghostty_surface_t?
  var isCreatingSurface = false
  var surfaceCreationFailed = false
  var appearance = TerminalAppearanceScheme.dark
  var backgroundColorValue = UIColor(hexString: "#24292e")
  var inputMirror = TerminalTextInputMirror()
  var visibility = TerminalSurfaceVisibilityTracker()
  /// Output arrived while the surface was occluded; it draws once it shows again.
  var drawPending = false
  /// Bounded display-link guard that re-draws after resize until the IOSurface layer settles.
  var resizeConvergence = TerminalResizeConvergenceTracker()
  var convergenceDisplayLink: CADisplayLink?
  var targetSurfacePointSize: CGSize = .zero
  var lifecycleObservers: [any NSObjectProtocol] = []

  public var onInput: (([String: Any]) -> Void)?
  /// What the terminal itself writes: answers to a program's queries, and mouse reports.
  var onQueryReply: ((String) -> Void)?
  var replySinks: [TerminalReplySink] = []
  /// The output stopped inside an escape sequence, so the replay fence waits for the rest of it.
  var replayFencePending = false
  /// Off while the host replays history (`TerminalReplayGate`).
  var answersQueries = false {
    didSet {
      guard oldValue != answersQueries else { return }
      if answersQueries { setupWriteCallback() } else { removeWriteCallback() }
    }
  }
  public var onResize: (([String: Any]) -> Void)?
  public var onCapture: (([String: Any]) -> Void)?
  /// The text size a pinch ended with. Without it the terminal cannot be pinched.
  var onFontSizeChange: ((CGFloat) -> Void)?
  /// The size a pinch would lead to while it goes on, then nil.
  var onPinchPreview: ((CGFloat?) -> Void)?
  public var captureRequest: Double = 0 {
    didSet {
      guard captureRequest > 0, captureRequest != oldValue else { return }
      guard let surface else { onCapture?(["text": ""]); return }
      let selection = ghostty_selection_s(
        top_left: ghostty_point_s(tag: GHOSTTY_POINT_VIEWPORT, coord: GHOSTTY_POINT_COORD_TOP_LEFT, x: 0, y: 0),
        bottom_right: ghostty_point_s(tag: GHOSTTY_POINT_VIEWPORT, coord: GHOSTTY_POINT_COORD_BOTTOM_RIGHT, x: 0, y: 0),
        rectangle: false)
      var captured = ghostty_text_s()
      guard ghostty_surface_read_text(surface, selection, &captured) else { onCapture?(["text": ""]); return }
      defer { ghostty_surface_free_text(surface, &captured) }
      let text = captured.text.flatMap { String(bytes: UnsafeBufferPointer(start: UnsafeRawPointer($0).assumingMemoryBound(to: UInt8.self), count: Int(captured.text_len)), encoding: .utf8) } ?? ""
      // Android joins snapshot rows with "\n" and trims each row's trailing whitespace, so do
      // the same here: identical terminal content must capture identically on both platforms.
      let normalized = text.split(separator: "\n", omittingEmptySubsequences: false)
        .map { row -> String in
          var line = String(row)
          // Kotlin's trimEnd only strips ASCII whitespace; match it exactly.
          while let last = line.last, last.isASCII && last.isWhitespace { line.removeLast() }
          return line
        }
        .joined(separator: "\n")
      onCapture?(["text": normalized])
    }
  }

  public var terminalKey: String = "" {
    didSet {
      accessibilityIdentifier = "goat-terminal-\(terminalKey)"
      if oldValue != terminalKey {
        resetSurface()
      }
    }
  }

  public var initialBuffer: String = "" {
    didSet {
      hasPendingBuffer = true
    }
  }
  var hasPendingBuffer = false

  public var sharedGrid: [Int] = [] {
    didSet {
      guard oldValue != sharedGrid else { return }
      resizeSurface()
    }
  }

  public var fontSize: CGFloat = 10 {
    didSet {
      guard oldValue != fontSize else { return }
      inputField.font = UIFont.monospacedSystemFont(ofSize: max(fontSize, 13), weight: .regular)
      refreshSurface()
    }
  }

  public var focusRequest: Double = 0 {
    didSet {
      guard oldValue != focusRequest else { return }
      DispatchQueue.main.async { [weak self] in
        self?.requestKeyboardFocus()
      }
    }
  }

  public var readOnly = false {
    didSet {
      guard oldValue != readOnly else { return }
      if readOnly {
        flushInputComposition()
        inputField.resignFirstResponder()
      }
    }
  }

  public var autoFocus = true {
    didSet {
      guard oldValue != autoFocus else { return }
      if autoFocus {
        requestKeyboardFocus()
      } else {
        inputField.resignFirstResponder()
      }
    }
  }

  public var appearanceScheme: String = TerminalAppearanceScheme.dark.rawValue {
    didSet {
      guard oldValue != appearanceScheme else { return }
      appearance = TerminalAppearanceScheme(value: appearanceScheme)
      refreshSurface()
    }
  }

  public var themeConfig: String = "" {
    didSet {
      guard oldValue != themeConfig else { return }
      refreshSurface()
    }
  }

  public var backgroundColorHex: String = "#24292e" {
    didSet {
      guard oldValue != backgroundColorHex else { return }
      backgroundColorValue = UIColor(hexString: backgroundColorHex)
      applyTheme()
    }
  }

  public var foregroundColorHex: String = "#d1d5da"
  public var mutedForegroundColorHex: String = "#959da5"

  public override init(frame: CGRect = .zero) {
    super.init(frame: frame)

    applyTheme()
    clipsToBounds = true
    // The real scale arrives with the window; layoutSubviews corrects it.
    contentScaleFactor = traitCollection.displayScale

    terminalViewport.clipsToBounds = true
    terminalViewport.contentScaleFactor = contentScaleFactor
    terminalViewport.translatesAutoresizingMaskIntoConstraints = false
    terminalViewport.isUserInteractionEnabled = true

    inputField.delegate = self
    inputField.backgroundColor = UIColor.clear
    inputField.textColor = UIColor.clear
    inputField.tintColor = UIColor.clear
    inputField.font = UIFont.monospacedSystemFont(ofSize: max(fontSize, 13), weight: .regular)
    inputField.placeholder = ""
    inputField.autocorrectionType = .no
    inputField.autocapitalizationType = .none
    inputField.spellCheckingType = .no
    inputField.smartDashesType = .no
    inputField.smartQuotesType = .no
    inputField.returnKeyType = .send
    // .asciiCapable hides Korean, Japanese and Chinese keyboards; composition is mirrored instead.
    inputField.keyboardType = .default
    inputField.enablesReturnKeyAutomatically = false
    inputField.translatesAutoresizingMaskIntoConstraints = false
    inputField.alpha = 0.02
    inputField.isAccessibilityElement = false
    inputField.accessibilityElementsHidden = true
    inputField.addTarget(self, action: #selector(handleInputEditingDidBegin), for: .editingDidBegin)
    inputField.addTarget(self, action: #selector(handleInputEditingChanged), for: .editingChanged)
    inputField.addTarget(self, action: #selector(resetInputContext), for: .editingDidEnd)
    inputField.onDeleteBackward = { [weak self] in
      self?.emitInput("\u{7F}")
    }
    inputField.onInsert = { [weak self] data in
      // Flush active Korean/CJK composition before a hardware key moves the shell's cursor or line.
      self?.flushInputComposition()
      self?.emitInput(data)
    }

    focusTapGesture.addTarget(self, action: #selector(handleViewportTap))
    terminalViewport.addGestureRecognizer(focusTapGesture)
    scrollPanGesture.addTarget(self, action: #selector(handleViewportPan(_:)))
    scrollPanGesture.maximumNumberOfTouches = 2
    scrollPanGesture.cancelsTouchesInView = false
    // Refuses touches that start on the leading screen edge, which belong to the navigation stack's swipe back.
    scrollPanGesture.delegate = self
    terminalViewport.addGestureRecognizer(scrollPanGesture)
    selectionGesture.addTarget(self, action: #selector(handleSelection(_:)))
    terminalViewport.addGestureRecognizer(selectionGesture)
    installPinchGesture()
    terminalViewport.addInteraction(selectionMenu)

    addSubview(terminalViewport)
    addSubview(inputField)

    // A backgrounded app must not render: Metal work from the background is refused and burns battery.
    _ = visibility.apply { $0.appInBackground = UIApplication.shared.applicationState == .background }
    let center = NotificationCenter.default
    lifecycleObservers = [
      center.addObserver(forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: .main) { [weak self] _ in
        MainActor.assumeIsolated { self?.updateVisibility { $0.appInBackground = true } }
      },
      center.addObserver(forName: UIApplication.willEnterForegroundNotification, object: nil, queue: .main) { [weak self] _ in
        MainActor.assumeIsolated { self?.updateVisibility { $0.appInBackground = false } }
      },
    ]

    NSLayoutConstraint.activate([
      terminalViewport.leadingAnchor.constraint(equalTo: leadingAnchor),
      terminalViewport.trailingAnchor.constraint(equalTo: trailingAnchor),
      terminalViewport.topAnchor.constraint(equalTo: topAnchor),
      terminalViewport.bottomAnchor.constraint(equalTo: bottomAnchor),

      inputField.trailingAnchor.constraint(equalTo: trailingAnchor),
      inputField.topAnchor.constraint(equalTo: bottomAnchor, constant: 8),
      inputField.widthAnchor.constraint(equalToConstant: 1),
      inputField.heightAnchor.constraint(equalToConstant: 1),
    ])
  }

  @available(*, unavailable)
  public required init?(coder: NSCoder) {
    fatalError("init(coder:) is unused")
  }

  /// Plain: an isolated deinit aborts on iOS 26.0 when the last owner lets go outside a task.
  /// UIKit frees a view on the main thread, whichever thread lets go of it last.
  deinit {
    MainActor.assumeIsolated {
      lifecycleObservers.forEach { NotificationCenter.default.removeObserver($0) }
      destroySurface()
    }
  }

  public override var isHidden: Bool {
    didSet {
      guard oldValue != isHidden else { return }
      updateVisibility { $0.hidden = isHidden }
    }
  }

  public override func layoutSubviews() {
    super.layoutSubviews()
    updateContentScale()

    let viewportSize = terminalViewport.bounds.size
    if surface == nil {
      createSurfaceIfPossible()
    }

    guard viewportSize != lastViewportSize || contentScaleFactor != lastContentScale else {
      return
    }

    lastViewportSize = viewportSize
    lastContentScale = contentScaleFactor
    resizeSurface()
  }

  public override func didMoveToWindow() {
    super.didMoveToWindow()
    // A route covering this one, or a closed tab, takes the view off the window.
    updateVisibility { $0.inWindow = window != nil }

    guard window != nil, autoFocus else { return }
    DispatchQueue.main.async { [weak self] in
      self?.requestKeyboardFocus()
    }
  }

  public func textField(_ textField: UITextField, shouldChangeCharactersIn range: NSRange, replacementString string: String) -> Bool {
    if readOnly {
      return false
    }
    // Some software keyboards deliver Return through this delegate instead of
    // textFieldShouldReturn, so normalize that path too.
    if string.contains("\n") || string.contains("\r") {
      flushInputComposition()
      emitInput(TerminalInputSequence.normalizingReturn(string))
      return false
    }
    // Let the field keep the edit: CJK keyboards compose against the text they inserted.
    // handleInputEditingChanged mirrors the result to the PTY.
    return true
  }

  public func textFieldShouldReturn(_ textField: UITextField) -> Bool {
    flushInputComposition()
    emitInput(TerminalInputSequence.carriageReturn)
    return false
  }

  @objc
  func handleInputEditingChanged() {
    let text = inputField.text ?? ""
    emitInput(inputMirror.update(to: text))
    // Marked text (kana, pinyin) is still being revised; keep all of it until it commits.
    guard inputField.markedTextRange == nil,
          let kept = TerminalTextInputMirror.retainedContext(of: text) else { return }
    inputField.text = kept
    inputMirror.reset(to: kept)
  }

  @objc
  func resetInputContext() {
    if inputField.markedTextRange != nil {
      inputField.unmarkText()
    }
    if !(inputField.text ?? "").isEmpty {
      inputField.text = ""
    }
    inputMirror.reset()
  }

  /// Flushes any uncommitted IME composition (e.g. active Korean syllable or marked CJK text)
  /// and resets the hidden text field so subsequent hardware/sticky toolbar keys or paste never
  /// split or delete across composing text. Returns the flushed delta so JS can serialize it
  /// strictly before a toolbar action without RN event-bridge ordering races.
  @discardableResult
  public func flushInputComposition(emit: Bool = true) -> String {
    let pending = inputMirror.flush(currentText: inputField.text ?? "")
    if inputField.markedTextRange != nil {
      inputField.unmarkText()
    }
    if !(inputField.text ?? "").isEmpty {
      inputField.text = ""
    }
    if emit && !pending.isEmpty {
      emitInput(pending)
    }
    return pending
  }

  @objc
  func handleViewportTap() {
    let point = focusTapGesture.location(in: terminalViewport)
    if let url = link(at: point) {
      menuLink = url
      Task { [weak self] in
        let actions = await self?.linkActions?(url) ?? []
        guard let self, self.window != nil, self.menuLink == url else { return }
        self.menuActions = actions
        self.selectionMenu.presentEditMenu(with: UIEditMenuConfiguration(identifier: Self.linkMenuIdentifier, sourcePoint: point))
      }
      return
    }
    requestKeyboardFocus()
  }

  /// The web link at a point, found by hovering it as a Command pointer. Shift keeps the hover out of a program that
  /// reads the mouse. The pointer then leaves the surface, so no link stays underlined.
  func link(at point: CGPoint) -> URL? {
    guard let surface else { return nil }
    let mods = ghostty_surface_mouse_captured(surface)
      ? ghostty_input_mods_e(rawValue: GHOSTTY_MODS_SUPER.rawValue | GHOSTTY_MODS_SHIFT.rawValue)
      : GHOSTTY_MODS_SUPER
    hoveredLink = nil
    movePointer(to: point, mods: mods)
    let found = hoveredLink
    movePointer(to: CGPoint(x: -1, y: -1), mods: GHOSTTY_MODS_NONE)
    hoveredLink = nil
    return found.flatMap(terminalOpenableURL)
  }

  @objc
  func handleSelection(_ gesture: UILongPressGestureRecognizer) {
    guard let surface else { return }
    let point = gesture.location(in: terminalViewport)
    select(at: point, state: gesture.state)
    switch gesture.state {
    case .began:
      scrollPanGesture.isEnabled = false
      pinchGesture.isEnabled = false
    case .ended, .cancelled, .failed:
      scrollPanGesture.isEnabled = true
      pinchGesture.isEnabled = true
      if gesture.state == .ended && ghostty_surface_has_selection(surface) {
        selectionMenu.presentEditMenu(with: UIEditMenuConfiguration(identifier: nil, sourcePoint: point))
      }
    default: break
    }
  }

  /// Extends the selection to a touch: the first one presses the pointer, the last one lets it go.
  func select(at point: CGPoint, state: UIGestureRecognizer.State) {
    guard let surface else { return }
    movePointer(to: point, mods: GHOSTTY_MODS_SHIFT)
    switch state {
    case .began: _ = ghostty_surface_mouse_button(surface, GHOSTTY_MOUSE_PRESS, GHOSTTY_MOUSE_LEFT, GHOSTTY_MODS_SHIFT)
    case .ended, .cancelled, .failed:
      _ = ghostty_surface_mouse_button(surface, GHOSTTY_MOUSE_RELEASE, GHOSTTY_MOUSE_LEFT, GHOSTTY_MODS_SHIFT)
    default: break
    }
    redrawSurface()
  }

  /// Every touch reaches Ghostty here, in points. Ghostty applies the content scale itself, so a scaled point lands on
  /// another cell.
  func movePointer(to point: CGPoint, mods: ghostty_input_mods_e) {
    guard let surface else { return }
    ghostty_surface_mouse_pos(surface, Double(point.x), Double(point.y), mods)
  }

  func selectedText() -> String? {
    guard let surface, ghostty_surface_has_selection(surface) else { return nil }
    var text = ghostty_text_s()
    guard ghostty_surface_read_selection(surface, &text) else { return nil }
    defer { ghostty_surface_free_text(surface, &text) }
    return text.text.flatMap { String(bytes: UnsafeBufferPointer(
      start: UnsafeRawPointer($0).assumingMemoryBound(to: UInt8.self), count: Int(text.text_len)), encoding: .utf8) }
  }

  public func editMenuInteraction(
    _ interaction: UIEditMenuInteraction,
    menuFor configuration: UIEditMenuConfiguration,
    suggestedActions: [UIMenuElement]
  ) -> UIMenu? {
    if (configuration.identifier as? NSString) == Self.linkMenuIdentifier {
      guard let url = menuLink else { return nil }
      return UIMenu(children: menuActions.map { action in
        UIAction(
          title: action.title, image: UIImage(systemName: action.symbol), attributes: action.isEnabled ? [] : .disabled
        ) { _ in action.perform() }
      } + [
        UIAction(title: TerminalL10n.string(.copyLink), image: UIImage(systemName: "doc.on.doc")) { _ in
          _ = GoatSecurePasteboard.copy(url.absoluteString, sensitivity: .auto())
        },
      ])
    }
    guard let surface, ghostty_surface_has_selection(surface) else { return nil }
    return UIMenu(children: [UIAction(title: GoatL10n.string(.actionCopy), image: UIImage(systemName: "doc.on.doc")) { [weak self] _ in
      if let text = self?.selectedText() { _ = GoatSecurePasteboard.copy(text, sensitivity: .sensitive()) }
    }])
  }

  @objc
  func handleViewportPan(_ gesture: UIPanGestureRecognizer) {
    guard let surface else { return }

    movePointer(to: gesture.location(in: terminalViewport), mods: GHOSTTY_MODS_NONE)

    switch gesture.state {
    case .began:
      pendingVerticalScrollPoints = 0
      gesture.setTranslation(.zero, in: terminalViewport)
    case .changed:
      let translation = gesture.translation(in: terminalViewport)
      let stepSize = max(
        fontSize * Self.verticalScrollStepMultiplier,
        Self.minimumVerticalScrollStepPoints
      )
      let totalVerticalPoints = pendingVerticalScrollPoints + translation.y
      let verticalSteps = Int(totalVerticalPoints / stepSize)
      pendingVerticalScrollPoints = totalVerticalPoints - (CGFloat(verticalSteps) * stepSize)

      guard verticalSteps != 0 else {
        gesture.setTranslation(.zero, in: terminalViewport)
        return
      }

      ghostty_surface_mouse_scroll(surface, 0, Double(verticalSteps), 0)
      redrawSurface()
      gesture.setTranslation(.zero, in: terminalViewport)
    default:
      pendingVerticalScrollPoints = 0
      gesture.setTranslation(.zero, in: terminalViewport)
    }
  }

  @objc
  func handleInputEditingDidBegin() {
    textInputModeDidChange()
  }

}
#endif
