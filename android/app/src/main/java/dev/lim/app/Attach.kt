package dev.lim.app

// Attaching images to a message, showing the ones that were sent, and taking
// what another app shares.

import android.content.ContentResolver
import android.content.Context
import android.graphics.Bitmap
import android.graphics.ImageDecoder
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.core.content.FileProvider
import java.io.ByteArrayOutputStream
import java.io.File
import java.nio.ByteBuffer
import java.util.UUID

/** An image waiting to be sent, under the name it will be uploaded as. */
class Pending(val name: String, val bytes: ByteArray, val image: ImageBitmap)

/** A sent image, as far as it has come. */
sealed interface Sent {
    data object Asked : Sent
    data object Gone : Sent
    data class Here(val image: ImageBitmap) : Sent
}

/** For markdown to fetch the images it shows. */
val LocalStore = staticCompositionLocalOf<Store?> { null }

/** Bytes of an image as a bitmap, no side longer than [most], turned as it was taken. */
fun decode(bytes: ByteArray, most: Int): Bitmap =
    ImageDecoder.decodeBitmap(ImageDecoder.createSource(ByteBuffer.wrap(bytes))) { decoder, info, _ ->
        val (width, height) = scaled(info.size.width, info.size.height, most)
        decoder.setTargetSize(width, height)
        // A hardware bitmap cannot be encoded again.
        decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
    }

/** Reads an image to be attached. Throws if it is not one, or cannot be made small enough. */
fun readImage(resolver: ContentResolver, uri: Uri): Pending {
    // Another app says what to read: never a file of our own.
    require(uri.scheme == ContentResolver.SCHEME_CONTENT) { "Not a shared image" }
    val source = resolver.openInputStream(uri)!!.use { it.readBytes() }
    var mime: String? = null
    var width = 0
    var height = 0
    ImageDecoder.decodeDrawable(ImageDecoder.createSource(ByteBuffer.wrap(source))) { decoder, info, _ ->
        mime = info.mimeType
        width = info.size.width
        height = info.size.height
        decoder.setTargetSize(1, 1)
    }
    var extension = asIs(mime, width, height, source.size)
    var bytes = source
    if (extension == null) {
        val bitmap = decode(source, scaled(width, height).let { maxOf(it.first, it.second) })
        fun encoded(format: Bitmap.CompressFormat) =
            ByteArrayOutputStream().also { bitmap.compress(format, 88, it) }.toByteArray()
        // A screenshot stays sharp as a PNG, when that is not too large.
        val png = if (mime == "image/png") encoded(Bitmap.CompressFormat.PNG).takeIf { it.size <= 4 shl 20 } else null
        bytes = png ?: encoded(Bitmap.CompressFormat.JPEG)
        extension = if (png != null) "png" else "jpg"
    }
    require(bytes.size <= MaxImage) { "That image is too large to attach" }
    return Pending("${UUID.randomUUID()}.$extension", bytes, decode(bytes, 512).asImageBitmap())
}

/** The button that offers a photo or the camera, for the message [field]. */
@Composable
fun AttachButton(store: Store, field: String, modifier: Modifier = Modifier) {
    val context = LocalContext.current
    var open by remember { mutableStateOf(false) }
    // Kept while the camera app is up.
    var taking by rememberSaveable { mutableStateOf<String?>(null) }
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.PickMultipleVisualMedia()) {
        store.attach(field, it)
    }
    val camera = rememberLauncherForActivityResult(ActivityResultContracts.TakePicture()) { took ->
        val file = taking?.let(::File) ?: return@rememberLauncherForActivityResult
        taking = null
        if (took) store.attach(field, listOf(photoUri(context, file))) { file.delete() } else file.delete()
    }
    Box(modifier) {
        GlyphButton(R.drawable.ic_paperclip, "Attach an image", LocalPalette.current.ink2, size = 20.dp) { open = true }
        Menu(open, { open = false }) {
            DropdownMenuItem({ Text("Photo") }, {
                open = false
                pick.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
            }, leadingIcon = { Glyph(R.drawable.ic_image, LocalPalette.current.ink2, 18.dp) })
            DropdownMenuItem({ Text("Camera") }, {
                open = false
                val file = File(File(context.cacheDir, "camera").apply { mkdirs() }, "${UUID.randomUUID()}.jpg")
                taking = file.path
                try {
                    camera.launch(photoUri(context, file))
                } catch (_: android.content.ActivityNotFoundException) {
                    store.failure = "There is no camera app"
                }
            }, leadingIcon = { Glyph(R.drawable.ic_camera, LocalPalette.current.ink2, 18.dp) })
        }
    }
}

private fun photoUri(context: Context, file: File) =
    FileProvider.getUriForFile(context, context.packageName + ".files", file)

/** The images waiting under a field, each with a button to take it off. */
@Composable
fun Thumbnails(store: Store, field: String, modifier: Modifier = Modifier) {
    val p = LocalPalette.current
    val waiting = store.attached[field].orEmpty()
    val reading = (store.reading[field] ?: 0) > 0
    if (waiting.isEmpty() && !reading) return
    Row(
        modifier.horizontalScroll(rememberScrollState()).padding(vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        for (pending in waiting) {
            Box(contentAlignment = Alignment.TopEnd) {
                Image(
                    pending.image, "Attached image",
                    Modifier.padding(top = 6.dp, end = 10.dp).height(64.dp).widthIn(max = 140.dp)
                        .clip(Flat).border(1.dp, p.edge, Flat),
                    contentScale = ContentScale.Crop,
                )
                Box(
                    Modifier.size(32.dp).clickable(onClickLabel = "Remove the image") {
                        store.detach(field, pending.name)
                    },
                    contentAlignment = Alignment.TopEnd,
                ) {
                    Box(
                        Modifier.size(20.dp).clip(Flat).background(p.surface).border(1.dp, p.edge, Flat),
                        contentAlignment = Alignment.Center,
                    ) { Glyph(R.drawable.ic_x, p.ink, 14.dp, label = "Remove the image") }
                }
            }
        }
        if (reading) Dim("Reading the image…")
    }
}

/** An image a message links to, fetched when it is first shown. A tap shows it whole. */
@Composable
fun SentImage(name: String, modifier: Modifier = Modifier) {
    val p = LocalPalette.current
    val store = LocalStore.current ?: return
    val shown = store.pictures[name]
    LaunchedEffect(name, store.connected, shown == null) { store.want(name) }
    var full by remember { mutableStateOf(false) }
    when (shown) {
        is Sent.Here -> {
            Image(
                shown.image, "Screenshot",
                modifier.heightIn(max = 320.dp).clip(Flat).border(1.dp, p.edge, Flat).clickable { full = true },
                contentScale = ContentScale.Fit,
            )
            if (full) Dialog({ full = false }, DialogProperties(usePlatformDefaultWidth = false)) {
                Box(
                    Modifier.fillMaxSize().background(Color.Black).clickable { full = false },
                    contentAlignment = Alignment.Center,
                ) { Image(shown.image, "Screenshot", Modifier.fillMaxSize(), contentScale = ContentScale.Fit) }
            }
        }
        Sent.Gone -> Text("A screenshot that is gone", modifier, color = p.ink3)
        else -> Text("Loading screenshot…", modifier, color = p.ink3)
    }
}

/** Asks which agent gets what another app shared. */
@Composable
fun ShareScreen(store: Store) {
    val p = LocalPalette.current
    TopBar("Send to", { store.dropShared() })
    if ((store.reading[Shared] ?: 0) > 0) Dim("Reading the image…", Modifier.padding(16.dp))
    else Thumbnails(store, Shared, Modifier.fillMaxWidth().padding(horizontal = 16.dp))
    HorizontalDivider(color = p.line)
    val agents = store.rows.filter { it.node.type == "agent" }.sortedByDescending { it.node.restedAt }
    LazyColumn(Modifier.fillMaxSize()) {
        item {
            Row(
                Modifier.fillMaxWidth().clickable { store.sendShared(null) }.heightIn(min = 52.dp).padding(horizontal = 16.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Glyph(R.drawable.ic_plus, p.ink2, 16.dp)
                Text("A new agent", style = MaterialTheme.typography.bodyLarge)
            }
            HorizontalDivider(color = p.line)
        }
        items(agents, key = { it.node.id }) { row ->
            Tinted(row.tint) {
                val colors = LocalPalette.current
                Row(
                    Modifier.fillMaxWidth().clickable { store.sendShared(row.node.id) }
                        .heightIn(min = 52.dp).padding(horizontal = 16.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    StatusDot(row.node.status, store.asks.any { it.agent == row.node.id }, store.unread(row.node))
                    Column {
                        Text(
                            row.node.title, color = colors.accent, maxLines = 1, overflow = TextOverflow.Ellipsis,
                            style = MaterialTheme.typography.bodyLarge,
                        )
                        Dim(row.node.cwd.substringAfterLast('/'))
                    }
                }
            }
        }
    }
}
