import AVFoundation
import ExpoModulesCore
import UIKit

// A capture id travels with each buffer, including callbacks already queued at teardown.
public final class GoatLiveAudioModule: Module {
  private var engine: AVAudioEngine?
  private var playback: LivePlayback?
  private var owner: String?
  private var observers: [NSObjectProtocol] = []

  public func definition() -> ModuleDefinition {
    Name("GoatLiveAudio")
    Events("onLiveAudio")
    AsyncFunction("capture") { (id: String) in
      self.close()
      guard UIApplication.shared.applicationState == .active,
            AVAudioApplication.shared.recordPermission == .granted else {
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
      self.owner = id
      self.engine = engine
      self.observeInterruptions(id)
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
      do { try engine.start() } catch { self.close(); throw error }
    }.runOnQueue(.main)

    AsyncFunction("speak") { (id: String, text: String, locale: String, promise: Promise) in
      self.close()
      guard UIApplication.shared.applicationState == .active else {
        promise.reject("ERR_LIVE_AUDIO", "Inactive")
        return
      }
      self.owner = id
      self.observeInterruptions(id)
      self.playback = LivePlayback(text, locale, promise)
    }.runOnQueue(.main)

    AsyncFunction("stop") { (id: String) in
      if self.owner == id { self.close() }
    }.runOnQueue(.main)
    OnDestroy { DispatchQueue.main.async { self.close() } }
  }

  private func observeInterruptions(_ id: String) {
    observers = [UIApplication.didEnterBackgroundNotification, AVAudioSession.interruptionNotification,
                 AVAudioSession.mediaServicesWereResetNotification].map { name in
      NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
        guard let self, self.owner == id else { return }
        self.playback?.interrupt()
        self.close()
        self.sendEvent("onLiveAudio", ["id": id, "failed": true])
      }
    }
  }

  private func close() {
    owner = nil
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

private final class LivePlayback: NSObject, AVSpeechSynthesizerDelegate {
  let synth = AVSpeechSynthesizer()
  private var completion: Promise?

  init(_ text: String, _ locale: String, _ promise: Promise) {
    super.init()
    completion = promise
    synth.delegate = self
    let utterance = AVSpeechUtterance(string: text)
    utterance.voice = AVSpeechSynthesisVoice(language: locale)
    synth.speak(utterance)
  }

  func interrupt() {
    let pending = completion
    completion = nil
    pending?.reject("ERR_LIVE_INTERRUPTED", "Voice playback interrupted")
  }

  func stop() {
    finish()
    synth.stopSpeaking(at: .immediate)
  }

  private func finish() {
    let pending = completion
    completion = nil
    pending?.resolve(nil)
  }

  func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didFinish utterance: AVSpeechUtterance) {
    finish()
  }
  func speechSynthesizer(_ synthesizer: AVSpeechSynthesizer, didCancel utterance: AVSpeechUtterance) {
    interrupt()
  }
}
