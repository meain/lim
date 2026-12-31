package dev.lim.app

// A widget's blocks.

import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import uniffi.lim_ffi.MdRich

@Composable
fun Widget(store: Store, node: Node) {
    val p = LocalPalette.current
    // Buttons prompt the agent that owns the widget: the nearest one above it.
    val owner = generateSequence(node.parent?.let(store::node)) { it.parent?.let(store::node) }
        .firstOrNull { it.type == "agent" }
    for (block in node.kind.optJSONArray("blocks").objects()) {
        when (block.getString("type")) {
            "markdown" -> Markdown(block.getString("text"))
            "metric" -> Column {
                Dim(block.getString("label"))
                Text(block.getString("value"), style = MaterialTheme.typography.titleLarge)
            }
            "progress" -> Column {
                Dim(block.getString("label"))
                val value = block.getDouble("value").toFloat()
                LinearProgressIndicator({ value }, Modifier.fillMaxWidth(), color = p.ink2)
            }
            "table" -> {
                val headers = block.getJSONArray("headers").strings()
                val rows = block.getJSONArray("rows").let { r -> List(r.length()) { r.getJSONArray(it).strings() } }
                // Cells are text as it is, not markdown.
                TableView(emptyList(), (listOf(headers) + rows).map { row -> row.map { MdRich(it, emptyList()) } })
            }
            "buttons" -> Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.horizontalScroll(rememberScrollState())) {
                for (button in block.getJSONArray("buttons").objects()) {
                    SecondaryButton(
                        { store.send(Commands.prompt(owner!!.id, button.getString("prompt"))) },
                        enabled = owner != null,
                    ) { Text(button.getString("label")) }
                }
            }
        }
    }
}
