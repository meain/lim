package dev.lim.app

// Markdown as it is drawn.

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp

@Composable
fun Markup(text: String, modifier: Modifier = Modifier, style: TextStyle = MaterialTheme.typography.bodyLarge) {
    val raised = LocalPalette.current.raised
    Text(
        buildAnnotatedString {
            for (span in spans(text)) {
                val look = when (span.style) {
                    Style.Plain -> SpanStyle()
                    Style.Bold -> SpanStyle(fontWeight = FontWeight.SemiBold)
                    Style.Italic -> SpanStyle(fontStyle = FontStyle.Italic)
                    Style.Code -> SpanStyle(fontFamily = FontFamily.Monospace, background = raised)
                }
                withStyle(look) { append(span.text) }
            }
        },
        modifier,
        style = style,
    )
}

@Composable
fun BlockView(block: Block, modifier: Modifier = Modifier, body: TextStyle = MaterialTheme.typography.bodyLarge) {
    val p = LocalPalette.current
    val type = MaterialTheme.typography
    when (block.kind) {
        BlockKind.Code -> if (block.isLetter) LetterView(block, modifier) else Text(
            block.text,
            modifier.fillMaxWidth().background(p.raised, Flat).padding(horizontal = 10.dp, vertical = 6.dp),
            style = Code,
        )
        BlockKind.Heading -> Markup(
            block.text, modifier.padding(top = 6.dp),
            when (block.level) {
                1 -> type.titleLarge
                2 -> type.titleMedium
                else -> type.titleSmall
            },
        )
        BlockKind.Bullet -> Markup(block.text, modifier.padding(start = (block.level * 16).dp), body)
        BlockKind.Paragraph -> Markup(block.text, modifier, body)
    }
}

@Composable
fun Markdown(text: String, modifier: Modifier = Modifier, body: TextStyle = MaterialTheme.typography.bodyLarge) {
    val parsed = remember(text) { blocks(text) }
    SelectionContainer(modifier) {
        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) { parsed.forEach { BlockView(it, body = body) } }
    }
}
