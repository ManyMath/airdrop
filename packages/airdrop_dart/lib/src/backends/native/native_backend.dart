import '../../airdrop_backend.dart';

import 'native_backend_ffi.dart'
    if (dart.library.js_interop) 'native_backend_web.dart'
    as impl;

AirdropBackend? createNativeBackend() => impl.createNativeBackend();
