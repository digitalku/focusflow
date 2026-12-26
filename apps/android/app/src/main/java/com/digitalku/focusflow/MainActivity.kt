package com.digitalku.focusflow

import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import com.digitalku.focusflow.ui.FocusFlowApp
import com.digitalku.focusflow.ui.FocusFlowTheme

class MainActivity : ComponentActivity() {
    private val model: AppModel by viewModels()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        if (savedInstanceState == null) take(intent)
        setContent { FocusFlowTheme(model.look) { FocusFlowApp(model) } }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        take(intent)
    }

    override fun onStart() {
        super.onStart()
        model.opened()
    }

    override fun onStop() {
        super.onStop()
        if (isChangingConfigurations) return
        model.sync.leaving()
    }

    /** The New task shortcut, and text shared from another app. */
    private fun take(intent: Intent?) {
        when (intent?.action) {
            NEW_TASK -> model.quickEntry()
            Intent.ACTION_SEND -> {
                val text = intent.getStringExtra(Intent.EXTRA_TEXT)?.trim().orEmpty()
                val subject = intent.getStringExtra(Intent.EXTRA_SUBJECT)?.trim().orEmpty()
                val title = subject.ifEmpty { text.lineSequence().first().take(200) }
                if (title.isEmpty()) return
                model.quickEntry(Draft(title = title, note = if (text == title) "" else text))
            }
        }
    }

    private companion object {
        const val NEW_TASK = "com.digitalku.focusflow.NEW_TASK"
    }
}
