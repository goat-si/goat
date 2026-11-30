require 'json'
package = JSON.parse(File.read(File.join(__dir__, 'package.json')))
Pod::Spec.new do |s|
  s.name = 'GoatPenNative'
  s.version = package['version']
  s.summary = 'Pen service transport for GOAT mobile'
  s.description = 'Native Pen and WebSocket bridge.'
  s.homepage = 'https://t3tools.com'
  s.license = { :type => 'UNLICENSED' }
  s.author = { 'T3 Tools' => 'hello@t3tools.com' }
  s.platforms = { :ios => '16.1' }
  s.source = { :path => '.' }
  s.source_files = 'ios/*.swift'
  s.vendored_frameworks = 'ios/Vendor/GoatPen.xcframework'
  s.swift_version = '5.9'
  s.dependency 'ExpoModulesCore'
end
