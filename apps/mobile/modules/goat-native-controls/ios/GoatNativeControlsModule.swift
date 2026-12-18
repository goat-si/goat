import AVFoundation
import ExpoModulesCore
import Security
import UIKit

// Expo Modules 2.0: plain members marked @JS are bound by the macro, while the
// views and main-queue presenters stay in definition(). Both are merged.
@ExpoModule("GoatNativeControls")
public final class GoatNativeControlsModule: Module {
  private let presentationSources = GoatPresentationSources()
  private var videoPresentation: GoatNativeVideoPresentation?
  private var filePresentation: GoatNativeFilePresentation?
  private var imageViewer: GoatNativeImageViewer?
  private let filePreviewActivity = NSLock()
  private var finishedFilePreview: String?

  /// Dev-only simulator preview flag (`--legacy-ios25-preview`) gated behind an Info.plist key
  /// that `app.config.ts` emits exclusively for `APP_VARIANT=development` (never preview/production).
  static var isLegacyPreIos26PreviewEnabled: Bool {
    guard Bundle.main.object(forInfoDictionaryKey: "GOATLegacyPreIos26PreviewAllowed") as? Bool == true else {
      return false
    }
    return ProcessInfo.processInfo.arguments.contains("--legacy-ios25-preview")
  }

  public func definition() -> ModuleDefinition {
    Events("videoPlaybackChange")
    OnCreate {
      GoatImageCacheLimits.apply()
    }
    Constants {
      let legacyPreview = Self.isLegacyPreIos26PreviewEnabled
      let supportsColumns: Bool
      if !legacyPreview, #available(iOS 26.0, *) {
        supportsColumns = NSClassFromString("RNSSplitHostComponentView") != nil
      } else {
        supportsColumns = false
      }
      return [
        "supportsWorkspaceColumns": supportsColumns,
        "legacyPreIos26Preview": legacyPreview,
      ]
    }
    View(GoatSegmentedControlView.self) {
      ViewName("SegmentedControl")
      Events("onSelectionChange")
      Prop("labels") { (view: GoatSegmentedControlView, value: [String]) in view.labels = value }
      Prop("selectedIndex") { (view: GoatSegmentedControlView, value: Int) in view.selectedIndex = value }
      Prop("trackColor") { (view: GoatSegmentedControlView, value: UIColor) in view.trackColor = value }
      Prop("selectedColor") { (view: GoatSegmentedControlView, value: UIColor) in view.selectedColor = value }
      Prop("textColor") { (view: GoatSegmentedControlView, value: UIColor) in view.textColor = value }
      Prop("mutedColor") { (view: GoatSegmentedControlView, value: UIColor) in view.mutedColor = value }
      Prop("appearance") { (view: GoatSegmentedControlView, value: String) in view.appearance = value }
    }

    View(GoatSidebarTabBarView.self) {
      ViewName("SidebarTabBar")
      Events("onSelectionChange", "onCompose")
      Prop("tabs") { (view: GoatSidebarTabBarView, value: [String]) in view.tabs = value }
      Prop("selectedTab") { (view: GoatSidebarTabBarView, value: String) in view.selectedTab = value }
      Prop("selectedColor") { (view: GoatSidebarTabBarView, value: UIColor) in view.selectedColor = value }
      Prop("mutedColor") { (view: GoatSidebarTabBarView, value: UIColor) in view.mutedColor = value }
      Prop("barBackgroundColor") { (view: GoatSidebarTabBarView, value: UIColor) in view.barBackgroundColor = value }
      Prop("barBorderColor") { (view: GoatSidebarTabBarView, value: UIColor) in view.barBorderColor = value }
      Prop("selectedFillColor") { (view: GoatSidebarTabBarView, value: UIColor) in view.selectedFillColor = value }
      Prop("showsCompose") { (view: GoatSidebarTabBarView, value: Bool) in view.showsCompose = value }
      Prop("compact") { (view: GoatSidebarTabBarView, value: Bool) in view.compact = value }
      Prop("appearance") { (view: GoatSidebarTabBarView, value: String) in view.appearance = value }
    }

    View(GoatLayoutMetricsView.self) {
      ViewName("LayoutMetrics")
      Events("onMetricsChange")
    }

    View(GoatScrollEdgeBleedView.self) {
      ViewName("ScrollEdgeBleed")
    }

    AsyncFunction("presentVideo") { (url: URL, title: String, sourceIdentifier: String, identifier: String, promise: Promise) in
      try self.presentVideo(
        url: url,
        title: title,
        sourceIdentifier: sourceIdentifier,
        identifier: identifier,
        promise: promise
      )
    }.runOnQueue(.main)

    AsyncFunction("presentFile") { (url: URL, title: String, sourceIdentifier: String, identifier: String, promise: Promise) in
      try self.presentFile(url: url, title: title, sourceIdentifier: sourceIdentifier,
                           identifier: identifier, promise: promise)
    }.runOnQueue(.main)

    // A nil URL is still resolving in JS and arrives later through updateFile.
    AsyncFunction("presentFiles") { (urls: [URL?], titles: [String], selectedIndex: Int, sourceIdentifiers: [String], identifier: String, promise: Promise) in
      guard !urls.isEmpty, urls.count == titles.count, urls.count == sourceIdentifiers.count,
        urls.indices.contains(selectedIndex)
      else {
        throw URLError(.badURL)
      }
      // A viewer still animating closed must not block the next one, as Quick Look's error alert did.
      self.imageViewer?.finishImmediately()
      guard self.filePresentation == nil, self.videoPresentation == nil,
        let presenter = self.appContext?.utilities?.currentViewController()
      else { throw URLError(.cannotLoadFromNetwork) }
      let viewer = GoatNativeImageViewer(
        identifier: identifier, sources: self.presentationSources, sourceIdentifiers: sourceIdentifiers,
        onFinish: { [weak self] in self?.setFinishedFilePreview(identifier) },
        completion: { [weak self] error in
          if self?.imageViewer?.identifier == identifier { self?.imageViewer = nil }
          if let error { promise.reject(error) } else { promise.resolve(nil) }
        }
      )
      self.imageViewer = viewer
      viewer.present(urls: urls, titles: titles, selectedIndex: selectedIndex, from: presenter)
    }.runOnQueue(.main)

    // A tap can reach JS before the old viewer's close does; this tells it whether that viewer is gone.
    // A presentation main has not started yet reads as still open.
    Function("isFilePreviewFinished") { (identifier: String) -> Bool in
      self.filePreviewActivity.withLock { self.finishedFilePreview == identifier }
    }

    // A nil URL marks the item as one that could not be resolved.
    AsyncFunction("updateFile") { (identifier: String, index: Int, url: URL?) in
      if self.imageViewer?.identifier == identifier { self.imageViewer?.update(index: index, url: url) }
    }.runOnQueue(.main)

    OnDestroy {
      let presentation = self.videoPresentation
      let file = self.filePresentation
      let images = self.imageViewer
      DispatchQueue.main.async {
        presentation?.dismiss()
        file?.dismiss()
        images?.dismiss()
      }
    }

    View(GoatPresentationSourceView.self) {
      ViewName("PresentationSource")
      Prop("identifier") { (view: GoatPresentationSourceView, identifier: String) in
        view.sources = self.presentationSources
        view.identifier = identifier
      }
    }

    View(GoatFrostedCutoutView.self) {
      ViewName("FrostedCutout")
      Prop("cutoutTop") { (view: GoatFrostedCutoutView, value: Double) in view.cutoutTop = CGFloat(value) }
      Prop("cutoutWidth") { (view: GoatFrostedCutoutView, value: Double) in view.cutoutWidth = CGFloat(value) }
      Prop("cutoutHeight") { (view: GoatFrostedCutoutView, value: Double) in view.cutoutHeight = CGFloat(value) }
      Prop("cutoutRadius") { (view: GoatFrostedCutoutView, value: Double) in view.cutoutRadius = CGFloat(value) }
      Prop("appearance") { (view: GoatFrostedCutoutView, value: String) in view.appearance = value }
    }

    View(GoatContextSheetSizeView.self) {
      ViewName("ContextSheetSize")
      Prop("contentHeight") { (view: GoatContextSheetSizeView, height: Double) in
        view.contentHeight = CGFloat(height)
      }
    }

    AsyncFunction("shareFileFromSource") { (url: URL, title: String, identifier: String, promise: Promise) in
      try self.shareFile(url: url, title: title, sourceIdentifier: identifier, promise: promise)
    }.runOnQueue(.main)
  }

  // UIKit presenters are main-actor isolated rather than run on the JS thread
  // the macro would otherwise pick.
  @JS
  @MainActor
  func dismissVideo(identifier: String) async {
    dismissVideoPresentation(identifier: identifier)
  }

  // expo-video activates the session for inline playback but never deactivates
  // it. Any other category or mode means another feature (recording) owns it.
  @JS
  @MainActor
  func releaseVideoAudioSession() async {
    // The fullscreen presentation releases the session in its own teardown.
    guard videoPresentation == nil else { return }
    let session = AVAudioSession.sharedInstance()
    guard session.category == .playback, session.mode == .moviePlayback else { return }
    try? session.setActive(false, options: [.notifyOthersOnDeactivation])
  }

  @JS
  @MainActor
  func dismissFile(identifier: String) async {
    dismissFilePresentation(identifier: identifier)
  }

  // Rotates the interface without Simulator menu UI scripting, which CI
  // runners cannot perform (osascript is denied Accessibility access there).
  @JS
  @MainActor
  func applyShowcaseOrientation(orientation: String) async {
    let mask: UIInterfaceOrientationMask = orientation == "landscape" ? .landscapeRight : .portrait
    for case let windowScene as UIWindowScene in UIApplication.shared.connectedScenes {
      windowScene.requestGeometryUpdate(.iOS(interfaceOrientations: mask)) { error in
        NSLog("GoatNativeControls applyShowcaseOrientation(\(orientation)) failed: \(error)")
      }
      for window in windowScene.windows {
        window.rootViewController?.setNeedsUpdateOfSupportedInterfaceOrientations()
      }
    }
  }

  // Geometry requests can fail before foreground activation; callers retry until bounds match.
  // Use screen bounds because iPadOS floating-window orientation can differ from the captured framebuffer.
  @JS
  @MainActor
  func getInterfaceOrientation() async -> String {
    guard
      let windowScene = UIApplication.shared.connectedScenes
        .compactMap({ $0 as? UIWindowScene })
        .first
    else {
      return "unknown"
    }
    let bounds = windowScene.screen.coordinateSpace.bounds
    return bounds.width > bounds.height ? "landscape" : "portrait"
  }

  @JS
  @MainActor
  func isProtectedDataAvailable() async -> Bool {
    UIApplication.shared.isProtectedDataAvailable
  }

  private func launchArgument(_ flag: String) -> String? {
    let arguments = ProcessInfo.processInfo.arguments
    guard
      let flagIndex = arguments.firstIndex(of: flag),
      arguments.indices.contains(flagIndex + 1)
    else {
      return nil
    }
    return arguments[flagIndex + 1]
  }

  @JS
  func getShowcasePairingUrl() -> String? {
    launchArgument("--showcasePairingUrl")
  }

  @JS
  func getShowcaseScene() -> String? {
    let scenePath = NSHomeDirectory() + "/Library/Caches/GoatShowcaseScene"
    if let storedScene = try? String(contentsOfFile: scenePath, encoding: .utf8)
      .trimmingCharacters(in: .whitespacesAndNewlines), !storedScene.isEmpty {
      return storedScene
    }
    return launchArgument("--showcaseScene")
  }

  // The palette is fixed for the whole capture, so it only ever arrives as a
  // launch argument — unlike the scene, which the runner rewrites in place.
  @JS
  func getShowcaseTheme() -> String? {
    launchArgument("--showcaseTheme")
  }

  @JS
  func getShowcaseOrientation() -> String? {
    launchArgument("--showcaseOrientation")
  }

  @JS
  func prepareShowcaseCapture() {
    for itemClass in [kSecClassGenericPassword, kSecClassInternetPassword] {
      SecItemDelete([kSecClass as String: itemClass] as CFDictionary)
    }
  }

  @JS(.concurrent)
  func markShowcaseReady(scene: String) async {
    let readyPath = NSHomeDirectory() + "/Library/Caches/GoatShowcaseReadyScene"
    try? scene.write(toFile: readyPath, atomically: true, encoding: .utf8)
  }

  private func presentVideo(url: URL, title: String, sourceIdentifier: String, identifier: String, promise: Promise) throws {
    let isPlayableURL = url.isFileURL
      ? FileManager.default.isReadableFile(atPath: url.path)
      : (["https", "http"].contains(url.scheme?.lowercased() ?? "") && url.host != nil)
    guard videoPresentation == nil, filePresentation == nil, imageViewer == nil,
      let presenter = appContext?.utilities?.currentViewController(),
      isPlayableURL
    else {
      throw NSError(
        domain: "GoatNativeVideo",
        code: 2,
        userInfo: [NSLocalizedDescriptionKey: "The video preview is no longer available."]
      )
    }
    let presentation = GoatNativeVideoPresentation(
      identifier: identifier, url: url, title: title,
      onPlaybackChange: { [weak self] isPlaying in
        self?.sendEvent("videoPlaybackChange", ["identifier": identifier, "isPlaying": isPlaying])
      },
      completion: { [weak self] error in
        self?.videoPresentation = nil
        if let error { promise.reject(error) } else { promise.resolve(nil) }
      }
    )
    videoPresentation = presentation
    presentation.present(from: presenter, sources: presentationSources, sourceIdentifier: sourceIdentifier)
  }

  private func dismissVideoPresentation(identifier: String) {
    if videoPresentation?.identifier == identifier { videoPresentation?.dismiss() }
  }

  private func makeFilePresentation(sourceIdentifier: String, identifier: String,
                                    promise: Promise) throws -> GoatNativeFilePresentation {
    guard filePresentation == nil, videoPresentation == nil, imageViewer == nil,
      appContext?.utilities?.currentViewController() != nil
    else { throw URLError(.cannotLoadFromNetwork) }
    let file = GoatNativeFilePresentation(
      identifier: identifier, sources: presentationSources, sourceIdentifier: sourceIdentifier,
      onFinish: { [weak self] in self?.setFinishedFilePreview(identifier) },
      completion: { [weak self] error in
        if self?.filePresentation?.identifier == identifier { self?.filePresentation = nil }
        if let error { promise.reject(error) } else { promise.resolve(nil) }
      }
    )
    filePresentation = file
    return file
  }

  private func setFinishedFilePreview(_ identifier: String) {
    filePreviewActivity.withLock { finishedFilePreview = identifier }
  }

  private func presentFile(url: URL, title: String, sourceIdentifier: String,
                           identifier: String, promise: Promise) throws {
    let file = try makeFilePresentation(sourceIdentifier: sourceIdentifier, identifier: identifier, promise: promise)
    guard let presenter = appContext?.utilities?.currentViewController() else { file.dismiss(); return }
    file.present(url: url, title: title, from: presenter)
  }

  private func dismissFilePresentation(identifier: String) {
    if filePresentation?.identifier == identifier { filePresentation?.dismiss() }
    if imageViewer?.identifier == identifier { imageViewer?.dismiss() }
  }

  private func shareFile(url: URL, title: String, sourceIdentifier: String, promise: Promise) throws {
    guard let presenter = appContext?.utilities?.currentViewController() else {
      throw NSError(
        domain: "GoatNativePresentation",
        code: 2,
        userInfo: [NSLocalizedDescriptionKey: "The presenting screen is no longer open."]
      )
    }
    try presentFileShare(
      url: url,
      title: title,
      source: presentationSources.view(for: sourceIdentifier),
      presenter: presenter,
      promise: promise
    )
  }
}

/// expo-image keeps its images in SDImageCache, which starts with no memory or disk limit (0 means
/// unbounded); an iPhone 15 Pro Max measured 74 MB of it on disk. Caps it when this module loads,
/// before JS runs `Image.configureCache` with the same sizes, and adds the 7-day age limit JS
/// cannot set. SDImageCache trims its disk to these limits when the app goes to the background.
/// Reached through the Objective-C runtime so this module does not link SDWebImage; without
/// expo-image it does nothing.
enum GoatImageCacheLimits {
  static let maxMemoryCost: UInt = 32 * 1024 * 1024
  static let maxDiskSize: UInt = 64 * 1024 * 1024
  static let maxDiskAge: TimeInterval = 7 * 24 * 60 * 60

  @discardableResult
  static func apply() -> Bool {
    let sharedSelector = NSSelectorFromString("sharedImageCache")
    guard let cacheClass = NSClassFromString("SDImageCache"),
      let metaClass = object_getClass(cacheClass),
      class_respondsToSelector(metaClass, sharedSelector),
      let shared = (cacheClass as AnyObject).perform(sharedSelector)?.takeUnretainedValue() as? NSObject,
      shared.responds(to: NSSelectorFromString("config")),
      let config = shared.value(forKey: "config") as? NSObject
    else { return false }
    let limits: [(key: String, setter: String, value: NSNumber)] = [
      ("maxMemoryCost", "setMaxMemoryCost:", NSNumber(value: maxMemoryCost)),
      ("maxDiskSize", "setMaxDiskSize:", NSNumber(value: maxDiskSize)),
      ("maxDiskAge", "setMaxDiskAge:", NSNumber(value: maxDiskAge)),
    ]
    for limit in limits where config.responds(to: NSSelectorFromString(limit.setter)) {
      config.setValue(limit.value, forKey: limit.key)
    }
    return true
  }
}
