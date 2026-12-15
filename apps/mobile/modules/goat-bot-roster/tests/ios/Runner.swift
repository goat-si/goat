import Foundation

var checks = 0
var failures = 0

func check(_ condition: @autoclosure () -> Bool, _ message: String, file: StaticString = #file, line: UInt = #line) {
  checks += 1
  if !condition() {
    failures += 1
    print("FAIL \(line): \(message)")
  }
}

@main
enum RosterTestRunner {
  static func main() {
    testPathParser()
    testColors()
    testModelValidation()
    testImageSources()
    runViewTests()
    print("goat-bot-roster: \(checks - failures)/\(checks) checks passed")
    exit(failures == 0 ? 0 : 1)
  }
}
