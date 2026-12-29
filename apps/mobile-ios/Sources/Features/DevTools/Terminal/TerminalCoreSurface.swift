#if canImport(UIKit) && canImport(GhosttyKit)
import Foundation
import GhosttyKit
import QuartzCore
import UIKit

extension GoatTerminalCoreView {
  func createSurfaceIfPossible() {
    guard surface == nil, app == nil, !isCreatingSurface, !surfaceCreationFailed else { return }
    guard terminalViewport.bounds.width > 0, terminalViewport.bounds.height > 0 else { return }
    guard GhosttyRuntime.ensureInitialized() else {
      surfaceCreationFailed = true
      return
    }

    isCreatingSurface = true
    defer { isCreatingSurface = false }

    var runtimeConfig = terminalRuntimeConfig(userdata: Unmanaged.passUnretained(self).toOpaque())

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
    // A replay repeats old device queries (DA, DSR, OSC colors); answering them would type the replies into the
    // live shell. While the host is still replaying, `answersQueries` keeps the callback off. After that,
    // TerminalReplayFence tells the answers to this replay from later ones.
    if let streamedOutput {
      feedData(streamedOutput.data)
    } else if !hasPendingBuffer {
      feedBuffer(initialBuffer)
    }
    setupWriteCallback()
  }

  func resetSurface() {
    destroySurface()
    resetInputContext()
    lastAppliedBuffer = ""
    lastViewportSize = .zero
    lastContentScale = 0
    lastReportedGrid = nil
    surfaceCreationFailed = false
    setNeedsLayout()
  }

  func refreshSurface() {
    resetSurface()
    createSurfaceIfPossible()
  }

  func destroySurface() {
    stopConvergenceDisplayLink()
    resizeConvergence.cancel()
    targetSurfacePointSize = .zero
    if let surface {
      removeWriteCallback()
      ghostty_surface_free(surface)
    }
    replySinks.removeAll()
    replayFencePending = false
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

  func applyRemoteBuffer(_ buffer: String) {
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

  public func writeOutput(_ bytes: Data, reset: Bool) {
    let output = streamedOutput ?? TerminalOutputBuffer()
    output.write(bytes, reset: reset)
    streamedOutput = output
    // Replayed history never reaches the clipboard: `answersQueries` opens only after the host has replayed it.
    if let text = programClipboard.output(
      bytes, isLive: answersQueries && !reset, isWatched: visibility.state.visible && !readOnly
    ) {
      copyToClipboard(text)
    }
    if reset {
      refreshSurface()
    } else if surface == nil {
      createSurfaceIfPossible()
    } else {
      feedData(bytes)
      if replayFencePending { setupWriteCallback() }
    }
  }

  func feedBuffer(_ buffer: String) {
    guard !buffer.isEmpty else { return }
    feedData(Data(buffer.utf8))
    lastAppliedBuffer = buffer
  }

  func feedData(_ data: Data) {
    guard let surface, !data.isEmpty else { return }

    data.withUnsafeBytes { buffer in
      guard let pointer = buffer.baseAddress?.assumingMemoryBound(to: UInt8.self) else {
        return
      }
      ghostty_surface_feed_data(surface, pointer, buffer.count)
    }

    redrawSurface()
  }

  func setupWriteCallback() {
    guard let surface, answersQueries else { return }
    replayFencePending = !TerminalReplayFence.canFollow(streamedOutput?.data ?? Data(lastAppliedBuffer.utf8))
    guard !replayFencePending else { return }
    let sink = TerminalReplySink { [weak self] reply in self?.emitQueryReply(reply) }
    replySinks.append(sink)
    installTerminalWriteCallback(surface: surface, sink: sink)
    // After the callback: an answer that finds none set is lost.
    feedData(TerminalReplayFence.query)
  }

  /// The I/O thread may still be inside the callback, so its sink stays in `replySinks` until the surface is freed.
  func removeWriteCallback() {
    replayFencePending = false
    replySinks.forEach { $0.close() }
    if let surface { ghostty_surface_set_write_callback(surface, nil, nil) }
  }

  func resizeSurface() {
    guard let surface else {
      emitEstimatedResize()
      return
    }

    let scale = contentScaleFactor
    // Before the view is in a window. It is laid out again with a scale of its own.
    guard TerminalPixelGeometry.isUsable(scale: scale) else { return }
    let width = TerminalPixelGeometry.pixels(terminalViewport.bounds.width, scale: scale)
    let height = TerminalPixelGeometry.pixels(terminalViewport.bounds.height, scale: scale)

    terminalViewport.contentScaleFactor = scale
    ghostty_surface_set_content_scale(surface, Double(scale), Double(scale))
    ghostty_surface_set_size(surface, width, height)
    let fitted = ghostty_surface_size(surface)
    let fittedCols = max(1, Int(fitted.columns))
    let fittedRows = max(1, Int(fitted.rows))
    var surfaceWidth = width
    var surfaceHeight = height
    if sharedGrid.count == 2, sharedGrid[0] > 0, sharedGrid[1] > 0 {
      surfaceWidth = TerminalPixelGeometry.trimmed(width, cells: fittedCols, shared: sharedGrid[0], cellPixels: fitted.cell_width_px)
      surfaceHeight = TerminalPixelGeometry.trimmed(height, cells: fittedRows, shared: sharedGrid[1], cellPixels: fitted.cell_height_px)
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

  func armResizeConvergence(pixelWidth: Int, pixelHeight: Int) {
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

  func startConvergenceDisplayLinkIfNeeded() {
    guard convergenceDisplayLink == nil, visibility.state.visible, surface != nil else { return }
    let proxy = ConvergenceDisplayLinkProxy(target: self)
    let displayLink = CADisplayLink(target: proxy, selector: #selector(ConvergenceDisplayLinkProxy.handleTick(_:)))
    displayLink.add(to: .main, forMode: .common)
    convergenceDisplayLink = displayLink
  }

  func stopConvergenceDisplayLink() {
    convergenceDisplayLink?.invalidate()
    convergenceDisplayLink = nil
  }

  func observedIOSurfaceLayerPixelSize() -> (width: Int, height: Int) {
    let targetLayer = terminalViewport.layer.sublayers?.first ?? terminalViewport.layer
    let layerScale = targetLayer.contentsScale > 0 ? targetLayer.contentsScale : contentScaleFactor
    let width = Int(saturating: (targetLayer.bounds.width * layerScale).rounded())
    let height = Int(saturating: (targetLayer.bounds.height * layerScale).rounded())
    return (width, height)
  }

  func handleConvergenceDisplayLinkTick(_ displayLink: CADisplayLink) {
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

  func redrawSurface() {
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

  func updateVisibility(_ change: (inout TerminalSurfaceVisibility) -> Void) {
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

  func emitEstimatedResize() {
    guard bounds.width > 0, bounds.height > 0 else { return }

    let grid = TerminalPixelGeometry.estimatedGrid(size: bounds.size, fontSize: fontSize)
    emitResize(cols: grid.cols, rows: grid.rows)
  }

  func emitResize(cols: Int, rows: Int) {
    guard lastReportedGrid?.cols != cols || lastReportedGrid?.rows != rows else {
      return
    }

    lastReportedGrid = (cols, rows)
    onResize?([
      "cols": cols,
      "rows": rows,
    ])
  }

  func updateContentScale() {
    // The trait collection follows the scene the view is in, which matters once
    // iPhone apps run resizable and on external displays; UIScreen.main does not.
    let scale = traitCollection.displayScale
    if TerminalPixelGeometry.isUsable(scale: scale), contentScaleFactor != scale {
      contentScaleFactor = scale
    }
  }

  func requestKeyboardFocus() {
    guard window != nil, !readOnly else { return }
    inputField.becomeFirstResponder()
    textInputModeDidChange()
  }

  func emitInput(_ data: String) {
    guard !readOnly, !data.isEmpty else { return }
    onInput?(["data": data])
  }

  func emitQueryReply(_ reply: String) {
    guard !readOnly else { return }
    onQueryReply?(reply)
  }

  func textInputModeDidChange() {
    guard let app else { return }
    ghostty_app_keyboard_changed(app)
  }

  func configureIOSurfaceLayers(size: CGSize) {
    let targetBounds = CGRect(origin: .zero, size: size)
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    terminalViewport.layer.sublayers?.forEach { sublayer in
      sublayer.frame = targetBounds
      sublayer.contentsScale = contentScaleFactor
    }
    CATransaction.commit()
  }

  func markIOSurfaceLayersForDisplay() {
    terminalViewport.layer.setNeedsDisplay()
    terminalViewport.layer.sublayers?.forEach { layer in
      layer.setNeedsDisplay()
    }
  }

  func applyTheme() {
    backgroundColor = backgroundColorValue
    terminalViewport.backgroundColor = backgroundColorValue
  }

  func loadThemeConfig(into config: ghostty_config_t) {
    guard let path = writeThemeConfigFile() else { return }
    path.withCString { cString in
      ghostty_config_load_file(config, cString)
    }
  }

  func writeThemeConfigFile() -> String? {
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
