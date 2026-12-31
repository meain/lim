package dev.lim.app

// Markdown as it is drawn. Rust parses it, colours code and draws diagrams.

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.graphics.BitmapFactory
import android.net.Uri
import android.util.LruCache
import android.widget.Toast
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import uniffi.lim_ffi.CodeMark
import uniffi.lim_ffi.MdAlign
import uniffi.lim_ffi.MdBlock
import uniffi.lim_ffi.MdBody
import uniffi.lim_ffi.MdRich
import uniffi.lim_ffi.MdStyle
import uniffi.lim_ffi.highlightCode
import uniffi.lim_ffi.markdownBlocks
import uniffi.lim_ffi.markdownInline
import uniffi.lim_ffi.renderMermaid

fun openLink(context: Context, link: String) {
    try {
        context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(link)))
    } catch (_: ActivityNotFoundException) {
        Toast.makeText(context, "No app opens this link", Toast.LENGTH_SHORT).show()
    }
}

@Composable
private fun annotated(rich: MdRich): AnnotatedString {
    val p = LocalPalette.current
    val context = LocalContext.current
    return remember(rich, p.dark) {
        buildAnnotatedString {
            append(rich.text)
            for (mark in rich.marks) {
                val from = mark.start.toInt()
                val to = mark.end.toInt()
                when (val style = mark.style) {
                    is MdStyle.Strong -> addStyle(SpanStyle(fontWeight = FontWeight.SemiBold), from, to)
                    is MdStyle.Emphasis -> addStyle(SpanStyle(fontStyle = FontStyle.Italic), from, to)
                    is MdStyle.Strike -> addStyle(SpanStyle(textDecoration = TextDecoration.LineThrough), from, to)
                    is MdStyle.Code -> addStyle(SpanStyle(fontFamily = FontFamily.Monospace, background = p.raised), from, to)
                    is MdStyle.Link -> addLink(
                        LinkAnnotation.Url(
                            style.url,
                            TextLinkStyles(SpanStyle(color = p.here, textDecoration = TextDecoration.Underline)),
                        ) { openLink(context, style.url) },
                        from, to,
                    )
                }
            }
        }
    }
}

/** A line of markdown, such as a title, with its blocks run together. */
@Composable
fun Markup(
    text: String, modifier: Modifier = Modifier, style: TextStyle = MaterialTheme.typography.bodyLarge,
    maxLines: Int = Int.MAX_VALUE,
) {
    val rich = remember(text) { markdownInline(text) }
    Text(annotated(rich), modifier, style = style, maxLines = maxLines, overflow = TextOverflow.Ellipsis)
}

@Composable
fun Markdown(text: String, modifier: Modifier = Modifier, body: TextStyle = MaterialTheme.typography.bodyLarge) {
    val parsed = remember(text) { markdownBlocks(text) }
    SelectionContainer(modifier) { Blocks(parsed, body = body) }
}

@Composable
fun Blocks(blocks: List<MdBlock>, modifier: Modifier = Modifier, body: TextStyle = MaterialTheme.typography.bodyLarge) {
    Column(modifier) {
        blocks.forEachIndexed { i, block ->
            val gap = when {
                i == 0 -> 0.dp
                // Items of a list sit closer than paragraphs.
                block.marker != null && blocks[i - 1].depth > 0u -> 2.dp
                else -> 8.dp
            }
            BlockView(block, gap, body)
        }
    }
}

@Composable
private fun BlockView(block: MdBlock, gap: androidx.compose.ui.unit.Dp, body: TextStyle) {
    val p = LocalPalette.current
    val quotes = block.quote.toInt()
    // The bars are drawn over the gap too, so that they join up.
    Box(
        Modifier.fillMaxWidth()
            .drawBehind {
                repeat(quotes) {
                    drawRect(p.edge, Offset(it * 12.dp.toPx(), 0f), Size(3.dp.toPx(), size.height))
                }
            }
            .padding(start = (quotes * 12).dp, top = gap),
    ) {
        CompositionLocalProvider(LocalContentColor provides if (quotes > 0) p.ink2 else LocalContentColor.current) {
            val marker = block.marker
            val indent = (block.depth.toInt() - if (marker != null) 1 else 0).coerceAtLeast(0)
            Row(Modifier.padding(start = (indent * 20).dp)) {
                if (marker != null) Text(marker, Modifier.widthIn(min = 20.dp).padding(end = 6.dp), color = p.ink2, style = body)
                Body(block.body, Modifier.weight(1f), body)
            }
        }
    }
}

@Composable
private fun Body(block: MdBody, modifier: Modifier, body: TextStyle) {
    val p = LocalPalette.current
    val type = MaterialTheme.typography
    when (block) {
        is MdBody.Paragraph -> Text(annotated(block.rich), modifier, style = body)
        is MdBody.Heading -> Text(
            annotated(block.rich), modifier.padding(top = 4.dp),
            color = if (block.level > 3u) p.ink2 else LocalContentColor.current,
            style = when (block.level.toInt()) {
                1 -> type.titleLarge
                2 -> type.titleMedium
                else -> type.titleSmall
            },
        )
        is MdBody.Code -> when {
            block.lang == "draft" -> LetterView(block.text, block.info, modifier)
            block.lang == "mermaid" -> DiagramView(block.text, modifier)
            else -> CodeView(block.lang, block.text, modifier)
        }
        is MdBody.Table -> TableView(block.align, block.rows, modifier, body)
        is MdBody.Picture -> SentImage(block.name, modifier)
        is MdBody.Rule -> HorizontalDivider(modifier.padding(vertical = 4.dp), color = p.edge)
    }
}

/** Code that scrolls sideways, with its language and colours. */
@Composable
fun CodeView(lang: String, code: String, modifier: Modifier = Modifier) {
    val p = LocalPalette.current
    // With the code they are for: more may have been written since.
    val coloured by produceState("" to emptyList<CodeMark>(), lang, code) {
        value = code to withContext(Dispatchers.Default) { highlightCode(lang, code) }
    }
    val text = remember(code, coloured, p.dark) {
        buildAnnotatedString {
            append(code)
            val (of, marks) = coloured
            if (code.startsWith(of)) {
                for (mark in marks) {
                    addStyle(SpanStyle(color = p.syntax.getValue(mark.`class`)), mark.start.toInt(), mark.end.toInt())
                }
            }
        }
    }
    Column(modifier.fillMaxWidth().background(p.raised, Flat).padding(vertical = 6.dp)) {
        if (lang.isNotEmpty()) {
            Text(lang, Modifier.padding(horizontal = 10.dp), color = p.ink3, style = MaterialTheme.typography.labelMedium)
        }
        Box(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState())) {
            Text(text, Modifier.padding(horizontal = 10.dp), style = Code, softWrap = false)
        }
    }
}

/**
 * A table that scrolls sideways. Columns are as wide as what is in them, up to
 * a width where it wraps. The first row is the header.
 */
@Composable
fun TableView(
    align: List<MdAlign>, rows: List<List<MdRich>>, modifier: Modifier = Modifier,
    style: TextStyle = MaterialTheme.typography.bodyLarge,
) {
    val p = LocalPalette.current
    val columns = rows.maxOfOrNull { it.size } ?: 0
    if (columns == 0) return
    Box(modifier.horizontalScroll(rememberScrollState())) {
        Layout({
            rows.forEachIndexed { r, row ->
                repeat(columns) { c ->
                    Box(
                        Modifier.background(if (r == 0) p.raised else p.surface).border(0.5.dp, p.edge)
                            .padding(horizontal = 8.dp, vertical = 4.dp),
                    ) {
                        Text(
                            annotated(row.getOrNull(c) ?: MdRich("", emptyList())),
                            Modifier.fillMaxWidth(),
                            style = if (r == 0) style.copy(fontWeight = FontWeight.SemiBold) else style,
                            textAlign = when (align.getOrNull(c)) {
                                MdAlign.CENTER -> TextAlign.Center
                                MdAlign.RIGHT -> TextAlign.Right
                                else -> TextAlign.Left
                            },
                        )
                    }
                }
            }
        }) { cells, _ ->
            val most = 240.dp.roundToPx()
            val widths = IntArray(columns) { c ->
                rows.indices.maxOf { cells[it * columns + c].maxIntrinsicWidth(Constraints.Infinity).coerceAtMost(most) }
            }
            val heights = IntArray(rows.size) { r ->
                (0 until columns).maxOf { cells[r * columns + it].maxIntrinsicHeight(widths[it]) }
            }
            val placed = cells.mapIndexed { i, cell ->
                cell.measure(Constraints.fixed(widths[i % columns], heights[i / columns]))
            }
            layout(widths.sum(), heights.sum()) {
                var y = 0
                heights.forEachIndexed { r, height ->
                    var x = 0
                    widths.forEachIndexed { c, width ->
                        placed[r * columns + c].place(x, y)
                        x += width
                    }
                    y += height
                }
            }
        }
    }
}

/** A drawn diagram, and its width and height in dp. */
private class Picture(val image: ImageBitmap, val width: Int, val height: Int)

/** Scrolling back to a diagram does not draw it again. */
private val pictures = object : LruCache<String, Picture>(48 shl 20) {
    override fun sizeOf(key: String, value: Picture) = value.image.width * value.image.height * 4
}

/** A mermaid diagram, fitted to the width. Its code until, or unless, it can be drawn. */
@Composable
private fun DiagramView(source: String, modifier: Modifier) {
    val dark = LocalPalette.current.dark
    val density = LocalDensity.current.density
    val key = "$dark $source"
    var picture by remember(key) { mutableStateOf(pictures.get(key)) }
    LaunchedEffect(key) {
        if (picture != null) return@LaunchedEffect
        picture = withContext(Dispatchers.Default) {
            renderMermaid(source, dark, density)?.let { drawn ->
                BitmapFactory.decodeByteArray(drawn.png, 0, drawn.png.size)?.let {
                    Picture(it.asImageBitmap(), drawn.width.toInt(), drawn.height.toInt())
                }
            }
        }?.also { pictures.put(key, it) }
    }
    val shown = picture ?: return CodeView("mermaid", source, modifier)
    var full by rememberSaveable(source) { mutableStateOf(false) }
    BoxWithConstraints(modifier.fillMaxWidth()) {
        val wide = shown.width.dp > maxWidth
        Column {
            if (full && wide) {
                Box(Modifier.horizontalScroll(rememberScrollState())) {
                    Image(shown.image, "Mermaid diagram", Modifier.size(shown.width.dp, shown.height.dp))
                }
            } else {
                Image(
                    shown.image, "Mermaid diagram",
                    Modifier.widthIn(max = shown.width.dp).fillMaxWidth()
                        .aspectRatio(shown.width.toFloat() / shown.height),
                )
            }
            if (wide) LinkButton({ full = !full }) { Text(if (full) "Fit" else "Full size") }
        }
    }
}
