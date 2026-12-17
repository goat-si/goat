Pod::Spec.new do |s|
  s.name           = 'GoatNativeControls'
  s.version        = '1.0.0'
  s.summary        = 'Native UIKit controls for GOAT mobile.'
  s.description    = 'UIKit-backed controls that match native iOS navigation chrome.'
  s.author         = 'GOAT 2'
  s.homepage       = 'https://goat.si'
  s.platforms      = {
    :ios => '18.0',
  }
  s.source         = { :path => '.' }
  s.static_framework = true

  s.dependency 'ExpoModulesCore'
  # Swift 5 language mode like the app target and the other app pods: PenLANDiscovery (moved here from GoatPenNative,
  # which pins 5.9) predates Swift 6's strict Sendable checks.
  s.swift_version = '5.9'
  s.pod_target_xcconfig = {
    'DEFINES_MODULE' => 'YES',
  }
  s.resource_bundles = { 'GoatNativeControlIcons' => ['Resources/Icons/pull-request*.png'] }
  s.source_files = '**/*.{h,m,mm,swift,hpp,cpp}'
end
