require 'json'

package = JSON.parse(File.read(File.join(__dir__, 'package.json')))

Pod::Spec.new do |s|
  s.name = 'GoatThreadFeedNative'
  s.version = package['version']
  s.summary = 'Native thread and GOAT Bot feed for GOAT mobile.'
  s.description = 'UIKit collection view feed with native cells, in-place streaming and a capped WebView pool.'
  s.homepage = 'https://goat.si'
  s.license = { :type => 'UNLICENSED' }
  s.author = { 'GOAT 2' => 'hello@goat.si' }
  s.platforms = { :ios => '16.1' }
  s.source = { :path => '.' }
  s.source_files = 'ios/**/*.{h,m,mm,swift}'
  s.frameworks = 'UIKit', 'WebKit'
  s.swift_version = '5.9'
  s.dependency 'ExpoModulesCore'
  s.dependency 'ReactNativeEnrichedMarkdown'
end
