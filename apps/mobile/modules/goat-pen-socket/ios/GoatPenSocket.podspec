Pod::Spec.new do |s|
  s.name           = 'GoatPenSocket'
  s.version        = '1.0.0'
  s.summary        = 'Network.framework WebSocket for GOAT Pen relay transport.'
  s.description    = 'WebSocket client on Apple Network.framework (NWConnection + NWProtocolWebSocket) with no compression extension, no redirects, arbitrary 16-bit close codes, and exact bufferedAmount accounting.'
  s.author         = 'GOAT'
  s.homepage       = 'https://goat.si'
  s.platforms      = {
    :ios => '18.0',
  }
  s.source         = { :path => '.' }
  s.static_framework = true

  s.dependency 'ExpoModulesCore'
  s.frameworks     = 'Network'
  s.pod_target_xcconfig = {
    'DEFINES_MODULE' => 'YES',
  }
  s.source_files = '**/*.{h,m,mm,swift,hpp,cpp}'
end
