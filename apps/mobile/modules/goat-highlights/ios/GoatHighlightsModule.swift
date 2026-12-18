import ExpoModulesCore

public final class GoatHighlightsModule: Module {
  public func definition() -> ModuleDefinition {
    Name("GoatHighlights")

    OnDestroy {
      GoatHighlightsTokenizer.shared.trimMemory()
    }

    Function("tokenize") { (source: String, language: Int) -> ArrayBuffer? in
      var source = source
      return source.withUTF8 { utf8 in
        GoatHighlightsTokenizer.shared.withTokenizedRecords(utf8: utf8, language: language) { records in
          let byteCount = records.count * MemoryLayout<UInt32>.size
          let buffer = ArrayBuffer(size: byteCount, initializeToZero: false)
          if let base = records.baseAddress, byteCount > 0 {
            buffer.withUnsafeMutableBytes {
              $0.copyMemory(from: UnsafeRawBufferPointer(start: base, count: byteCount))
            }
          }
          return buffer
        }
      }
    }

    Function("trimMemory") {
      GoatHighlightsTokenizer.shared.trimMemory()
    }
  }
}
