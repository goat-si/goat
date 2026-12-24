import Foundation

enum RelocationDecision: Equatable {
  case unchanged, relocate, refuseSwap
}

func relocationDecision(original: String, current: String, identityMatches: Bool, sameDevice: Bool, writable: Bool) -> RelocationDecision {
  guard identityMatches, current != original, current.hasSuffix(".app") else { return .unchanged }
  let components = (current as NSString).pathComponents
  guard !components.contains(".Trash"), !components.contains(".Trashes"), !components.contains("AppTranslocation") else { return .unchanged }
  return sameDevice && writable ? .relocate : .refuseSwap
}

func relocatedSibling(originalSibling: String, oldTarget: String, newTarget: String) -> String? {
  let oldName = (oldTarget as NSString).lastPathComponent
  let sibling = (originalSibling as NSString).lastPathComponent
  let prefix = ".\(oldName).goat2-update-new-"
  guard sibling.hasPrefix(prefix), sibling.count > prefix.count else { return nil }
  return ((newTarget as NSString).deletingLastPathComponent as NSString).appendingPathComponent(".\((newTarget as NSString).lastPathComponent).goat2-update-new-\(sibling.dropFirst(prefix.count))")
}

func relocatedRelaunch(_ path: String, oldTarget: String, newTarget: String) -> String {
  if path == oldTarget { return newTarget }
  if path.hasPrefix(oldTarget + "/") { return newTarget + path.dropFirst(oldTarget.count) }
  return path
}
