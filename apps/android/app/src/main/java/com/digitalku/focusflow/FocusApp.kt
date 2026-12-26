package com.digitalku.focusflow

import android.app.Application
import com.digitalku.focusflow.core.Core
import com.digitalku.focusflow.core.SyncManager
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob

class FocusApp : Application() {
    /** Lives as long as the process: saving and syncing outlast a screen. */
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    val core by lazy { Core(this) }
    val sync by lazy { SyncManager(this, core, scope) }
}
