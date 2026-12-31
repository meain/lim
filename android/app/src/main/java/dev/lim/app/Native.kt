package dev.lim.app

import android.content.Context

/** What the Rust library needs from Android, which its generated bindings cannot pass. */
object Native {
    init {
        System.loadLibrary("lim_ffi")
    }

    external fun init(context: Context)
}
