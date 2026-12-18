import AVFoundation
import ExpoModulesCore
import UIKit

// A capture id travels with each buffer, including callbacks already queued at teardown.
public final class GoatLiveAudioModule: Module {
  private let audioQueue = DispatchQueue(label: "si.goat.live-audio", qos: .userInitiated)
  private var destroyed = false
  private var engine: AVAudioEngine?
  private var playback: LivePlayback?
  private var owner: String?
  private var pendingStart: Promise?
  private var observers: [NSObjectProtocol] = []

  public func definition() -> ModuleDefinition {
    Name("GoatLiveAudio")
    Events("onLiveAudio")
    AsyncFunction("capture") { (id: String, promise: Promise) in
      self.startIfActive(id, promise) {
        try self.startCapture(id)
        promise.resolve(nil)
      }
    }.runOnQueue(self.audioQueue)

    AsyncFunction("speak") { (id: String, text: String, locale: String, promise: Promise) in
      self.startIfActive(id, promise) {
        self.playback = LivePlayback(text, locale, promise, self.audioQueue)
      }
    }.runOnQueue(self.audioQueue)

    AsyncFunction("stop") { (id: String) in
      if self.owner == id { self.close(intentional: true) }
    }.runOnQueue(self.audioQueue)
    OnDestroy {
      self.audioQueue.async {
        self.destroyed = true
        self.close()
      }
    }
  }

  // Only UIKit's state read belongs on main. Register before the async hop so
  // a stop, background notification or replacement invalidates this start.
  private func startIfActive(_ id: String, _ promise: Promise, start: @escaping () throws -> Void) {
    guard !destroyed else {
      promise.reject("ERR_LIVE_AUDIO", "Inactive")
      return
    }
    close()
    owner = id
    pendingStart = promise
    observeInterruptions(id)
    DispatchQueue.main.async {
      let active = UIApplication.shared.applicationState == .active
      self.audioQueue.async {
        guard self.owner == id else { return }
        self.pendingStart = nil
        guard active else {
          self.close()
          promise.reject("ERR_LIVE_AUDIO", "Inactive")
          return
        }
        do { try start() } catch { self.close(); promise.reject(error) }
      }
    }
  }

  private func startCapture(_ id: String) throws {
    dispatchPrecondition(condition: .onQueue(audioQueue))
    let recordGranted: Bool
    if #available(iOS 17.0, *) {
      recordGranted = AVAudioApplication.shared.recordPermission == .granted
    } else {
      recordGranted = AVAudioSession.sharedInstance().recordPermission == .granted
    }
    guard recordGranted else {
      throw LiveAudioError.unavailable
    }
    let engine = AVAudioEngine()
    let input = engine.inputNode
    let format = input.outputFormat(forBus: 0)
    guard format.sampleRate > 0, format.channelCount > 0,
          let output = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 16000,
                                     channels: 1, interleaved: false),
          let converter = AVAudioConverter(from: format, to: output) else {
      throw LiveAudioError.unavailable
    }
    self.engine = engine
    input.installTap(onBus: 0, bufferSize: 2048, format: format) { [weak self] buffer, _ in
      let frames = AVAudioFrameCount(ceil(Double(buffer.frameLength) * 16000 / format.sampleRate)) + 8
      guard let pcm = AVAudioPCMBuffer(pcmFormat: output, frameCapacity: frames) else { return }
      var supplied = false
      var error: NSError?
      let status = converter.convert(to: pcm, error: &error) { _, state in
        if supplied { state.pointee = .noDataNow; return nil }
        supplied = true
        state.pointee = .haveData
        return buffer
      }
      guard status != .error, let samples = pcm.int16ChannelData?[0] else {
        self?.sendEvent("onLiveAudio", ["id": id, "failed": true])
        return
      }
      let count = Int(pcm.frameLength)
      guard count > 0 else { return }
      var sum = 0.0
      for i in 0..<count { let x = Double(samples[i]); sum += x * x }
      let data = Data(bytes: samples, count: count * 2)
      self?.sendEvent("onLiveAudio", ["id": id, "pcm": data.base64EncodedString(),
        "rms": sqrt(sum / Double(count)) / 32768])
    }
    try engine.start()
  }

  private func observeInterruptions(_ id: String) {
    observers = [UIApplication.didEnterBackgroundNotification, AVAudioSession.interruptionNotification,
                 AVAudioSession.mediaServicesWereResetNotification].map { name in
      NotificationCenter.default.addObserver(forName: name, object: nil, queue: nil) { [weak self] _ in
        self?.audioQueue.async { [weak self] in
          guard let self, self.owner == id else { return }
          self.playback?.interrupt()
          self.close()
          self.sendEvent("onLiveAudio", ["id": id, "failed": true])
        }
      }
    }
  }

  private func close(intentional: Bool = false) {
    dispatchPrecondition(condition: .onQueue(audioQueue))
    owner = nil
    // Silencing a reply while UIKit checks foreground state is a successful
    // stop, just like silencing an utterance that is already playing.
    let pending = pendingStart
    pendingStart = nil
    if intentional { pending?.resolve(nil) }
    else { pending?.reject("ERR_LIVE_INTERRUPTED", "Voice start cancelled") }
    observers.forEach { NotificationCenter.default.removeObserver($0) }
    observers.removeAll()
    engine?.inputNode.removeTap(onBus: 0)
    engine?.stop()
    engine = nil
    playback?.stop()
    playback = nil
  }
}

private enum LiveAudioError: Error { case unavailable }

// The delegate can be called on arbitrary threads. Only audioQueue touches
// the synthesizer and completion, including cancellation and delegate delivery.
private final class LivePlayback: NSObject, AVSpeechSynthesizerDelegate, @unchecked Sendable {
  private let synth: AVSpeechSynthesizer
  private let audioQueue: DispatchQueue
  private var completion: Promise?

  init(_ text: String, _ locale: String, _ promise: Promise, _ audioQueue: DispatchQueue) {
    dispatchPrecondition(condition: .onQueue(audioQueue))
    self.audioQueue = audioQueue
    self.synth = AVSpeechSynthesizer()
    super.init()
    completion = promise
    synth.delegate = self
    let utterance = AVSpeechUtterance(string: text)
    utterance.voice = AVSpeechSynthesisVoice(language: locale)
    synth.speak(utterance)
  }

  func interrupt() {
    dispatchPrecondition(condition: .onQueue(audioQueue))
    let pending = completion
    completion = nil
    pending?.reject("ERR_LIVE_INTERRUPTED", "Voice playback interrupted")
  }

  func stop() {
    finish()
    synth.stopSpeaking(at: .immediate)
  }

  private func finish() {
    dispatchPrecondition(condition: .onQueue(audioQueue))
    let pending = completion
    completion = nil
    pending?.resolve(nil)
  }

  func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didFinish utterance: AVSpeechUtterance) {
    audioQueue.async { self.finish() }
  }
  func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didCancel utterance: AVSpeechUtterance) {
    audioQueue.async { self.interrupt() }
  }
}
