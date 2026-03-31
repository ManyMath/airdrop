Pod::Spec.new do |s|
  s.name             = 'airdrop_flutter'
  s.version          = '0.0.1'
  s.summary          = 'Flutter plugin for BLE scanning and AirDrop discovery.'
  s.description      = <<-DESC
Flutter plugin wrapping the airdrop_cli Rust crate for BLE scanning and
AirDrop-compatible device discovery via FFI.
                       DESC
  s.homepage         = 'https://github.com/ManyMath/airdrop'
  s.license          = { :file => '../LICENSE' }
  s.author           = { 'ManyMath' => 'sneurlax@gmail.com' }

  s.source           = { :path => '.' }
  s.source_files     = 'Classes/**/*'

  s.script_phase = {
    :name => 'Build airdrop_cli',
    :script => 'sh "$PODS_TARGET_SRCROOT/../cargokit/build_pod.sh" ../../../native/airdrop_cli airdrop_cli',
    :execution_position => :before_compile,
    :input_files => ['${BUILT_PRODUCTS_DIR}/cargokit_phony'],
    :output_files => ['${BUILT_PRODUCTS_DIR}/libairdrop_cli.a'],
  }

  s.dependency 'Flutter'
  s.platform = :ios, '13.0'

  s.pod_target_xcconfig = {
    'DEFINES_MODULE' => 'YES',
    'EXCLUDED_ARCHS[sdk=iphonesimulator*]' => 'i386',
    'OTHER_LDFLAGS' => '-force_load ${BUILT_PRODUCTS_DIR}/libairdrop_cli.a',
  }
  s.swift_version = '5.0'
end
