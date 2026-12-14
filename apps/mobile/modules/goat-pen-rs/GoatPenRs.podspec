# The phone's Rust library (crates/goat2-client-ffi) behind the GoatPenRs and GoatConversationCache Expo modules.
# scripts/build-goat-pen-rs.sh ios builds the vendored xcframework and the Swift bindings next to it; plugins/withGoatPenRs.cjs
# leaves this pod out of a build whose artifacts are missing or stale (README "Linking").
#
# Evaluating this file must never depend on those artifacts: autolinking evaluates every module's podspec before it
# applies an exclude (expo-widgets' use_expo_modules_widgets! for the widget target does exactly that), so a build that
# leaves goat-pen-rs out still reads it. A build that compiles the pod without its artifacts fails in the script phase.
Pod::Spec.new do |s|
  s.name = 'GoatPenRs'
  s.version = '0.0.0'
  s.summary = 'Rust client core and conversation cache for GOAT mobile'
  s.description = 'goat2-client-ffi (UniFFI) behind the GoatPenRs and GoatConversationCache Expo modules.'
  s.homepage = 'https://goat.si'
  s.license = { :type => 'UNLICENSED' }
  s.author = { 'GOAT 2' => 'hello@goat.si' }
  # GoatNativeControls (NativeSuspension) needs iOS 18, the app's deployment target.
  s.platforms = { :ios => '18.0' }
  s.source = { :path => '.' }
  s.static_framework = true
  # ios/tests holds the Swift smoke test (generate-bindings.sh --check); it is not part of the app. The bindings are the
  # copy build-goat-pen-rs.sh made next to the library they were generated with, never generated/.
  s.source_files = ['ios/*.swift', 'ios/Vendor/GoatClientCore.swift']
  # The prelinked static archive calls Apple's trust and TLS APIs.
  s.frameworks = 'Security', 'CoreFoundation'
  s.vendored_frameworks = 'ios/Vendor/GoatClientCoreFFI.xcframework'
  s.preserve_paths = 'scripts/check-ios-artifacts.sh'
  s.script_phase = {
    :name => 'Check goat-pen-rs artifacts',
    :script => '"${PODS_TARGET_SRCROOT}/scripts/check-ios-artifacts.sh" "${PODS_TARGET_SRCROOT}"',
    :execution_position => :before_compile,
  }
  s.swift_version = '5.9'
  s.pod_target_xcconfig = {
    'DEFINES_MODULE' => 'YES',
    # The xcframework has no x86_64 simulator slice (as GhosttyKit).
    'EXCLUDED_ARCHS[sdk=iphonesimulator*]' => 'x86_64',
  }
  s.user_target_xcconfig = { 'EXCLUDED_ARCHS[sdk=iphonesimulator*]' => 'x86_64' }
  s.dependency 'ExpoModulesCore'
  # GoatClientCoreSockets implements GoatPenNative's NativeFrameSink.
  s.dependency 'GoatPenNative'
  # GoatConversationCacheHost joins GoatNativeControls' NativeSuspension.
  s.dependency 'GoatNativeControls'
  # GoatFeedReducerBridge registers with GoatThreadFeedNative's FeedReducerRegistry.
  s.dependency 'GoatThreadFeedNative'
end
