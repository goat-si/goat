require 'json'
package = JSON.parse(File.read(File.join(__dir__, 'package.json')))
Pod::Spec.new do |s|
  s.name = 'GoatPenNative'
  s.version = package['version']
  s.summary = 'Pen service transport for GOAT mobile'
  s.description = 'Native Pen and WebSocket bridge.'
  s.homepage = 'https://goat.si'
  s.license = { :type => 'UNLICENSED' }
  s.author = { 'GOAT 2' => 'hello@goat.si' }
  s.platforms = { :ios => '18.0' }
  s.source = { :path => '.' }
  s.source_files = 'ios/*.swift'
  s.vendored_frameworks = 'ios/Vendor/GoatPen.xcframework'
  s.swift_version = '5.9'
  s.dependency 'ExpoModulesCore'
  s.dependency 'GoatNativeControls'
end
