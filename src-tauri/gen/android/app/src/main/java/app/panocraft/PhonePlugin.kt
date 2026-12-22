package app.panocraft

import android.Manifest
import android.app.Activity
import android.app.ActivityManager
import android.content.ClipData
import android.content.ContentValues
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.ColorSpace
import android.graphics.ImageDecoder
import android.net.Uri
import android.os.Build
import android.provider.MediaStore
import android.provider.OpenableColumns
import androidx.activity.result.ActivityResult
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import androidx.exifinterface.media.ExifInterface
import app.tauri.annotation.ActivityCallback
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSArray
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import java.io.File
import java.util.concurrent.ExecutionException
import java.util.concurrent.Executors
import kotlin.concurrent.thread

@InvokeArg
class PickArgs {
  lateinit var kind: String
  lateinit var dir: String
}

@InvokeArg
class PublishArgs {
  lateinit var path: String
}

@InvokeArg
class ShowArgs {
  lateinit var target: String
  var share: Boolean = false
}

@InvokeArg
class WorkArgs {
  lateinit var title: String
  lateinit var text: String
  var progress: Int = 0
}

/** The phone's side of src-tauri/src/android.rs. */
@TauriPlugin
class PhonePlugin(private val activity: Activity) : Plugin(activity) {
  // --- choosing files ---------------------------------------------------------

  @Command
  fun pick(invoke: Invoke) {
    val args = invoke.parseArgs(PickArgs::class.java)
    val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
    when (args.kind) {
      "photos" -> intent.setType("image/*").putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
      "video" -> intent.setType("video/*")
      // Android does not know this type of file: it cannot list them alone
      else -> intent.setType("*/*")
    }
    startActivityForResult(invoke, intent, "picked")
  }

  @ActivityCallback
  fun picked(invoke: Invoke, result: ActivityResult) {
    val uris = mutableListOf<Uri>()
    if (result.resultCode == Activity.RESULT_OK) {
      result.data?.clipData?.let { for (i in 0 until it.itemCount) uris.add(it.getItemAt(i).uri) }
      if (uris.isEmpty()) result.data?.data?.let { uris.add(it) }
    }
    val dir = File(invoke.parseArgs(PickArgs::class.java).dir)
    thread {
      try {
        invoke.resolve(JSObject().put("files", JSArray(bring(uris, dir).map { it.path })))
      } catch (e: Throwable) {
        invoke.reject("Fichiers illisibles : ${e.message}")
      }
    }
  }

  /** Copies what other applications lend: the engine reads files. */
  private fun bring(uris: List<Uri>, dir: File): List<File> {
    dir.mkdirs()
    class Item(val uri: Uri, val modern: Boolean, val file: File)
    val taken = mutableSetOf<String>()
    val items = uris.map { uri ->
      val name = File(nameOf(uri))
      val type = activity.contentResolver.getType(uri) ?: ""
      val modern = type.contains("hei") || type.contains("avif") || type.contains("webp") || name.extension.lowercase() in listOf("heic", "heif", "avif", "webp")
      val extension = if (modern) "jpg" else name.extension
      val dot = if (extension.isEmpty()) "" else ".$extension"
      var file = File(dir, name.nameWithoutExtension + dot)
      var k = 2
      while (!taken.add(file.name.lowercase())) file = File(dir, "${name.nameWithoutExtension} (${k++})$dot")
      Item(uri, modern, file)
    }
    // a decoded photo takes up to 200 MB: a few together, if there is room
    val memory = ActivityManager.MemoryInfo().also { activity.getSystemService(ActivityManager::class.java).getMemoryInfo(it) }
    val pool = Executors.newFixedThreadPool(if (items.size > 1 && memory.availMem > 3L shl 30) 3 else 1)
    try {
      items.map { pool.submit { if (it.modern) toJpeg(it.uri, it.file) else copy(it.uri, it.file) } }.forEach { it.get() }
    } catch (e: ExecutionException) {
      throw e.cause ?: e
    } finally {
      pool.shutdownNow()
    }
    return items.map { it.file }
  }

  private fun copy(uri: Uri, file: File) {
    activity.contentResolver.openInputStream(uri)!!.use { i -> file.outputStream().use { i.copyTo(it, 1 shl 20) } }
  }

  private fun nameOf(uri: Uri): String {
    var name: String? = null
    activity.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { if (it.moveToFirst()) name = it.getString(0) }
    return (name ?: "image").replace(Regex("[/\\\\:*?\"<>|\\p{Cntrl}]"), "_").trimStart('.').ifEmpty { "image" }
  }

  /** The engine does not read HEIC: same picture as a JPEG, which keeps the lens. */
  private fun toJpeg(uri: Uri, file: File) {
    val source = ImageDecoder.createSource(activity.contentResolver, uri)
    val picture = ImageDecoder.decodeBitmap(source) { d, _, _ ->
      d.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
      // the panorama is written without a colour profile: the wider colours of
      // recent phones would come out dull
      d.setTargetColorSpace(ColorSpace.get(ColorSpace.Named.SRGB))
    }
    // (HDR photos: no second picture hidden in the file)
    if (Build.VERSION.SDK_INT >= 34) picture.gainmap = null
    file.outputStream().use { picture.compress(Bitmap.CompressFormat.JPEG, 97, it) }
    picture.recycle()
    activity.contentResolver.openInputStream(uri)?.use { i ->
      val from = ExifInterface(i)
      val to = ExifInterface(file)
      // (not the orientation: the picture is already upright)
      for (tag in listOf(
        ExifInterface.TAG_FOCAL_LENGTH, ExifInterface.TAG_FOCAL_LENGTH_IN_35MM_FILM, ExifInterface.TAG_MAKE, ExifInterface.TAG_MODEL,
        ExifInterface.TAG_LENS_MODEL, ExifInterface.TAG_EXPOSURE_TIME, ExifInterface.TAG_F_NUMBER, ExifInterface.TAG_PHOTOGRAPHIC_SENSITIVITY,
        ExifInterface.TAG_DATETIME_ORIGINAL, ExifInterface.TAG_DIGITAL_ZOOM_RATIO,
      )) from.getAttribute(tag)?.let { to.setAttribute(tag, it) }
      to.saveAttributes()
    }
  }

  // --- results -----------------------------------------------------------------

  private fun typeOf(name: String) = when (name.substringAfterLast('.').lowercase()) {
    "jpg", "jpeg" -> "image/jpeg"
    "png" -> "image/png"
    "tif", "tiff" -> "image/tiff"
    else -> "application/octet-stream"
  }

  @Command
  fun publish(invoke: Invoke) {
    val file = File(invoke.parseArgs(PublishArgs::class.java).path)
    thread {
      val resolver = activity.contentResolver
      val values = ContentValues().apply {
        put(MediaStore.Images.Media.DISPLAY_NAME, file.name)
        put(MediaStore.Images.Media.MIME_TYPE, typeOf(file.name))
        put(MediaStore.Images.Media.RELATIVE_PATH, "Pictures/PanoCraft")
        // not shown before it is whole
        put(MediaStore.Images.Media.IS_PENDING, 1)
      }
      var uri: Uri? = null
      try {
        uri = resolver.insert(MediaStore.Images.Media.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY), values)!!
        resolver.openOutputStream(uri)!!.use { o -> file.inputStream().use { it.copyTo(o, 1 shl 20) } }
        resolver.update(uri, ContentValues().apply { put(MediaStore.Images.Media.IS_PENDING, 0) }, null, null)
        invoke.resolve(JSObject().put("uri", uri.toString()))
      } catch (e: Throwable) {
        uri?.let { resolver.delete(it, null, null) }
        invoke.reject("Enregistrement dans la galerie impossible : ${e.message}")
      }
    }
  }

  @Command
  fun show(invoke: Invoke) {
    val args = invoke.parseArgs(ShowArgs::class.java)
    try {
      val uri = if (args.target.startsWith("content:")) Uri.parse(args.target) else FileProvider.getUriForFile(activity, "${activity.packageName}.fileprovider", File(args.target))
      val type = activity.contentResolver.getType(uri) ?: "*/*"
      val intent = if (args.share) Intent(Intent.ACTION_SEND).setType(type).putExtra(Intent.EXTRA_STREAM, uri) else Intent(Intent.ACTION_VIEW).setDataAndType(uri, type)
      intent.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
      intent.clipData = ClipData.newRawUri(null, uri)
      activity.startActivity(if (args.share) Intent.createChooser(intent, null) else intent)
      invoke.resolve(JSObject())
    } catch (e: Exception) {
      invoke.reject("Aucune application ne peut ouvrir ce fichier.")
    }
  }

  /** Android's own screen takes over: it asks, installs, and closes this application. */
  @Command
  fun install(invoke: Invoke) {
    val file = File(invoke.parseArgs(PublishArgs::class.java).path)
    try {
      val packages = activity.packageManager
      val next = packages.getPackageArchiveInfo(file.path, PackageManager.GET_SIGNING_CERTIFICATES)
      if (next == null || next.packageName != activity.packageName) return invoke.reject("Ce fichier n'est pas une mise à jour de PanoCraft.")
      val ours = packages.getPackageInfo(activity.packageName, PackageManager.GET_SIGNING_CERTIFICATES).signingInfo?.apkContentsSigners?.toSet()
      val theirs = next.signingInfo?.apkContentsSigners?.toSet()
      // (Android would only say « application non installée »)
      if (theirs != null && ours != theirs) return invoke.reject("Cette version est signée avec une autre clé : désinstallez d'abord PanoCraft, puis installez-la depuis GitHub.")
      val uri = FileProvider.getUriForFile(activity, "${activity.packageName}.fileprovider", file)
      activity.startActivity(Intent(Intent.ACTION_VIEW).setDataAndType(uri, "application/vnd.android.package-archive").addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION))
      invoke.resolve(JSObject())
    } catch (e: Exception) {
      invoke.reject("Installation impossible : ${e.message}")
    }
  }

  @Command
  fun leave(invoke: Invoke) {
    activity.runOnUiThread { activity.moveTaskToBack(true) }
    invoke.resolve(JSObject())
  }

  // --- long jobs ------------------------------------------------------------------

  private var asked = false

  @Command
  fun work(invoke: Invoke) {
    val a = invoke.parseArgs(WorkArgs::class.java)
    if (!asked && Build.VERSION.SDK_INT >= 33 && ContextCompat.checkSelfPermission(activity, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
      asked = true
      // refused, the job goes on all the same: its notification is only not shown
      ActivityCompat.requestPermissions(activity, arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1)
    }
    WorkService.tell(activity.applicationContext, a.title, a.text, a.progress)
    invoke.resolve(JSObject())
  }

  @Command
  fun rest(invoke: Invoke) {
    WorkService.stop(activity.applicationContext)
    invoke.resolve(JSObject())
  }
}
