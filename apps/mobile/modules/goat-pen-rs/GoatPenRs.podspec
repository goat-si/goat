# The phone's Rust library (crates/goat2-client-ffi) behind the GoatPenRs and GoatConversationCache Expo modules.
# scripts/build-goat-pen-rs.sh ios builds the vendored xcframework and the Swift bindings; plugins/withGoatPenRs.cjs
# leaves this pod out of a build whose artifacts are missing or stale (README "Linking").
xcframework = 'ios/Vendor/GoatClientCoreFFI.xcframework'
# The bindings the library was built with (build-goat-pen-rs.sh copies them next to it), not generated/.
bindings = 'ios/Vendor/GoatClientCore.swift'
missing = [xcframework, bindings].reject { |path| File.exist?(File.join(__dir__, path)) }
unless missing.empty?
  raise "GoatPenRs: missing #{missing.join(', ')}. Build them with apps/mobile/modules/goat-pen-rs/scripts/build-goat-pen-rs.sh ios, " \
        'or prebuild again with GOAT_MOBILE_LINK_PEN_RS=0 to build the app without goat-pen-rs.'
end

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
  # ios/tests holds the Swift smoke test (generate-bindings.sh --check); it is not part of the app.
  s.source_files = ['ios/*.swift', bindings]
  s.vendored_frameworks = xcframework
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
end
