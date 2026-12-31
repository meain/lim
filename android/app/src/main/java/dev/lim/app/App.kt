package dev.lim.app

// The screen at hand: pairing, home, the finished ones or an open node.

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier

@Composable
fun App(store: Store, modifier: Modifier) {
    Column(modifier.fillMaxSize()) {
        Column(Modifier.weight(1f)) {
            val open = store.stack.lastOrNull()
            when {
                store.pairing == null -> Pair(store)
                open == null -> if (store.catching) CatchUp(store) else Home(store)
                else -> {
                    BackHandler { store.close(open) }
                    NodeScreen(store, open)
                }
            }
        }
        UndoBar(store)
    }
    store.failure?.let {
        AlertDialog(
            onDismissRequest = { store.failure = null },
            confirmButton = { TextButton({ store.failure = null }) { Text("OK") } },
            text = { Text(it) },
        )
    }
}
