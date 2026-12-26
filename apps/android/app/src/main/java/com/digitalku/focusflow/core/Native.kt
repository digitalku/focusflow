package com.digitalku.focusflow.core

/** The Rust core (crates/bridge). Use [Core] instead of calling this. */
internal object Native {
    init {
        System.loadLibrary("focusflow_bridge")
    }

    @JvmStatic external fun open(dataDir: String, deviceName: String, appVersion: String): String

    @JvmStatic external fun call(command: String): String
}
