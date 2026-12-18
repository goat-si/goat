#if canImport(UIKit) && canImport(GhosttyKit)
import Foundation
import GhosttyKit
import QuartzCore
import UIKit

private enum GhosttyRuntime {
  private static let lock = NSLock()
  private static var initialized = false

  static func ensureInitialized() -> Bool {
    lock.lock()
    defer { lock.unlock() }

    if initialized {
      return true
    }

    let result = ghostty_init(0, nil)
    initialized = result == GHOSTTY_SUCCESS
    return initialized
  }
}

/// While a text field is first responder, iPadOS may consume presses before pressesBegan.
/// Priority UIKeyCommands capture terminal shortcuts before the text-input system handles them.
/// The bytes each press sends come from TerminalHardwareKeyMap.
private enum TerminalHardwareKeyEncoder {
  static func makeKeyCommands(action: Selector) -> [UIKeyCommand] {
    var commands: [UIKeyCommand] = []

    let specialInputs = [
      UIKeyCommand.inputEscape,
      UIKeyCommand.inputUpArrow,
      UIKeyCommand.inputDownArrow,
      UIKeyCommand.inputLeftArrow,
      UIKeyCommand.inputRightArrow,
      "\t",
      UIKeyCommand.inputDelete,
      UIKeyCommand.inputHome,
      UIKeyCommand.inputEnd,
      UIKeyCommand.inputPageUp,
      UIKeyCommand.inputPageDown,
    ]
    for input in specialInputs {
      commands.append(makeCommand(input: input, modifierFlags: [], action: action))
    }
    commands.append(makeCommand(input: "\t", modifierFlags: .shift, action: action))

    for chord in TerminalHardwareKeyMap.characterChords {
      let flags = modifierFlags(for: chord.modifiers)
      for character in chord.characters {
        commands.append(makeCommand(input: String(character), modifierFlags: flags, action: action))
      }
    }

    return commands
  }

  private static func modifierFlags(for modifiers: TerminalHardwareKeyModifiers) -> UIKeyModifierFlags {
    var flags: UIKeyModifierFlags = []
    if modifiers.contains(.shift) { flags.insert(.shift) }
    if modifiers.contains(.control) { flags.insert(.control) }
    if modifiers.contains(.alternate) { flags.insert(.alternate) }
    return flags
  }

  private static func makeCommand(
    input: String,
    modifierFlags: UIKeyModifierFlags,
    action: Selector
  ) -> UIKeyCommand {
    let command = UIKeyCommand(input: input, modifierFlags: modifierFlags, action: action)
    command.wantsPriorityOverSystemBehavior = true
    return command
  }

  static func sequence(input: String, modifiers: UIKeyModifierFlags) -> String? {
    var keyModifiers: TerminalHardwareKeyModifiers = []
    if modifiers.contains(.shift) { keyModifiers.insert(.shift) }
    if modifiers.contains(.control) { keyModifiers.insert(.control) }
    if modifiers.contains(.alternate) { keyModifiers.insert(.alternate) }
    return TerminalHardwareKeyMap.sequence(for: key(for: input), modifiers: keyModifiers)
  }

  private static func key(for input: String) -> TerminalHardwareKey {
    switch input {
    case UIKeyCommand.inputEscape:
      return .escape
    case UIKeyCommand.inputUpArrow:
      return .upArrow
    case UIKeyCommand.inputDownArrow:
      return .downArrow
    case UIKeyCommand.inputRightArrow:
      return .rightArrow
    case UIKeyCommand.inputLeftArrow:
      return .leftArrow
    case "\t":
      return .tab
    case UIKeyCommand.inputDelete:
      return .forwardDelete
    case UIKeyCommand.inputHome:
      return .home
    case UIKeyCommand.inputEnd:
      return .end
    case UIKeyCommand.inputPageUp:
      return .pageUp
    case UIKeyCommand.inputPageDown:
      return .pageDown
    default:
      return .character(input)
    }
  }
}

private enum TerminalInputSequence {
  /// Terminal Enter is carriage return. Sending line feed instead is Ctrl+J,
  /// which raw-mode TUIs may interpret as the literal J key.
  static let carriageReturn = "\r"

  static func normalizingReturn(_ input: String) -> String {
    switch input {
    case "\n", "\r\n":
      return carriageReturn
    default:
      return input
    }
  }
}

private final class TerminalInputField: UITextField {
  var onDeleteBackward: (() -> Void)?
  var onInsert: ((String) -> Void)?

  private static let hardwareKeyCommands = TerminalHardwareKeyEncoder.makeKeyCommands(
    action: #selector(handleHardwareKeyCommand(_:))
  )

  override var keyCommands: [UIKeyCommand]? {
    Self.hardwareKeyCommands
  }

  override func deleteBackward() {
    // Text in the field is mirrored to the PTY, so its deletion arrives as a field change;
    // only a Backspace with nothing left to delete is sent here.
    let wasEmpty = (text ?? "").isEmpty && markedTextRange == nil
    super.deleteBackward()
    if wasEmpty {
      onDeleteBackward?()
    }
  }

  @objc
  private func handleHardwareKeyCommand(_ command: UIKeyCommand) {
    guard let input = command.input else { return }
    guard let sequence = TerminalHardwareKeyEncoder.sequence(
      input: input,
      modifiers: command.modifierFlags
    ) else { return }
    onInsert?(sequence)
  }
}

private enum TerminalAppearanceScheme: String {
  case light
  case dark

  init(value: String) {
    self = TerminalAppearanceScheme(rawValue: value) ?? .dark
  }

  var ghosttyColorScheme: ghostty_color_scheme_e {
    switch self {
    case .light:
      return GHOSTTY_COLOR_SCHEME_LIGHT
    case .dark:
      return GHOSTTY_COLOR_SCHEME_DARK
    }
  }
}

private extension UIColor {
  convenience init(hexString: String) {
    let sanitized = hexString.replacingOccurrences(of: "#", with: "")
    let value = Int(sanitized, radix: 16) ?? 0
    self.init(
      red: CGFloat((value >> 16) & 0xFF) / 255,
      green: CGFloat((value >> 8) & 0xFF) / 255,
      blue: CGFloat(value & 0xFF) / 255,
      alpha: 1
    )
  }
}

private final class ConvergenceDisplayLinkProxy: NSObject {
  weak var target: GoatTerminalCoreView?

  init(target: GoatTerminalCoreView) {
    self.target = target
  }

  @objc
  func handleTick(_ displayLink: CADisplayLink) {
    guard let target else {
      displayLink.invalidate()
      return
    }
    target.handleConvergenceDisplayLinkTick(displayLink)
  }
}

public final class GoatTerminalCoreView: UIView, UITextFieldDelegate {
  private static let minimumVerticalScrollStepPoints: CGFloat = 18
  private static let verticalScrollStepMultiplier: CGFloat = 1.15

  private let terminalViewport = UIView()
  private let inputField = TerminalInputField()
  private let focusTapGesture = UITapGestureRecognizer()
  private let scrollPanGesture = UIPanGestureRecognizer()
  private var lastViewportSize: CGSize = .zero
  private var lastContentScale: CGFloat = 0
  private var lastReportedGrid: (cols: Int, rows: Int)?
  private var lastAppliedBuffer = ""
  private var streamedOutput: TerminalOutputBuffer?
  private var pendingVerticalScrollPoints: CGFloat = 0
  private var app: ghostty_app_t?
  private var surface: ghostty_surface_t?
  private var isCreatingSurface = false
  private var surfaceCreationFailed = false
  private var appearance = TerminalAppearanceScheme.dark
  private var backgroundColorValue = UIColor(hexString: "#24292e")
  private var inputMirror = TerminalTextInputMirror()
  private var visibility = TerminalSurfaceVisibilityTracker()
  /// Output arrived while the surface was occluded; it draws once it shows again.
  private var drawPending = false
  /// Bounded display-link guard that re-draws after resize until the IOSurface layer settles.
  private var resizeConvergence = TerminalResizeConvergenceTracker()
  private var convergenceDisplayLink: CADisplayLink?
  private var targetSurfacePointSize: CGSize = .zero
  private var lifecycleObservers: [NSObjectProtocol] = []

  public var onInput: (([String: Any]) -> Void)?
  public var onResize: (([String: Any]) -> Void)?
  public var onCapture: (([String: Any]) -> Void)?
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
  private var hasPendingBuffer = false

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
    scrollPanGesture.maximumNumberOfTouches = 1
    scrollPanGesture.cancelsTouchesInView = false
    terminalViewport.addGestureRecognizer(scrollPanGesture)

    addSubview(terminalViewport)
    addSubview(inputField)

    // A backgrounded app must not render: Metal work from the background is refused and burns battery.
    _ = visibility.apply { $0.appInBackground = UIApplication.shared.applicationState == .background }
    let center = NotificationCenter.default
    lifecycleObservers = [
      center.addObserver(forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: .main) { [weak self] _ in
        self?.updateVisibility { $0.appInBackground = true }
      },
      center.addObserver(forName: UIApplication.willEnterForegroundNotification, object: nil, queue: .main) { [weak self] _ in
        self?.updateVisibility { $0.appInBackground = false }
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

  deinit {
    stopConvergenceDisplayLink()
    lifecycleObservers.forEach { NotificationCenter.default.removeObserver($0) }
    destroySurface()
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
  private func handleInputEditingChanged() {
    let text = inputField.text ?? ""
    emitInput(inputMirror.update(to: text))
    // Marked text (kana, pinyin) is still being revised; keep all of it until it commits.
    guard inputField.markedTextRange == nil,
          let kept = TerminalTextInputMirror.retainedContext(of: text) else { return }
    inputField.text = kept
    inputMirror.reset(to: kept)
  }

  @objc
  private func resetInputContext() {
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
  private func handleViewportTap() {
    requestKeyboardFocus()
  }

  @objc
  private func handleViewportPan(_ gesture: UIPanGestureRecognizer) {
    guard let surface else { return }

    let location = gesture.location(in: terminalViewport)
    ghostty_surface_mouse_pos(
      surface,
      Double(location.x * contentScaleFactor),
      Double(location.y * contentScaleFactor),
      GHOSTTY_MODS_NONE
    )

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
  private func handleInputEditingDidBegin() {
    textInputModeDidChange()
  }

  private func createSurfaceIfPossible() {
    guard surface == nil, app == nil, !isCreatingSurface, !surfaceCreationFailed else { return }
    guard terminalViewport.bounds.width > 0, terminalViewport.bounds.height > 0 else { return }
    guard GhosttyRuntime.ensureInitialized() else {
      surfaceCreationFailed = true
      return
    }

    isCreatingSurface = true
    defer { isCreatingSurface = false }

    var runtimeConfig = ghostty_runtime_config_s(
      userdata: Unmanaged.passUnretained(self).toOpaque(),
      supports_selection_clipboard: false,
      wakeup_cb: { _ in },
      action_cb: { _, _, _ in false },
      read_clipboard_cb: { _, _, _, _, _, _ in GHOSTTY_CLIPBOARD_READ_UNSUPPORTED },
      confirm_read_clipboard_cb: { _, _, _, _ in },
      write_clipboard_cb: { _, _, _, _, _ in },
      close_surface_cb: { _, _ in }
    )

    guard let config = ghostty_config_new() else {
      surfaceCreationFailed = true
      return
    }
    loadThemeConfig(into: config)
    ghostty_config_finalize(config)
    defer { ghostty_config_free(config) }

    guard let createdApp = ghostty_app_new(&runtimeConfig, config) else {
      surfaceCreationFailed = true
      return
    }

    var surfaceConfig = ghostty_surface_config_new()
    surfaceConfig.platform_tag = GHOSTTY_PLATFORM_IOS
    surfaceConfig.platform.ios.uiview = Unmanaged.passUnretained(terminalViewport).toOpaque()
    surfaceConfig.userdata = Unmanaged.passUnretained(self).toOpaque()
    surfaceConfig.scale_factor = Double(contentScaleFactor)
    surfaceConfig.font_size = Float(fontSize)
    surfaceConfig.context = GHOSTTY_SURFACE_CONTEXT_WINDOW
    surfaceConfig.use_custom_io = true

    guard let createdSurface = ghostty_surface_new(createdApp, &surfaceConfig) else {
      ghostty_app_free(createdApp)
      surfaceCreationFailed = true
      return
    }

    app = createdApp
    surface = createdSurface
    ghostty_surface_set_occlusion(createdSurface, visibility.surfaceCreated())
    ghostty_app_set_color_scheme(createdApp, appearance.ghosttyColorScheme)
    ghostty_surface_set_color_scheme(createdSurface, appearance.ghosttyColorScheme)
    resizeSurface()
    // A replay repeats old device queries (DA, DSR, OSC colors); answering them would type the
    // replies into the live shell. Feed and write-callback changes run in order on the surface's
    // I/O thread, so a replay fed before the callback is set gets no replies, as on the web.
    if let streamedOutput {
      feedData(streamedOutput.data)
    } else if !hasPendingBuffer {
      feedBuffer(initialBuffer)
    }
    setupWriteCallback()
  }

  private func resetSurface() {
    destroySurface()
    resetInputContext()
    lastAppliedBuffer = ""
    lastViewportSize = .zero
    lastContentScale = 0
    lastReportedGrid = nil
    surfaceCreationFailed = false
    setNeedsLayout()
  }

  private func refreshSurface() {
    resetSurface()
    createSurfaceIfPossible()
  }

  private func destroySurface() {
    stopConvergenceDisplayLink()
    resizeConvergence.cancel()
    targetSurfacePointSize = .zero
    if let surface {
      ghostty_surface_set_write_callback(surface, nil, nil)
      ghostty_surface_free(surface)
    }
    if let app {
      ghostty_app_free(app)
    }
    surface = nil
    app = nil
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    terminalViewport.layer.sublayers?.forEach { $0.removeFromSuperlayer() }
    CATransaction.commit()
  }

  public func applyPendingBuffer() {
    guard hasPendingBuffer else { return }
    hasPendingBuffer = false
    applyRemoteBuffer(initialBuffer)
  }

  private func applyRemoteBuffer(_ buffer: String) {
    guard streamedOutput == nil else { return }
    guard surface != nil else {
      createSurfaceIfPossible()
      return
    }

    if buffer.isEmpty {
      feedData(Data("\u{1B}[3J\u{1B}[H\u{1B}[2J".utf8))
      lastAppliedBuffer = ""
      return
    }

    if buffer.hasPrefix(lastAppliedBuffer) {
      let suffix = String(buffer.dropFirst(lastAppliedBuffer.count))
      feedData(Data(suffix.utf8))
      lastAppliedBuffer = buffer
      return
    }

    resetSurface()
    createSurfaceIfPossible()
  }

  public func writeOutput(_ data: String, reset: Bool) {
    let output = streamedOutput ?? TerminalOutputBuffer()
    let bytes = Data(data.utf8)
    output.write(bytes, reset: reset)
    streamedOutput = output
    if reset {
      refreshSurface()
    } else if surface == nil {
      createSurfaceIfPossible()
    } else {
      feedData(bytes)
    }
  }

  private func feedBuffer(_ buffer: String) {
    guard !buffer.isEmpty else { return }
    feedData(Data(buffer.utf8))
    lastAppliedBuffer = buffer
  }

  private func feedData(_ data: Data) {
    guard let surface, !data.isEmpty else { return }

    data.withUnsafeBytes { buffer in
      guard let pointer = buffer.baseAddress?.assumingMemoryBound(to: UInt8.self) else {
        return
      }
      ghostty_surface_feed_data(surface, pointer, buffer.count)
    }

    redrawSurface()
  }

  private func setupWriteCallback() {
    guard let surface else { return }

    let userdata = Unmanaged.passUnretained(self).toOpaque()
    ghostty_surface_set_write_callback(surface, { userdata, data, len in
      guard let userdata, let data, len > 0 else { return }
      let view = Unmanaged<GoatTerminalCoreView>.fromOpaque(userdata).takeUnretainedValue()
      let bytes = Data(bytes: data, count: len)
      guard let input = String(data: bytes, encoding: .utf8), !input.isEmpty else { return }

      DispatchQueue.main.async {
        view.emitInput(input)
      }
    }, userdata)
  }

  private func resizeSurface() {
    guard let surface else {
      emitEstimatedResize()
      return
    }

    let scale = contentScaleFactor
    let width = UInt32(max(floor(terminalViewport.bounds.width * scale), 1))
    let height = UInt32(max(floor(terminalViewport.bounds.height * scale), 1))

    terminalViewport.contentScaleFactor = scale
    ghostty_surface_set_content_scale(surface, Double(scale), Double(scale))
    ghostty_surface_set_size(surface, width, height)
    let fitted = ghostty_surface_size(surface)
    let fittedCols = max(1, Int(fitted.columns))
    let fittedRows = max(1, Int(fitted.rows))
    var surfaceWidth = width
    var surfaceHeight = height
    if sharedGrid.count == 2, sharedGrid[0] > 0, sharedGrid[1] > 0 {
      surfaceWidth -= UInt32(max(fittedCols - sharedGrid[0], 0)) * fitted.cell_width_px
      surfaceHeight -= UInt32(max(fittedRows - sharedGrid[1], 0)) * fitted.cell_height_px
      if surfaceWidth != width || surfaceHeight != height {
        ghostty_surface_set_size(surface, surfaceWidth, surfaceHeight)
      }
    }
    let targetPointSize = CGSize(
      width: CGFloat(surfaceWidth) / scale,
      height: CGFloat(surfaceHeight) / scale
    )
    targetSurfacePointSize = targetPointSize
    configureIOSurfaceLayers(size: targetPointSize)
    redrawSurface()
    armResizeConvergence(pixelWidth: Int(surfaceWidth), pixelHeight: Int(surfaceHeight))
    emitResize(cols: fittedCols, rows: fittedRows)
  }

  private func armResizeConvergence(pixelWidth: Int, pixelHeight: Int) {
    guard surface != nil else { return }
    let armed = resizeConvergence.beginResize(
      pixelWidth: pixelWidth,
      pixelHeight: pixelHeight,
      now: CACurrentMediaTime()
    )
    guard armed else {
      stopConvergenceDisplayLink()
      return
    }
    guard visibility.state.visible else {
      resizeConvergence.pauseForOcclusion()
      stopConvergenceDisplayLink()
      drawPending = true
      return
    }
    startConvergenceDisplayLinkIfNeeded()
  }

  private func startConvergenceDisplayLinkIfNeeded() {
    guard convergenceDisplayLink == nil, visibility.state.visible, surface != nil else { return }
    let proxy = ConvergenceDisplayLinkProxy(target: self)
    let displayLink = CADisplayLink(target: proxy, selector: #selector(ConvergenceDisplayLinkProxy.handleTick(_:)))
    displayLink.add(to: .main, forMode: .common)
    convergenceDisplayLink = displayLink
  }

  private func stopConvergenceDisplayLink() {
    convergenceDisplayLink?.invalidate()
    convergenceDisplayLink = nil
  }

  private func observedIOSurfaceLayerPixelSize() -> (width: Int, height: Int) {
    let targetLayer = terminalViewport.layer.sublayers?.first ?? terminalViewport.layer
    let layerScale = targetLayer.contentsScale > 0 ? targetLayer.contentsScale : contentScaleFactor
    let width = Int((targetLayer.bounds.width * layerScale).rounded())
    let height = Int((targetLayer.bounds.height * layerScale).rounded())
    return (width, height)
  }

  fileprivate func handleConvergenceDisplayLinkTick(_ displayLink: CADisplayLink) {
    guard surface != nil else {
      resizeConvergence.cancel()
      stopConvergenceDisplayLink()
      return
    }
    let observed = observedIOSurfaceLayerPixelSize()
    let action = resizeConvergence.tick(
      now: CACurrentMediaTime(),
      visible: visibility.state.visible,
      layerPixelWidth: observed.width,
      layerPixelHeight: observed.height
    )
    switch action {
    case .redrawAndContinue:
      if targetSurfacePointSize.width > 0, targetSurfacePointSize.height > 0 {
        configureIOSurfaceLayers(size: targetSurfacePointSize)
      }
      redrawSurface()
    case .redrawAndStop:
      if targetSurfacePointSize.width > 0, targetSurfacePointSize.height > 0 {
        configureIOSurfaceLayers(size: targetSurfacePointSize)
      }
      redrawSurface()
      stopConvergenceDisplayLink()
    case .pause:
      drawPending = true
      stopConvergenceDisplayLink()
    case .stop:
      stopConvergenceDisplayLink()
    }
  }

  private func redrawSurface() {
    guard let surface else { return }
    // Output still feeds the terminal while occluded; only the draw waits for the surface to show.
    guard visibility.state.visible else {
      drawPending = true
      return
    }
    drawPending = false
    ghostty_surface_refresh(surface)
    ghostty_surface_draw(surface)
    markIOSurfaceLayersForDisplay()
  }

  private func updateVisibility(_ change: (inout TerminalSurfaceVisibility) -> Void) {
    guard let visible = visibility.apply(change) else { return }
    if !visible {
      resizeConvergence.pauseForOcclusion()
      stopConvergenceDisplayLink()
    }
    guard let surface else { return }
    ghostty_surface_set_occlusion(surface, visible)
    if visible {
      let resumedConvergence = resizeConvergence.resumeAfterOcclusion(now: CACurrentMediaTime())
      if drawPending || resumedConvergence {
        if targetSurfacePointSize.width > 0, targetSurfacePointSize.height > 0 {
          configureIOSurfaceLayers(size: targetSurfacePointSize)
        }
        redrawSurface()
      }
      if resumedConvergence {
        startConvergenceDisplayLinkIfNeeded()
      }
    }
  }

  private func emitEstimatedResize() {
    guard bounds.width > 0, bounds.height > 0 else { return }

    let cellWidth = max(fontSize * 0.62, 1)
    let cellHeight = max(fontSize * 1.35, 1)
    let cols = max(20, min(400, Int(bounds.width / cellWidth)))
    let terminalHeight = max(bounds.height, 0)
    let rows = max(5, min(200, Int(terminalHeight / cellHeight)))
    emitResize(cols: cols, rows: rows)
  }

  private func emitResize(cols: Int, rows: Int) {
    guard lastReportedGrid?.cols != cols || lastReportedGrid?.rows != rows else {
      return
    }

    lastReportedGrid = (cols, rows)
    onResize?([
      "cols": cols,
      "rows": rows,
    ])
  }

  private func updateContentScale() {
    // The trait collection follows the scene the view is in, which matters once
    // iPhone apps run resizable and on external displays; UIScreen.main does not.
    let scale = traitCollection.displayScale
    if contentScaleFactor != scale {
      contentScaleFactor = scale
    }
  }

  private func requestKeyboardFocus() {
    guard window != nil, !readOnly else { return }
    inputField.becomeFirstResponder()
    textInputModeDidChange()
  }

  private func emitInput(_ data: String) {
    guard !readOnly, !data.isEmpty else { return }
    onInput?(["data": data])
  }

  private func textInputModeDidChange() {
    guard let app else { return }
    ghostty_app_keyboard_changed(app)
  }

  private func configureIOSurfaceLayers(size: CGSize) {
    let targetBounds = CGRect(origin: .zero, size: size)
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    terminalViewport.layer.sublayers?.forEach { sublayer in
      sublayer.frame = targetBounds
      sublayer.contentsScale = contentScaleFactor
    }
    CATransaction.commit()
  }

  private func markIOSurfaceLayersForDisplay() {
    terminalViewport.layer.setNeedsDisplay()
    terminalViewport.layer.sublayers?.forEach { layer in
      layer.setNeedsDisplay()
    }
  }

  private func applyTheme() {
    backgroundColor = backgroundColorValue
    terminalViewport.backgroundColor = backgroundColorValue
  }

  private func loadThemeConfig(into config: ghostty_config_t) {
    guard let path = writeThemeConfigFile() else { return }
    path.withCString { cString in
      ghostty_config_load_file(config, cString)
    }
  }

  private func writeThemeConfigFile() -> String? {
    guard !themeConfig.isEmpty else { return nil }
    let configContents = themeConfig
    let url = URL(fileURLWithPath: NSTemporaryDirectory())
      .appendingPathComponent("goat-terminal-theme-\(appearance.rawValue).ghostty")

    do {
      if let existing = try? String(contentsOf: url, encoding: .utf8), existing == configContents {
        return url.path
      }

      try configContents.write(to: url, atomically: true, encoding: .utf8)
      return url.path
    } catch {
      return nil
    }
  }
}
#endif
