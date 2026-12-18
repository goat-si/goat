#if canImport(UIKit)
import UIKit
import UniformTypeIdentifiers

private struct ComposerTokenPayload: Decodable, Equatable {
  let type: String
  let source: String
  let label: String
  let iconUri: String?
  let accent: String?
  let tintsIcon: Bool?
  let detail: String?
  var start: Int
  var end: Int

  func rendersLike(_ other: Self) -> Bool {
    var atSameOffset = other
    atSameOffset.start = start
    atSameOffset.end = end
    // Canonically equivalent sources can have different UTF-16 offsets.
    return self == atSameOffset && source.utf16.elementsEqual(other.source.utf16)
  }
}

private struct ComposerSelectionPayload: Decodable, Equatable {
  let start: Int
  let end: Int
}

private struct ComposerControlledDocumentPayload: Decodable {
  let value: String
  let selection: ComposerSelectionPayload?
  let tokensJson: String
  let mostRecentEventCount: Int
  let isNativeEcho: Bool
  /// Bumped by JS each time its owner replaces the text itself (Send clears the box); 0 when none.
  let replaceRevision: Int?
  /// With a replacement: the text JS last saw in the box. Typing native appended after it, which JS
  /// never saw, is kept after the replaced value.
  let replaceBase: String?
}

private struct ComposerThemePayload: Decodable {
  let text: String
  let placeholder: String
  let tint: String?
}

private enum ComposerEnterBehavior: String {
  case send
  case newline
}

private final class ComposerTextAttachment: NSTextAttachment {
  let token: ComposerTokenPayload
  var source: String { token.source }
  var label: String { token.label }

  init(token: ComposerTokenPayload, image: UIImage, size: CGSize, baselineOffset: CGFloat) {
    self.token = token
    super.init(data: nil, ofType: nil)
    self.image = image
    bounds = CGRect(x: 0, y: baselineOffset, width: size.width, height: size.height)
  }

  required init?(coder: NSCoder) {
    nil
  }
}

private final class ComposerContextAccessibilityElement: UIAccessibilityElement {
  var activate: (() -> Bool)?

  override func accessibilityActivate() -> Bool {
    activate?() ?? false
  }
}

private final class ComposerTextView: UITextView {
  private static let pastedImageDirectoryName = "t3-composer-paste" // goat-rename: legacy
  private static let stalePastedImageAge: TimeInterval = 60 * 60
  private static let pasteIOQueue = DispatchQueue(label: "si.goat.composer-editor.paste-io", qos: .utility)
  /// Room beside the text for the caret. Without it a line that fills the width (Hangul,
  /// kana and Han glyphs are all one em, so they often end flush) puts the caret on the
  /// clipped border instead of inside the box.
  static let caretGutter: CGFloat = 2
  private static let readOnlyActions = Set([
    "cut:",
    "delete:",
    "paste:",
    "redo:",
    "toggleBoldface:",
    "toggleItalics:",
    "toggleUnderline:",
    "undo:",
  ])

  var onPasteImages: (([String]) -> Void)?
  var onPasteContext: (([String: String]) -> Void)?
  var onPasteText: ((String, NSRange) -> Void)?
  var clipboardFragment = ""
  var onSubmit: ((Bool) -> Void)?
  var isReadOnly = false
  var textPasteThresholdBytes = 0
  var textPasteThresholdLines = 0
  var maxInputChars = Int.max
  var enterBehavior: ComposerEnterBehavior = .send
  /// JS supplies the actual send outcomes so the iPad Command-hold HUD names the configured actions.
  var submitTitle = "Send Message"
  var alternateSubmitTitle = "Send Message"
  private var bypassTextPasteInterception = false

  override var keyCommands: [UIKeyCommand]? {
    var commands = super.keyCommands ?? []
    guard !isReadOnly, markedTextRange == nil else { return commands }
    if enterBehavior == .send {
      let submitOnReturn = UIKeyCommand(
        input: "\r",
        modifierFlags: [],
        action: #selector(submitMessage(_:))
      )
      submitOnReturn.discoverabilityTitle = submitTitle
      submitOnReturn.wantsPriorityOverSystemBehavior = true
      commands.append(submitOnReturn)

      let submitAlternate = UIKeyCommand(
        input: "\r",
        modifierFlags: .command,
        action: #selector(submitMessageAlternate(_:))
      )
      submitAlternate.discoverabilityTitle = alternateSubmitTitle
      submitAlternate.wantsPriorityOverSystemBehavior = true
      commands.append(submitAlternate)

      let newline = UIKeyCommand(
        input: "\r",
        modifierFlags: .shift,
        action: #selector(insertNewline(_:))
      )
      newline.discoverabilityTitle = "New Line"
      newline.wantsPriorityOverSystemBehavior = true
      commands.append(newline)
    } else {
      let submit = UIKeyCommand(
        input: "\r",
        modifierFlags: .command,
        action: #selector(submitMessage(_:))
      )
      submit.discoverabilityTitle = submitTitle
      submit.wantsPriorityOverSystemBehavior = true
      commands.append(submit)

      let submitAlternate = UIKeyCommand(
        input: "\r",
        modifierFlags: [.command, .shift],
        action: #selector(submitMessageAlternate(_:))
      )
      submitAlternate.discoverabilityTitle = alternateSubmitTitle
      submitAlternate.wantsPriorityOverSystemBehavior = true
      commands.append(submitAlternate)
    }
    if textPasteThresholdBytes > 0 || textPasteThresholdLines > 0 {
      let pasteAsText = UIKeyCommand(
        input: "v",
        modifierFlags: [.command, .shift],
        action: #selector(pasteInline(_:))
      )
      pasteAsText.discoverabilityTitle = "Paste as Text"
      pasteAsText.wantsPriorityOverSystemBehavior = true
      commands.append(pasteAsText)
    }
    return commands
  }

  @objc private func submitMessage(_ sender: UIKeyCommand) {
    guard !isReadOnly, markedTextRange == nil else { return }
    onSubmit?(false)
  }

  @objc private func submitMessageAlternate(_ sender: UIKeyCommand) {
    guard !isReadOnly, markedTextRange == nil else { return }
    onSubmit?(true)
  }

  @objc private func insertNewline(_ sender: UIKeyCommand) {
    guard !isReadOnly, markedTextRange == nil else { return }
    insertText("\n")
  }

  @objc private func pasteInline(_ sender: UIKeyCommand) {
    guard !isReadOnly else {
      return
    }
    bypassTextPasteInterception = true
    defer { bypassTextPasteInterception = false }
    paste(sender)
  }

  override func canPerformAction(_ action: Selector, withSender sender: Any?) -> Bool {
    if action == #selector(submitMessage(_:)) || action == #selector(insertNewline(_:)) {
      return isEditable && !isReadOnly && markedTextRange == nil
    }
    if isReadOnly && Self.readOnlyActions.contains(NSStringFromSelector(action)) {
      return false
    }
    if action == #selector(paste(_:)) {
      let pasteboard = UIPasteboard.general
      if pasteboard.hasImages ||
        pasteboard.itemProviders.contains(where: Self.canLoadImage) {
        return true
      }
    }
    return super.canPerformAction(action, withSender: sender)
  }

  override func paste(_ sender: Any?) {
    guard !isReadOnly else {
      return
    }
    let pasteboard = UIPasteboard.general
    let context = GoatComposerClipboard.read()
    let html = context["html", default: ""]
    if !context["fragment", default: ""].isEmpty || html.contains("data-t3-context-fragment=") || html.contains("data-goat-context-fragment=") { // goat-rename: legacy
      onPasteContext?(context)
      return
    }
    let imageProviders = pasteboard.itemProviders.filter(Self.canLoadImage)
    if !imageProviders.isEmpty {
      loadImages(from: imageProviders)
      return
    }

    let images = pasteboard.images ?? []
    if !images.isEmpty {
      Self.pasteIOQueue.async { [weak self] in
        let urls = Self.writeTemporaryImages(images)
        DispatchQueue.main.async {
          guard let self, !self.isReadOnly else { return }
          if !urls.isEmpty {
            self.onPasteImages?(urls)
          } else if !self.interceptTextPaste(from: UIPasteboard.general) {
            self.pastePlainFallback()
          }
        }
      }
      return
    }
    if !interceptTextPaste(from: pasteboard) {
      super.paste(sender)
    }
  }

  private func pastePlainFallback() {
    super.paste(nil)
  }

  func interceptTextPaste(from pasteboard: UIPasteboard) -> Bool {
    // UIKit pastes all the items, while pasteboard.string covers only the first.
    guard !bypassTextPasteInterception,
          let text = pasteboard.strings?.joined(),
          shouldInterceptTextPaste(text) else {
      return false
    }
    onPasteText?(text, selectedRange)
    return true
  }

  private func countNormalizedLines(_ text: String) -> Int {
    guard !text.isEmpty else { return 0 }
    let normalized = text
      .replacingOccurrences(of: "\r\n", with: "\n")
      .replacingOccurrences(of: "\r", with: "\n")
    let trimmed = normalized.count > 1 && normalized.hasSuffix("\n")
      ? String(normalized.dropLast())
      : normalized
    var lines = 1
    for scalar in trimmed.unicodeScalars where scalar == "\n" {
      lines += 1
    }
    return lines
  }

  private func shouldInterceptTextPaste(_ text: String) -> Bool {
    guard (textPasteThresholdBytes > 0 || textPasteThresholdLines > 0), !text.isEmpty else {
      return false
    }
    let pastedLength = (text as NSString).length
    if textPasteThresholdBytes > 0 &&
      (pastedLength >= textPasteThresholdBytes || text.utf8.count >= textPasteThresholdBytes) {
      return true
    }
    if textPasteThresholdLines > 0 && countNormalizedLines(text) >= textPasteThresholdLines {
      return true
    }
    // Chips occupy one display character but expand to their source in the
    // submitted message. Measure that source, including the replaced selection.
    let sourceLength = sourceOffset(forDisplayOffset: attributedText.length)
    let selectedLength = sourceOffset(forDisplayOffset: NSMaxRange(selectedRange)) -
      sourceOffset(forDisplayOffset: selectedRange.location)
    return sourceLength - selectedLength + pastedLength > maxInputChars
  }

  override func deleteBackward() {
    guard !isReadOnly else {
      return
    }
    guard selectedRange.length == 0, selectedRange.location > 0 else {
      super.deleteBackward()
      return
    }

    let previousOffset = selectedRange.location - 1
    if textStorage.attribute(.attachment, at: previousOffset, effectiveRange: nil)
      is ComposerTextAttachment {
      replaceDisplayRange(NSRange(location: previousOffset, length: 1))
      return
    }

    super.deleteBackward()
  }

  private func replaceDisplayRange(_ range: NSRange) {
    guard let start = position(from: beginningOfDocument, offset: range.location),
          let end = position(from: start, offset: range.length),
          let textRange = textRange(from: start, to: end) else {
      return
    }
    replace(textRange, withText: "")
  }

  static func canLoadImage(_ provider: NSItemProvider) -> Bool {
    provider.hasItemConformingToTypeIdentifier(UTType.gif.identifier) ||
      provider.canLoadObject(ofClass: UIImage.self)
  }

  func loadImages(from providers: [NSItemProvider]) {
    let group = DispatchGroup()
    let lock = NSLock()
    var images = [(data: Data, fileExtension: String)?](repeating: nil, count: providers.count)

    for (index, provider) in providers.enumerated() {
      group.enter()
      let store = { (image: (data: Data, fileExtension: String)?) in
        lock.lock()
        images[index] = image
        lock.unlock()
        group.leave()
      }
      let loadPNG = {
        _ = provider.loadObject(ofClass: UIImage.self) { object, _ in
          store((object as? UIImage)?.pngData().map { ($0, "png") })
        }
      }
      // Decoding a GIF to UIImage keeps only its first frame, so pass its bytes through.
      if provider.hasItemConformingToTypeIdentifier(UTType.gif.identifier) {
        _ = provider.loadDataRepresentation(forTypeIdentifier: UTType.gif.identifier) { data, _ in
          if let data { store((data, "gif")) } else { loadPNG() }
        }
      } else {
        loadPNG()
      }
    }

    group.notify(queue: Self.pasteIOQueue) { [weak self] in
      let items = images.compactMap { $0 }
      let urls = Self.writeTemporaryImages(items)
      guard !urls.isEmpty else { return }
      DispatchQueue.main.async {
        guard let self, !self.isReadOnly else { return }
        self.onPasteImages?(urls)
      }
    }
  }

  override func copy(_ sender: Any?) {
    guard selectedRange.length > 0 else {
      return super.copy(sender)
    }
    GoatComposerClipboard.write(text: serializedText(in: selectedRange), fragment: clipboardFragment)
  }

  override func cut(_ sender: Any?) {
    guard !isReadOnly else {
      return
    }
    guard isEditable, selectedRange.length > 0 else {
      return super.cut(sender)
    }
    copy(sender)
    replaceDisplayRange(selectedRange)
  }

  func serializedText() -> String {
    serializedText(in: NSRange(location: 0, length: attributedText.length))
  }

  func serializedText(in range: NSRange) -> String {
    guard range.length > 0 else {
      return ""
    }

    let source = NSMutableString()
    let nsString = attributedText.string as NSString
    var cursor = range.location
    let end = NSMaxRange(range)
    attributedText.enumerateAttribute(.attachment, in: range) { value, attachmentRange, _ in
      if attachmentRange.location > cursor {
        source.append(
          nsString.substring(
            with: NSRange(location: cursor, length: attachmentRange.location - cursor)
          )
        )
      }
      if let attachment = value as? ComposerTextAttachment {
        source.append(attachment.source)
      } else {
        source.append(nsString.substring(with: attachmentRange))
      }
      cursor = NSMaxRange(attachmentRange)
    }
    if cursor < end {
      source.append(nsString.substring(with: NSRange(location: cursor, length: end - cursor)))
    }
    return source as String
  }

  func sourceOffset(forDisplayOffset displayOffset: Int) -> Int {
    let boundedOffset = max(0, min(attributedText.length, displayOffset))
    if boundedOffset == 0 {
      return 0
    }

    var sourceOffset = 0
    let range = NSRange(location: 0, length: boundedOffset)
    attributedText.enumerateAttribute(.attachment, in: range) { value, attributeRange, _ in
      if let attachment = value as? ComposerTextAttachment {
        sourceOffset += (attachment.source as NSString).length
      } else {
        sourceOffset += attributeRange.length
      }
    }
    return sourceOffset
  }

  private static func writeTemporaryImages(_ images: [UIImage]) -> [String] {
    let encoded = images.compactMap { image in
      image.pngData().map { (data: $0, fileExtension: "png") }
    }
    return writeTemporaryImages(encoded)
  }

  private static func writeTemporaryImages(_ items: [(data: Data, fileExtension: String)]) -> [String] {
    guard !items.isEmpty else { return [] }
    let directory = FileManager.default.temporaryDirectory
      .appendingPathComponent(pastedImageDirectoryName, isDirectory: true)
    do {
      try FileManager.default.createDirectory(
        at: directory,
        withIntermediateDirectories: true
      )
      removeStaleTemporaryImages(in: directory)
      var urls: [String] = []
      urls.reserveCapacity(items.count)
      for item in items {
        let url = directory.appendingPathComponent("\(UUID().uuidString).\(item.fileExtension)")
        if (try? item.data.write(to: url, options: .atomic)) != nil {
          urls.append(url.absoluteString)
        }
      }
      return urls
    } catch {
      return []
    }
  }

  private static func removeStaleTemporaryImages(in directory: URL) {
    let cutoff = Date().addingTimeInterval(-stalePastedImageAge)
    guard let urls = try? FileManager.default.contentsOfDirectory(
      at: directory,
      includingPropertiesForKeys: [.contentModificationDateKey, .isRegularFileKey],
      options: [.skipsHiddenFiles]
    ) else {
      return
    }

    for url in urls {
      guard
        let values = try? url.resourceValues(
          forKeys: [.contentModificationDateKey, .isRegularFileKey]
        ),
        values.isRegularFile == true,
        let modifiedAt = values.contentModificationDate,
        modifiedAt < cutoff
      else {
        continue
      }
      try? FileManager.default.removeItem(at: url)
    }
  }
}

public final class GoatComposerEditorCoreView: UIView, UITextViewDelegate, UITextDropDelegate, UIGestureRecognizerDelegate {
  private let textView = ComposerTextView()
  private let placeholderLabel = UILabel()
  private var value = ""
  private var tokensJson = "[]"
  private var tokens: [ComposerTokenPayload] = []
  private var requestedSelection: ComposerSelectionPayload?
  /// The source text a caret request was made against, kept while IME composition defers it.
  private var requestedSelectionValue: String?
  private var theme = ComposerThemePayload(
    text: "#262626",
    placeholder: "#8e8e93",
    tint: nil
  )
  private var fontFamily = "System"
  private var fontSize: CGFloat = 14
  private var lineHeight: CGFloat = 20
  private var contentInsetVertical: CGFloat = 0
  private var shouldAutoFocus = false
  private var didAutoFocus = false
  private var isReadOnly = false
  private var isApplyingControlledValue = false
  private var nativeEventCount = 0
  /// The owner's last replacement this view applied; every edit event reports it.
  private var lastAppliedReplaceRevision = 0
  private static let iconCacheCostLimit = 4 * 1024 * 1024
  private static let iconCacheCountLimit = 64
  private static let maxIconPixelDimension: CGFloat = 128
  private static let iconRequestTimeoutSeconds: TimeInterval = 5.0
  private static let iconIOQueue = DispatchQueue(label: "si.goat.composer-editor.icon-io", qos: .utility)

  private var lastContentSize = CGSize.zero
  private let iconImages: NSCache<NSString, UIImage> = {
    let cache = NSCache<NSString, UIImage>()
    cache.totalCostLimit = GoatComposerEditorCoreView.iconCacheCostLimit
    cache.countLimit = GoatComposerEditorCoreView.iconCacheCountLimit
    return cache
  }()
  private var pendingIconUris = Set<String>()
  private var iconTasks: [String: URLSessionDataTask] = [:]
  private var isRedrawingForLoadedIcon = false
  private var memoryWarningObserver: NSObjectProtocol?
  private var chipsNeedMeasuredWidth = false
  private var hasDeferredChipRedraw = false
  private var hasDeferredForcedRebuild = false
  private var pendingContentOffset: CGPoint?
  private var needsSelectionReveal = false
  private var selectionBeforeFocusingTap: (selection: ComposerSelectionPayload, value: String)?

  public var onComposerChange: (([String: Any]) -> Void)?
  public var onComposerSelectionChange: (([String: Any]) -> Void)?
  public var onComposerFocus: (() -> Void)?
  public var onComposerBlur: (() -> Void)?
  public var onComposerSubmit: (([String: Any]) -> Void)?
  public var onComposerPasteImages: (([String: Any]) -> Void)?
  public var onComposerContextPress: (([String: Any]) -> Void)?
  public var onComposerPasteContext: (([String: Any]) -> Void)?
  public var onComposerPasteText: (([String: Any]) -> Void)?
  public var onComposerContentSizeChange: (([String: Any]) -> Void)?

  public override init(frame: CGRect = .zero) {
    super.init(frame: frame)

    clipsToBounds = true
    textView.clipsToBounds = true
    textView.delegate = self
    textView.textDropDelegate = self
    textView.backgroundColor = .clear
    textView.textContainerInset = UIEdgeInsets(top: 0, left: ComposerTextView.caretGutter, bottom: 0, right: ComposerTextView.caretGutter)
    textView.textContainer.lineFragmentPadding = 0
    textView.keyboardDismissMode = .interactive
    textView.alwaysBounceVertical = false
    textView.showsVerticalScrollIndicator = true
    textView.adjustsFontForContentSizeCategory = true
    textView.onPasteImages = { [weak self] urls in
      self?.onComposerPasteImages?(["uris": urls])
    }
    textView.onPasteContext = { [weak self] context in
      guard let self else { return }
      let metadata: [String: Any] = context
      let payload = self.nativeEditPayload(value: self.textView.serializedText())
      self.onComposerPasteContext?(metadata.merging(payload) { _, edit in edit })
    }
    textView.onPasteText = { [weak self] text, _ in
      guard let self else { return }
      var payload = self.nativeEditPayload(value: self.textView.serializedText())
      payload["text"] = text
      self.onComposerPasteText?(payload)
    }
    textView.onSubmit = { [weak self] alternate in
      self?.onComposerSubmit?(["alternate": alternate])
    }
    let contextTap = UITapGestureRecognizer(target: self, action: #selector(openContext(_:)))
    contextTap.cancelsTouchesInView = false
    contextTap.delegate = self
    textView.addGestureRecognizer(contextTap)
    addSubview(textView)

    placeholderLabel.numberOfLines = 0
    placeholderLabel.adjustsFontForContentSizeCategory = true
    addSubview(placeholderLabel)
    applyTypography()
    applyTheme()
    memoryWarningObserver = NotificationCenter.default.addObserver(
      forName: UIApplication.didReceiveMemoryWarningNotification,
      object: nil,
      queue: .main
    ) { [weak self] _ in
      self?.iconImages.removeAllObjects()
    }
  }

  deinit {
    if let observer = memoryWarningObserver {
      NotificationCenter.default.removeObserver(observer)
    }
    for task in iconTasks.values {
      task.cancel()
    }
    iconTasks.removeAll()
    iconImages.removeAllObjects()
  }

  public var iconCacheCostLimitForTesting: Int { iconImages.totalCostLimit }

  public func cachedIconImageForTesting(_ uri: String) -> UIImage? {
    iconImages.object(forKey: uri as NSString)
  }

  @objc private func openContext(_ recognizer: UITapGestureRecognizer) {
    guard let (index, attachment) = contextAttachment(at: recognizer.location(in: textView)) else {
      textView.becomeFirstResponder()
      if selectionBeforeFocusingTap != nil {
        // UIKit places the caret from its own tap recognizer during this same touch.
        DispatchQueue.main.async { [weak self] in
          self?.restoreSelectionBeforeFocusingTap()
        }
      }
      return
    }
    openContext(index: index, attachment: attachment)
  }

  private func openContext(index: Int, attachment: ComposerTextAttachment) {
    let start = textView.sourceOffset(forDisplayOffset: index)
    onComposerContextPress?(["source": attachment.source, "start": start, "end": start + (attachment.source as NSString).length])
  }

  public override var accessibilityElements: [Any]? {
    get {
      var elements: [Any] = [textView]
      let layout = textView.layoutManager
      textView.textStorage.enumerateAttribute(.attachment, in: NSRange(location: 0, length: textView.textStorage.length)) { value, range, _ in
        guard let attachment = value as? ComposerTextAttachment else { return }
        let glyphRange = layout.glyphRange(forCharacterRange: range, actualCharacterRange: nil)
        let rect = layout.boundingRect(forGlyphRange: glyphRange, in: textView.textContainer)
          .offsetBy(dx: textView.textContainerInset.left, dy: textView.textContainerInset.top)
        guard rect.intersects(textView.bounds) else { return }
        let element = ComposerContextAccessibilityElement(accessibilityContainer: self)
        element.accessibilityLabel = attachment.label
        element.accessibilityTraits = .button
        element.accessibilityFrameInContainerSpace = textView.convert(rect, to: self)
        element.activate = { [weak self] in
          guard let self, range.location < self.textView.textStorage.length,
                self.textView.textStorage.attribute(.attachment, at: range.location, effectiveRange: nil) as? ComposerTextAttachment === attachment else { return false }
          self.openContext(index: range.location, attachment: attachment)
          return true
        }
        elements.append(element)
      }
      return elements
    }
    set { super.accessibilityElements = newValue }
  }

  public func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldReceive touch: UITouch) -> Bool {
    // The collapsed editor only shows the draft's first line, so a tap that expands an
    // overflowing draft returns to the caret it was left at instead of moving it there.
    let collapsedOverflow = !textView.isFirstResponder && !textView.isScrollEnabled && draftOverflowsBounds()
    selectionBeforeFocusingTap = collapsedOverflow ? (sourceSelection(), value) : nil
    return true
  }

  public func gestureRecognizer(_ gestureRecognizer: UIGestureRecognizer, shouldRecognizeSimultaneouslyWith otherGestureRecognizer: UIGestureRecognizer) -> Bool {
    true
  }

  public func textView(_ textView: UITextView, shouldInteractWith textAttachment: NSTextAttachment, in characterRange: NSRange, interaction: UITextItemInteraction) -> Bool {
    // A chip is text context, not an image to save to the camera roll.
    !(textAttachment is ComposerTextAttachment)
  }

  private func contextAttachment(at point: CGPoint) -> (Int, ComposerTextAttachment)? {
    let containerPoint = CGPoint(x: point.x - textView.textContainerInset.left, y: point.y - textView.textContainerInset.top)
    let layout = textView.layoutManager
    let index = layout.characterIndex(for: containerPoint, in: textView.textContainer, fractionOfDistanceBetweenInsertionPoints: nil)
    guard index < textView.textStorage.length,
          let attachment = textView.textStorage.attribute(.attachment, at: index, effectiveRange: nil) as? ComposerTextAttachment else { return nil }
    let glyphRange = layout.glyphRange(forCharacterRange: NSRange(location: index, length: 1), actualCharacterRange: nil)
    guard layout.boundingRect(forGlyphRange: glyphRange, in: textView.textContainer).contains(containerPoint) else { return nil }
    return (index, attachment)
  }

  @available(*, unavailable)
  public required init?(coder: NSCoder) {
    fatalError("init(coder:) is unused")
  }

  public override func layoutSubviews() {
    super.layoutSubviews()
    let previousSize = textView.bounds.size
    textView.frame = bounds
    if chipsNeedMeasuredWidth, bounds.width > 0 {
      chipsNeedMeasuredWidth = false
      redrawChips()
    }
    if textView.isScrollEnabled, bounds.width > 0, bounds.height > 0 {
      textView.layoutIfNeeded()
      if let offset = pendingContentOffset {
        let minY = -textView.adjustedContentInset.top
        let maxY = max(minY, textView.contentSize.height - bounds.height + textView.adjustedContentInset.bottom)
        textView.setContentOffset(CGPoint(x: offset.x, y: min(maxY, max(minY, offset.y))), animated: false)
        pendingContentOffset = nil
      }
      if needsSelectionReveal || (previousSize != bounds.size && textView.isFirstResponder) {
        needsSelectionReveal = false
        if let selection = textView.selectedTextRange {
          textView.scrollRectToVisible(textView.caretRect(for: selection.end), animated: false)
        }
      }
    }
    let placeholderX = textView.textContainerInset.left + textView.textContainer.lineFragmentPadding
    let placeholderY = textView.textContainerInset.top
    let placeholderWidth = max(
      0,
      bounds.width - placeholderX - textView.textContainerInset.right -
        textView.textContainer.lineFragmentPadding
    )
    placeholderLabel.frame = CGRect(
      x: placeholderX,
      y: placeholderY,
      width: placeholderWidth,
      height: max(lineHeight, placeholderLabel.font.lineHeight)
    )
    emitContentSizeIfNeeded()
  }

  public func setClipboardFragment(_ fragment: String) {
    textView.clipboardFragment = fragment
  }

  public override func didMoveToWindow() {
    super.didMoveToWindow()
    guard window != nil, shouldAutoFocus, !didAutoFocus else {
      return
    }
    didAutoFocus = true
    DispatchQueue.main.async { [weak self] in
      self?.textView.becomeFirstResponder()
    }
  }

  public func setControlledDocumentJson(_ documentJson: String) {
    guard let document = decode(ComposerControlledDocumentPayload.self, from: documentJson) else {
      return
    }
    // A replacement (Send clearing the box) wins over native events JS has not seen yet: a caret
    // move or a Korean keyboard callback raised while the clear crossed the bridge must not keep the
    // sent text. Events from before it are dropped in JS by the revision they report.
    let replaceRevision = document.replaceRevision ?? lastAppliedReplaceRevision
    let isReplacement = replaceRevision != lastAppliedReplaceRevision
    if !isReplacement {
      guard document.mostRecentEventCount >= nativeEventCount else {
        return
      }
      if document.isNativeEcho && textView.serializedText() != document.value {
        return
      }
    }
    lastAppliedReplaceRevision = replaceRevision
    let keptTyping = isReplacement ? typingAfter(document.replaceBase) : nil
    if tokensJson != document.tokensJson {
      tokensJson = document.tokensJson
      tokens = decode([ComposerTokenPayload].self, from: document.tokensJson) ?? []
    }
    let previousSelection = sourceSelection()
    value = document.value + (keptTyping ?? "")
    // Echoes carry no selection; a caret request still waiting on an IME composition survives them.
    if keptTyping != nil {
      let end = (value as NSString).length
      requestedSelection = ComposerSelectionPayload(start: end, end: end)
      requestedSelectionValue = value
    } else if let selection = document.selection {
      requestedSelection = selection
      requestedSelectionValue = document.value
    }
    applyControlledDocument(replacing: isReplacement)
    applyRequestedSelection()
    cancelFocusingTapRestoreIfSelectionMoved(from: previousSelection)
    if keptTyping != nil {
      // JS dropped the events that carried this typing (they predate the replacement); report it again.
      onComposerChange?(nativeEditPayload(value: textView.serializedText()))
    }
  }

  /// What was typed after `base` (the text JS last saw) when the box still starts with it.
  private func typingAfter(_ base: String?) -> String? {
    guard let base else { return nil }
    let current = textView.serializedText() as NSString
    let baseLength = (base as NSString).length
    guard current.length > baseLength, current.hasPrefix(base) else { return nil }
    return current.substring(from: baseLength)
  }

  public func setThemeJson(_ themeJson: String) {
    guard let nextTheme = decode(ComposerThemePayload.self, from: themeJson) else {
      return
    }
    theme = nextTheme
    applyTheme()
    applyControlledDocument(force: true)
  }

  public func setPlaceholder(_ placeholder: String) {
    placeholderLabel.text = placeholder
    textView.accessibilityLabel = placeholder
    setNeedsLayout()
  }

  public func setFontFamily(_ fontFamily: String) {
    self.fontFamily = fontFamily
    applyTypography()
    applyControlledDocument(force: true)
  }

  public func setFontSize(_ fontSize: CGFloat) {
    self.fontSize = fontSize
    applyTypography()
    applyControlledDocument(force: true)
  }

  public func setLineHeight(_ lineHeight: CGFloat) {
    self.lineHeight = lineHeight
    applyTypography()
    applyControlledDocument(force: true)
  }

  public func setContentInsetVertical(_ contentInsetVertical: CGFloat) {
    self.contentInsetVertical = contentInsetVertical
    textView.textContainerInset = UIEdgeInsets(
      top: contentInsetVertical,
      left: ComposerTextView.caretGutter,
      bottom: contentInsetVertical,
      right: ComposerTextView.caretGutter
    )
    setNeedsLayout()
  }

  public func setEditable(_ editable: Bool) {
    textView.isEditable = editable
  }

  public func setReadOnly(_ readOnly: Bool) {
    isReadOnly = readOnly
    textView.isReadOnly = readOnly
  }

  public func setScrollEnabled(_ scrollEnabled: Bool) {
    guard textView.isScrollEnabled != scrollEnabled else { return }
    if !scrollEnabled {
      // Disabling scrolling discards UITextView's offset. Restore it after
      // expansion has laid out the text, regardless of prop update order.
      pendingContentOffset = pendingContentOffset ?? textView.contentOffset
    }
    textView.isScrollEnabled = scrollEnabled
    if scrollEnabled {
      revealSelectionAfterLayout()
    }
  }

  public func setAutoFocus(_ autoFocus: Bool) {
    shouldAutoFocus = autoFocus
  }

  public func setAutoCorrect(_ autoCorrect: Bool) {
    textView.autocorrectionType = autoCorrect ? .yes : .no
  }

  public func setSpellCheck(_ spellCheck: Bool) {
    textView.spellCheckingType = spellCheck ? .yes : .no
  }

  public func setEnterBehavior(_ behavior: String) {
    textView.enterBehavior = ComposerEnterBehavior(rawValue: behavior) ?? .send
  }

  public func setSubmitTitle(_ title: String) {
    textView.submitTitle = title
  }

  public func setAlternateSubmitTitle(_ title: String) {
    textView.alternateSubmitTitle = title
  }

  public func setTextPasteThresholdBytes(_ threshold: Int) {
    textView.textPasteThresholdBytes = threshold
  }

  public func setTextPasteThresholdLines(_ threshold: Int) {
    textView.textPasteThresholdLines = threshold
  }

  public func setMaxInputChars(_ maxInputChars: Int) {
    textView.maxInputChars = maxInputChars
  }

  public func focusEditor() {
    textView.becomeFirstResponder()
  }

  public func blurEditor() {
    textView.resignFirstResponder()
  }

  public func setSelection(start: Int, end: Int) {
    let previousSelection = sourceSelection()
    requestedSelection = ComposerSelectionPayload(start: start, end: end)
    requestedSelectionValue = textView.serializedText()
    applyRequestedSelection()
    cancelFocusingTapRestoreIfSelectionMoved(from: previousSelection)
  }

  public func textViewDidChange(_ textView: UITextView) {
    // A controlled replacement commits the IME composition first; its callback is not an edit.
    guard !isApplyingControlledValue else {
      return
    }
    applyRequestedSelectionAfterComposition()
    emitTextChange()
  }

  public func textViewDidChangeSelection(_ textView: UITextView) {
    guard !isApplyingControlledValue else {
      return
    }
    restoreBaseTypingAttributes()
    applyRequestedSelectionAfterComposition()
    // UIKit moves the selection before textViewDidChange runs. Emitting here
    // would pair the post-edit text with a pre-edit revision counter, so let
    // the change event that follows carry both; only pure caret moves emit.
    guard self.textView.serializedText() == value else {
      return
    }
    emitSelection()
  }

  public func textView(
    _ textView: UITextView,
    shouldChangeTextIn range: NSRange,
    replacementText text: String
  ) -> Bool {
    restoreBaseTypingAttributes()
    return !isReadOnly
  }

  public func textDroppableView(
    _ textDroppableView: UIView & UITextDroppable,
    proposalForDrop drop: UITextDropRequest
  ) -> UITextDropProposal {
    guard !isReadOnly else {
      return UITextDropProposal(operation: .cancel)
    }
    guard droppedImageProviders(in: drop) != nil else {
      return drop.suggestedProposal
    }

    // The composer owns image drops so UIKit does not insert NSTextAttachments
    // that the controlled plain-text value cannot represent.
    let proposal = UITextDropProposal(operation: .copy)
    proposal.dropAction = .insert
    proposal.dropPerformer = .delegate
    return proposal
  }

  public func textDroppableView(
    _ textDroppableView: UIView & UITextDroppable,
    willPerformDrop drop: UITextDropRequest
  ) {
    guard !isReadOnly else {
      return
    }
    guard let imageProviders = droppedImageProviders(in: drop) else {
      return
    }
    textView.loadImages(from: imageProviders)
  }

  private func droppedImageProviders(in drop: UITextDropRequest) -> [NSItemProvider]? {
    let providers = drop.dropSession.items.map(\.itemProvider)
    guard !providers.isEmpty,
          providers.allSatisfy(ComposerTextView.canLoadImage) else {
      return nil
    }
    return providers
  }

  public func textViewDidBeginEditing(_ textView: UITextView) {
    revealSelectionAfterLayout()
    onComposerFocus?()
  }

  public func textViewDidEndEditing(_ textView: UITextView) {
    if hasDeferredChipRedraw {
      hasDeferredChipRedraw = false
      applyControlledDocument(force: true)
    }
    onComposerBlur?()
  }

  private func applyControlledDocument(force: Bool = false, replacing: Bool = false) {
    if replacing && textView.serializedText() != value {
      // The keyboard keeps its own state for the text it typed: a Korean syllable composed without
      // marked text, autocorrect and predictions. Tell it the document changed under it and end any
      // composition, so the next keystroke starts fresh instead of joining the sent text.
      isApplyingControlledValue = true
      textView.inputDelegate?.textWillChange(textView)
      textView.unmarkText()
      if value.isEmpty {
        textView.text = ""
      }
      textView.inputDelegate?.textDidChange(textView)
      isApplyingControlledValue = false
    }
    // Rebuilding the attributed string tears down an active IME composition.
    // Same-text redraws (chips, typography) wait while marked text exists;
    // committing the composition sends a new value from JS, and that update
    // rebuilds, keeping any skipped force.
    if textView.markedTextRange != nil {
      guard textView.serializedText() != value else {
        hasDeferredForcedRebuild = hasDeferredForcedRebuild || force
        updatePlaceholderVisibility()
        return
      }
      // A different value is a controlled replacement, such as Send clearing the box: end the
      // composition so the keyboard drops it, then apply the new text (as Android does).
      isApplyingControlledValue = true
      textView.unmarkText()
      isApplyingControlledValue = false
    }
    // A replacement always rebuilds: clearing `text` above resets the typing attributes.
    let shouldForce = force || hasDeferredForcedRebuild || replacing
    let currentSource = textView.serializedText()
    guard shouldForce || currentSource != value || !documentMatchesExpectedTokens() else {
      updatePlaceholderVisibility()
      return
    }
    hasDeferredForcedRebuild = false
    hasDeferredChipRedraw = false

    let previousSelection = sourceSelection()
    if textView.isScrollEnabled {
      pendingContentOffset = pendingContentOffset ?? textView.contentOffset
    }
    isApplyingControlledValue = true
    textView.attributedText = makeAttributedDocument()
    let targetSelection = currentRequestedSelection() ?? previousSelection
    requestedSelection = nil
    requestedSelectionValue = nil
    textView.selectedRange = displayRange(for: targetSelection)
    restoreBaseTypingAttributes()
    isApplyingControlledValue = false
    if currentSource != value || previousSelection.start != targetSelection.start || previousSelection.end != targetSelection.end {
      revealSelectionAfterLayout()
    } else {
      setNeedsLayout()
    }
    updatePlaceholderVisibility()
    emitContentSizeIfNeeded()
  }

  /// Chip-only redraws (a measured width, a loaded icon) wait for editing to end: rebuilding the
  /// text resets the keyboard, which splits a Korean syllable composed without marked text.
  private func redrawChips() {
    guard !textView.isFirstResponder else {
      hasDeferredChipRedraw = true
      return
    }
    applyControlledDocument(force: true)
  }

  private func makeAttributedDocument() -> NSAttributedString {
    let result = NSMutableAttributedString()
    let source = value as NSString
    var cursor = 0
    for token in renderedTokens() {
      if token.start > cursor {
        appendPlainText(
          source.substring(with: NSRange(location: cursor, length: token.start - cursor)),
          to: result
        )
      }
      result.append(makeAttachmentString(token))
      cursor = token.end
    }
    if cursor < source.length {
      appendPlainText(
        source.substring(with: NSRange(location: cursor, length: source.length - cursor)),
        to: result
      )
    }
    return result
  }

  /// The tokens drawn as chips: those matching the text, in order, skipping any that overlap an
  /// earlier chip. Rendering, offset mapping and the rebuild check must all agree on this list.
  private func renderedTokens() -> [ComposerTokenPayload] {
    let source = value as NSString
    var cursor = 0
    var rendered: [ComposerTokenPayload] = []
    for token in tokens where token.start >= cursor &&
      token.end > token.start &&
      token.end <= source.length &&
      source.substring(with: NSRange(location: token.start, length: token.end - token.start)) == token.source {
      rendered.append(token)
      cursor = token.end
    }
    return rendered
  }

  private func appendPlainText(_ text: String, to result: NSMutableAttributedString) {
    result.append(NSAttributedString(string: text, attributes: baseAttributes()))
  }

  private func makeAttachmentString(_ token: ComposerTokenPayload) -> NSAttributedString {
    let color = token.accent.flatMap { UIColor(composerHex: $0) }
      ?? UIColor(composerHex: theme.text) ?? .label
    let chipFont = UIFont.systemFont(ofSize: fontSize, weight: .medium)
    let icon = token.iconUri.flatMap(iconImage(for:)).map {
      token.tintsIcon == true ? Self.tinted($0, color: color) : $0
    }
    let image = renderChip(
      label: token.label,
      detail: token.detail,
      icon: icon,
      // Hold the icon's place while it loads, as Android does, so the label never shifts.
      reservesIcon: token.iconUri?.isEmpty == false,
      style: ChipStyle(color: color, font: chipFont)
    )
    let attachment = ComposerTextAttachment(
      token: token,
      image: image,
      size: image.size,
      baselineOffset: chipFont.ascender - image.size.height
    )
    let attributedAttachment = NSMutableAttributedString(attachment: attachment)
    attributedAttachment.addAttributes(
      baseAttributes(),
      range: NSRange(location: 0, length: attributedAttachment.length)
    )
    return attributedAttachment
  }

  private struct ChipStyle {
    let color: UIColor
    let font: UIFont
  }

  private func renderChip(
    label: String,
    detail: String?,
    icon: UIImage?,
    reservesIcon: Bool,
    style: ChipStyle
  ) -> UIImage {
    let color = style.color
    let font = style.font
    let paragraph = NSMutableParagraphStyle()
    paragraph.alignment = .left
    paragraph.lineBreakMode = .byTruncatingMiddle
    let attributedLabel = NSMutableAttributedString(
      string: label,
      attributes: [.font: font, .foregroundColor: color, .paragraphStyle: paragraph]
    )
    // The size reads as metadata, not part of the name, so it renders a step down from the
    // label the way the web chip does.
    if let detail, !detail.isEmpty {
      let detailFont = font.withSize(font.pointSize * 0.84)
      attributedLabel.append(
        NSAttributedString(
          string: " \(detail)",
          attributes: [.font: detailFont, .foregroundColor: color, .paragraphStyle: paragraph]
        )
      )
    }
    let iconSide = font.pointSize
    let iconSlot: CGFloat = icon == nil && !reservesIcon ? 0 : iconSide * 1.25
    let padding: CGFloat = 5
    let height = ceil(font.ascender - font.descender)
    // A long path would otherwise draw a chip wider than the composer and clip. Cap the label
    // to the text the editor can actually show and truncate inside it, as Android's
    // `maximumWidth` does, so the chip always fits the line it sits on.
    let availableWidth = textView.textContainer.size.width > 0
      ? textView.textContainer.size.width - textView.textContainer.lineFragmentPadding * 2
      : (textView.window?.bounds.width ?? bounds.width)
    if availableWidth <= 0 {
      chipsNeedMeasuredWidth = true
    }
    let maximumLabelWidth = max(font.pointSize * 3, availableWidth - padding * 2 - iconSlot)
    let labelWidth = min(attributedLabel.size().width, maximumLabelWidth)
    let width = ceil(padding * 2 + iconSlot + labelWidth)
    let format = UIGraphicsImageRendererFormat.preferred()
    format.opaque = false
    let renderer = UIGraphicsImageRenderer(size: CGSize(width: width, height: height), format: format)
    return renderer.image { _ in
      if let icon {
        icon.draw(
          in: CGRect(x: padding, y: (height - iconSide) / 2, width: iconSide, height: iconSide)
        )
      }
      // Exactly the measured width: a spare pixel here would let a capped label draw past
      // the cap instead of truncating inside it.
      attributedLabel.draw(
        in: CGRect(x: padding + iconSlot, y: 0, width: labelWidth, height: height)
      )
    }
  }

  private static func tinted(_ image: UIImage, color: UIColor) -> UIImage {
    let format = UIGraphicsImageRendererFormat.preferred()
    format.scale = image.scale
    format.opaque = false
    return UIGraphicsImageRenderer(size: image.size, format: format).image { _ in
      color.setFill()
      UIRectFill(CGRect(origin: .zero, size: image.size))
      image.draw(at: .zero, blendMode: .destinationIn, alpha: 1)
    }
  }

  private static func downsampleIconIfNeeded(_ image: UIImage) -> UIImage {
    let pixelW = image.size.width * image.scale
    let pixelH = image.size.height * image.scale
    let maxSide = max(pixelW, pixelH)
    guard maxSide > maxIconPixelDimension else { return image }
    let ratio = maxIconPixelDimension / maxSide
    let targetSize = CGSize(width: max(1, floor(pixelW * ratio)), height: max(1, floor(pixelH * ratio)))
    let format = UIGraphicsImageRendererFormat()
    format.scale = 1
    format.opaque = false
    return UIGraphicsImageRenderer(size: targetSize, format: format).image { _ in
      image.draw(in: CGRect(origin: .zero, size: targetSize))
    }
  }

  private static func imageCost(_ image: UIImage) -> Int {
    let pixels = Int(ceil(image.size.width * image.scale) * ceil(image.size.height * image.scale))
    return max(1, pixels * 4)
  }

  private func redrawChipsAfterIconLoad() {
    isRedrawingForLoadedIcon = true
    defer { isRedrawingForLoadedIcon = false }
    redrawChips()
  }

  private func iconImage(for uri: String) -> UIImage? {
    if let image = iconImages.object(forKey: uri as NSString) {
      return image
    }
    // Avoid an eviction -> redraw -> reload -> eviction loop when a document's icon set exceeds the cache.
    guard !isRedrawingForLoadedIcon, !pendingIconUris.contains(uri), let url = URL(string: uri) else {
      return nil
    }

    pendingIconUris.insert(uri)
    if url.isFileURL {
      let path = url.path
      Self.iconIOQueue.async { [weak self] in
        let image = UIImage(contentsOfFile: path).map(Self.downsampleIconIfNeeded)
        DispatchQueue.main.async {
          guard let self else { return }
          self.pendingIconUris.remove(uri)
          guard let image else { return }
          self.iconImages.setObject(image, forKey: uri as NSString, cost: Self.imageCost(image))
          self.redrawChipsAfterIconLoad()
        }
      }
      return nil
    }

    var request = URLRequest(url: url)
    request.timeoutInterval = Self.iconRequestTimeoutSeconds
    let task = URLSession.shared.dataTask(with: request) { [weak self] data, _, _ in
      let image = data.flatMap(UIImage.init(data:)).map(Self.downsampleIconIfNeeded)
      DispatchQueue.main.async {
        guard let self else { return }
        self.iconTasks.removeValue(forKey: uri)
        self.pendingIconUris.remove(uri)
        guard let image else { return }
        self.iconImages.setObject(image, forKey: uri as NSString, cost: Self.imageCost(image))
        self.redrawChipsAfterIconLoad()
      }
    }
    iconTasks[uri] = task
    task.resume()
    return nil
  }

  private func baseAttributes() -> [NSAttributedString.Key: Any] {
    let font = UIFont(name: fontFamily, size: fontSize)
      ?? UIFont.systemFont(ofSize: fontSize)
    let paragraph = NSMutableParagraphStyle()
    paragraph.minimumLineHeight = lineHeight
    paragraph.maximumLineHeight = lineHeight
    // Wrap CJK by character while typing: Hangul word priority and push-out move whole words
    // or earlier lines as each syllable lands, so the line in progress jumps instead of flowing.
    paragraph.lineBreakMode = .byWordWrapping
    paragraph.lineBreakStrategy = []
    return [
      .font: font,
      .foregroundColor: UIColor(composerHex: theme.text) ?? .label,
      .paragraphStyle: paragraph,
    ]
  }

  private func applyTypography() {
    let font = UIFont(name: fontFamily, size: fontSize)
      ?? UIFont.systemFont(ofSize: fontSize)
    textView.font = font
    restoreBaseTypingAttributes()
    placeholderLabel.font = font
    setNeedsLayout()
  }

  private func restoreBaseTypingAttributes() {
    guard textView.markedTextRange == nil else {
      return
    }
    let attributes = baseAttributes()
    // Assigning typing attributes resets the keyboard's input context, which splits a Korean
    // syllable the keyboard is still composing; skip the write when nothing would change.
    guard !NSDictionary(dictionary: textView.typingAttributes).isEqual(to: attributes) else {
      return
    }
    textView.typingAttributes = attributes
  }

  private func applyTheme() {
    textView.textColor = UIColor(composerHex: theme.text) ?? .label
    placeholderLabel.textColor = UIColor(composerHex: theme.placeholder) ?? .placeholderText
    tintColor = UIColor(composerHex: theme.tint) ?? UIColor(composerHex: theme.text) ?? .label
  }

  private func emitTextChange() {
    guard !isApplyingControlledValue else {
      return
    }
    value = textView.serializedText()
    revealSelectionAfterLayout()
    onComposerChange?(nativeEditPayload(value: value))
    updatePlaceholderVisibility()
    emitContentSizeIfNeeded()
  }

  private func emitSelection() {
    // Caret moves advance the revision too, so a stale payload cannot move the caret back.
    onComposerSelectionChange?(nativeEditPayload(value: textView.serializedText()))
  }

  private func nativeEditPayload(value: String) -> [String: Any] {
    let selection = sourceSelection()
    nativeEventCount += 1
    var payload: [String: Any] = [
      "value": value,
      "selection": ["start": selection.start, "end": selection.end],
      "eventCount": nativeEventCount,
      "trailingInlineSource": NSNull(),
      "replaceRevision": lastAppliedReplaceRevision,
    ]
    let storage = textView.textStorage
    if storage.length > 0,
       let attachment = storage.attribute(.attachment, at: storage.length - 1, effectiveRange: nil) as? ComposerTextAttachment,
       attachment.token.type == "mention" || attachment.token.type == "skill" {
      payload["trailingInlineSource"] = attachment.source
    }
    return payload
  }

  private func sourceSelection() -> ComposerSelectionPayload {
    ComposerSelectionPayload(
      start: textView.sourceOffset(forDisplayOffset: textView.selectedRange.location),
      end: textView.sourceOffset(forDisplayOffset: NSMaxRange(textView.selectedRange))
    )
  }

  private func displayRange(for selection: ComposerSelectionPayload) -> NSRange {
    let start = displayOffset(forSourceOffset: selection.start)
    let end = displayOffset(forSourceOffset: selection.end)
    return NSRange(location: start, length: max(0, end - start))
  }

  private func displayOffset(forSourceOffset sourceOffset: Int) -> Int {
    let boundedOffset = max(0, min((value as NSString).length, sourceOffset))
    let rendered = renderedTokens()
    var collapsedLength = 0
    for token in rendered where token.end <= boundedOffset {
      collapsedLength += max(0, token.end - token.start - 1)
    }
    if let token = rendered.first(where: { $0.start < boundedOffset && boundedOffset < $0.end }) {
      return token.start - collapsedLength + 1
    }
    return boundedOffset - collapsedLength
  }

  private func applyRequestedSelection() {
    // Moving the caret commits marked text, so an IME composition would end mid-syllable.
    // The request waits for the composition to finish; see applyRequestedSelectionAfterComposition.
    guard requestedSelection != nil, textView.markedTextRange == nil else {
      return
    }
    let request = currentRequestedSelection()
    self.requestedSelection = nil
    requestedSelectionValue = nil
    guard let request else {
      return
    }
    let nextRange = displayRange(for: request)
    guard nextRange.location <= textView.attributedText.length,
          NSMaxRange(nextRange) <= textView.attributedText.length else {
      return
    }
    // Programmatically assigning selectedRange resets the keyboard's
    // autocorrect and predictive-text context even when the range is
    // unchanged, so a no-op assignment must be skipped.
    guard !NSEqualRanges(nextRange, textView.selectedRange) else {
      return
    }
    isApplyingControlledValue = true
    textView.selectedRange = nextRange
    isApplyingControlledValue = false
    revealSelectionAfterLayout()
  }

  private func applyRequestedSelectionAfterComposition() {
    applyRequestedSelection()
  }

  /// A caret request's offsets refer to the text it was made against; once typing has changed
  /// that text, the caret belongs to the typing and the request no longer applies.
  private func currentRequestedSelection() -> ComposerSelectionPayload? {
    guard let requestedSelection,
          requestedSelectionValue == nil || requestedSelectionValue == textView.serializedText() else {
      return nil
    }
    return requestedSelection
  }

  private func restoreSelectionBeforeFocusingTap() {
    guard let snapshot = selectionBeforeFocusingTap else {
      return
    }
    selectionBeforeFocusingTap = nil
    // A draft that changed during the touch, such as a transcript landing, owns the caret now.
    guard textView.isFirstResponder, textView.markedTextRange == nil, value == snapshot.value else {
      return
    }
    let range = displayRange(for: snapshot.selection)
    guard !NSEqualRanges(range, textView.selectedRange) else {
      return
    }
    textView.selectedRange = range
    revealSelectionAfterLayout()
  }

  private func cancelFocusingTapRestoreIfSelectionMoved(from previousSelection: ComposerSelectionPayload) {
    if sourceSelection() != previousSelection {
      selectionBeforeFocusingTap = nil
    }
  }

  private func draftOverflowsBounds() -> Bool {
    let size = textView.sizeThatFits(CGSize(width: textView.bounds.width, height: .greatestFiniteMagnitude))
    return size.height > textView.bounds.height + 1
  }

  private func revealSelectionAfterLayout() {
    needsSelectionReveal = true
    setNeedsLayout()
  }

  private func updatePlaceholderVisibility() {
    placeholderLabel.isHidden = !value.isEmpty
  }

  private func emitContentSizeIfNeeded() {
    guard bounds.width > 0 else { return }
    // Fit independently of the animated viewport: when scrolling is disabled,
    // its current height can clip TextKit's laid-out line fragments.
    let fittedHeight = textView.sizeThatFits(CGSize(width: bounds.width, height: .greatestFiniteMagnitude)).height
      - textView.textContainerInset.top - textView.textContainerInset.bottom
    let measuredHeight = min(lineHeight * 4, fittedHeight)
    let width = fittedHeight <= lineHeight + 0.5 ? singleLineWidth() : 0
    let nextSize = CGSize(width: ceil(width), height: ceil(measuredHeight))
    guard abs(nextSize.width - lastContentSize.width) > 0.5 ||
      abs(nextSize.height - lastContentSize.height) > 0.5 else {
      return
    }
    lastContentSize = nextSize
    onComposerContentSizeChange?(["width": nextSize.width, "height": nextSize.height])
  }

  /// How wide the editor's one line is laid out. JS compares it with the compact slot's wrap width
  /// to keep a line that wrapped there in the expanded composer; `usedRect(for:)` spans the whole
  /// text container, so every line read as exactly as wide as the editor.
  private func singleLineWidth() -> CGFloat {
    let layout = textView.layoutManager
    let glyphs = layout.glyphRange(for: textView.textContainer)
    guard glyphs.length > 0 else { return 0 }
    return layout.boundingRect(forGlyphRange: glyphs, in: textView.textContainer).width
  }

  private func decode<T: Decodable>(_ type: T.Type, from json: String) -> T? {
    guard let data = json.data(using: .utf8) else {
      return nil
    }
    return try? JSONDecoder().decode(type, from: data)
  }

  private func documentMatchesExpectedTokens() -> Bool {
    let expected = renderedTokens()
    var chipIndex = 0
    var sourceOffset = 0
    var matches = true
    // Undo restores attachments directly. Comparing the displayed chips keeps UIKit's redo stack.
    textView.textStorage.enumerateAttribute(
      .attachment,
      in: NSRange(location: 0, length: textView.textStorage.length)
    ) { value, range, stop in
      guard let attachment = value as? ComposerTextAttachment else {
        sourceOffset += range.length
        return
      }
      guard chipIndex < expected.count,
            expected[chipIndex].start == sourceOffset,
            expected[chipIndex].rendersLike(attachment.token) else {
        matches = false
        stop.pointee = true
        return
      }
      chipIndex += 1
      sourceOffset += attachment.source.utf16.count
    }
    return matches && chipIndex == expected.count
  }
}

private extension UIColor {
  convenience init?(composerHex hex: String?) {
    guard var value = hex?.trimmingCharacters(in: .whitespacesAndNewlines), !value.isEmpty else {
      return nil
    }
    if value.hasPrefix("#") {
      value.removeFirst()
    }
    guard value.count == 6 || value.count == 8,
          let raw = UInt64(value, radix: 16) else {
      return nil
    }
    if value.count == 8 {
      self.init(
        red: CGFloat((raw >> 24) & 0xff) / 255,
        green: CGFloat((raw >> 16) & 0xff) / 255,
        blue: CGFloat((raw >> 8) & 0xff) / 255,
        alpha: CGFloat(raw & 0xff) / 255
      )
    } else {
      self.init(
        red: CGFloat((raw >> 16) & 0xff) / 255,
        green: CGFloat((raw >> 8) & 0xff) / 255,
        blue: CGFloat(raw & 0xff) / 255,
        alpha: 1
      )
    }
  }
}
#endif
