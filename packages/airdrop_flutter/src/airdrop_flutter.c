// Shared C source for the iOS and macOS plugin frameworks.
//
// The real BLE entry points live in libairdrop_cli (the Rust crate), which
// the podspec force-links into the framework via -force_load. This file only
// has to make the framework non-empty so Xcode is happy compiling it.

void airdrop_flutter_keep_alive(void) {}
