package com.manymath.airdrop

/** Initializes btleplug's Android adapter cache before Dart starts scanning. */
object AirdropAndroidBridge {
    @Volatile
    private var loaded: Boolean = false

    @JvmStatic
    external fun nativeInit(): Boolean

    @JvmStatic
    fun init(): Boolean {
        if (!loaded) {
            System.loadLibrary("airdrop_cli")
            loaded = true
        }
        return nativeInit()
    }
}
