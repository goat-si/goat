require 'json'

package = JSON.parse(File.read(File.join(__dir__, 'package.json')))

Pod::Spec.new do |s|
  s.name = 'GoatBotRosterNative'
  s.version = package['version']
  s.summary = 'Native Bot Home roster for GOAT mobile.'
  s.description = 'UIKit view that draws the Bots tab pinned faces and bot rows from a model React Native builds.'
  s.homepage = 'https://goat.si'
  s.license = { :type => 'UNLICENSED' }
  s.author = { 'GOAT 2' => 'hello@goat.si' }
  s.platforms = { :ios => '16.1' }
  s.source = { :path => '.' }
  s.source_files = 'ios/**/*.{h,m,mm,swift}'
  s.exclude_files = 'ios/Tests/**/*'
  s.frameworks = 'UIKit', 'ImageIO'
  s.swift_version = '5.9'
  s.dependency 'ExpoModulesCore'
end
