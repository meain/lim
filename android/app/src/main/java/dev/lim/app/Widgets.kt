package dev.lim.app

// A widget's blocks.

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.ui.draw.clip
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import uniffi.lim_ffi.MdRich

/** A progress value as the desktop writes it. */
fun percent(value: Float) = "${Math.round(value * 100)}%"

@Composable
fun Widget(store: Store, node: Node) {
    val p = LocalPalette.current
    // Buttons prompt the agent that owns the widget.
    val owner = widgetOwner(store.allRows, node.id)
    for (block in node.kind.optJSONArray("blocks").objects()) {
        when (block.getString("type")) {
            "markdown" -> Markdown(block.getString("text"))
            "metric" -> Column {
                Dim(block.getString("label"))
                Text(block.getString("value"), style = MaterialTheme.typography.titleLarge)
            }
            "progress" -> Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                val value = block.getDouble("value").toFloat().coerceIn(0f, 1f)
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                    Dim(block.getString("label"), Modifier.weight(1f))
                    Dim(percent(value))
                }
                Box(Modifier.fillMaxWidth().height(6.dp).clip(CircleShape).background(p.sel)) {
                    Box(Modifier.fillMaxWidth(value).fillMaxHeight().background(p.ink2))
                }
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
