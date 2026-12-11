Pod::Spec.new do |s|
  s.name           = 'GoatWatchBridge'
  s.version        = '1.0.0'
  s.summary        = 'Apple Watch WatchConnectivity companion bridge for GOAT mobile.'
  s.description    = 'Pushes <=4 KiB applicationContext snapshots to Apple Watch and forwards idempotent transferUserInfo approval replies.'
  s.author         = 'GOAT 2'
  s.homepage       = 'https://goat.si'
  s.platforms      = {
    :ios => '18.0',
  }
  s.source         = { :path => '.' }
  s.static_framework = true

  s.dependency 'ExpoModulesCore'
  s.frameworks = 'WatchConnectivity'
  s.pod_target_xcconfig = {
    'DEFINES_MODULE' => 'YES',
  }
  s.source_files = '**/*.{h,m,mm,swift}'
end
