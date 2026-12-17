package cn.bin.busic

import android.Manifest
import android.content.ClipData
import android.content.ClipboardManager
import android.content.ContentUris
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.graphics.Color
import android.graphics.PixelFormat
import android.graphics.drawable.ColorDrawable
import android.media.MediaMetadataRetriever
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Environment
import android.provider.MediaStore
import android.provider.Settings
import android.text.InputType
import android.util.Log
import android.util.Size
import android.view.View
import android.view.ViewGroup
import android.view.WindowInsets
import android.view.WindowInsetsAnimation
import android.view.WindowManager
import android.view.inputmethod.EditorInfo
import android.widget.FrameLayout
import androidx.activity.OnBackPressedCallback
import androidx.core.app.ActivityCompat
import androidx.core.content.ContextCompat
import androidx.core.view.WindowCompat
import com.google.androidgamesdk.GameActivity
import com.google.androidgamesdk.gametextinput.State
import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.File

/**
 * Ultra-thin Android GameActivity host for the pure-Rust Busic engine and egui UI.
 * Handles only Android OS contracts that strictly require Android SDK APIs:
 * runtime permissions, MediaStore queries, ContentResolver FDs, MediaSession service,
 * WindowInsets, clipboard, and external intent launches.
 */
class BusicActivity : GameActivity() {

    @Volatile
    private var insetTopPx: Int = 0

    @Volatile
    private var insetBottomPx: Int = 0

    @Volatile
    private var insetLeftPx: Int = 0

    @Volatile
    private var insetRightPx: Int = 0

    @Volatile
    private var imeBottomPx: Int = 0

    @Volatile
    private var lastImeText: String = ""

    @Volatile
    private var lastImeVisible: Boolean = false

    private var launchCurtainView: View? = null

    @Volatile
    private var firstFramePresented: Boolean = false

    private val dismissCurtainFallback = Runnable { dismissLaunchCurtain() }

    private fun resolveLaunchSurfaceColor(): Int {
        val resId = if (isSystemDarkMode()) {
            android.R.color.system_surface_dark
        } else {
            android.R.color.system_surface_light
        }
        return ContextCompat.getColor(this, resId)
    }

    override fun onCreateSurfaceView() {
        super.onCreateSurfaceView()
        installLaunchCurtain()
    }

    override fun onSetUpWindow() {
        // Keep the window translucent from frame 0 so SurfaceView's punch-hole and our
        // opaque launch curtain composite cleanly without a mid-startup RGB_565 reallocation.
        window.setFormat(PixelFormat.TRANSLUCENT)
        @Suppress("DEPRECATION")
        window.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE)
    }

    private fun installLaunchCurtain() {
        val container = findViewById<FrameLayout>(contentViewId) ?: return
        val bgColor = resolveLaunchSurfaceColor()
        window.setBackgroundDrawable(ColorDrawable(bgColor))
        val curtain = View(this).apply {
            setBackgroundColor(bgColor)
            isClickable = false
            isFocusable = false
            layoutParams = FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.MATCH_PARENT
            )
        }
        container.addView(curtain)
        launchCurtainView = curtain
        curtain.postDelayed(dismissCurtainFallback, 2500L)
    }

    fun onFirstFramePresented() {
        if (firstFramePresented) return
        firstFramePresented = true
        runOnUiThread {
            val curtain = launchCurtainView ?: return@runOnUiThread
            // Wait one vsync so SurfaceFlinger latches the swapped GL splash buffer before revealing it.
            curtain.postOnAnimation { dismissLaunchCurtain() }
        }
    }

    private fun dismissLaunchCurtain() {
        val curtain = launchCurtainView ?: return
        launchCurtainView = null
        curtain.removeCallbacks(dismissCurtainFallback)
        curtain.animate()
            .alpha(0f)
            .setDuration(120L)
            .withEndAction {
                (curtain.parent as? ViewGroup)?.removeView(curtain)
            }
            .start()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        WindowCompat.setDecorFitsSystemWindows(window, false)
        @Suppress("DEPRECATION")
        window.statusBarColor = Color.TRANSPARENT
        @Suppress("DEPRECATION")
        window.navigationBarColor = Color.TRANSPARENT
        val lightSystemBars = !isSystemDarkMode()
        WindowCompat.getInsetsController(window, window.decorView).apply {
            isAppearanceLightStatusBars = lightSystemBars
            isAppearanceLightNavigationBars = lightSystemBars
        }
        super.onCreate(savedInstanceState)

        val decor = window.decorView
        decor.setOnApplyWindowInsetsListener { v, insets ->
            dispatchWindowInsets(insets, updateVisibility = true)
            v.onApplyWindowInsets(insets)
        }
        decor.setWindowInsetsAnimationCallback(
            object : WindowInsetsAnimation.Callback(DISPATCH_MODE_CONTINUE_ON_SUBTREE) {
                override fun onProgress(
                    insets: WindowInsets,
                    runningAnimations: MutableList<WindowInsetsAnimation>
                ): WindowInsets {
                    dispatchWindowInsets(insets, updateVisibility = false)
                    return insets
                }

                override fun onEnd(animation: WindowInsetsAnimation) {
                    decor.rootWindowInsets?.let {
                        dispatchWindowInsets(it, updateVisibility = true)
                    }
                }
            }
        )
        decor.requestApplyInsets()

        onBackPressedDispatcher.addCallback(
            this,
            object : OnBackPressedCallback(true) {
                override fun handleOnBackPressed() {
                    runCatching { nativeOnBackPressed() }.onFailure { moveTaskToBack(true) }
                }
            }
        )

        if (savedInstanceState == null) {
            handleLaunchIntent(intent)
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleLaunchIntent(intent)
    }

    private fun handleLaunchIntent(intent: Intent?) {
        if (intent != null && shouldOpenNowPlaying(intent, packageName)) {
            runCatching { nativeOnOpenNowPlaying() }
        }
    }

    override fun onResume() {
        super.onResume()
        runCatching { nativeOnAppLifecycle(true) }
    }

    override fun onStop() {
        super.onStop()
        runCatching { nativeOnAppLifecycle(false) }
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        runCatching { nativeOnThemeChanged() }
    }

    override fun stateChanged(newState: State?, dismissed: Boolean) {
        super.stateChanged(newState, dismissed)
        val raw = newState?.text ?: ""
        val selStart = newState?.selectionStart ?: raw.length
        val selEnd = newState?.selectionEnd ?: raw.length
        // Some OEM keyboards insert '\n' instead of firing onEditorAction on single-line inputs
        val hasNewline = raw.indexOf('\n') >= 0 || raw.indexOf('\r') >= 0
        val clean = if (hasNewline) raw.replace("\r", "").replace("\n", "") else raw
        lastImeText = clean
        runCatching { nativeOnImeTextChanged(clean, selStart.coerceAtMost(clean.length), selEnd.coerceAtMost(clean.length), dismissed) }
        if (hasNewline) {
            runCatching { nativeOnImeAction(EditorInfo.IME_ACTION_SEARCH) }
        }
    }

    override fun onEditorAction(action: Int) {
        super.onEditorAction(action)
        runCatching { nativeOnImeAction(action) }
    }

    private fun dispatchWindowInsets(insets: WindowInsets, updateVisibility: Boolean) {
        val sys = insets.getInsets(
            WindowInsets.Type.systemBars()
                or WindowInsets.Type.displayCutout()
        )
        val ime = insets.getInsets(WindowInsets.Type.ime())
        val nextTop = sys.top
        val nextBottom = maxOf(sys.bottom, ime.bottom)
        val nextLeft = sys.left
        val nextRight = sys.right
        val nextImeBottom = ime.bottom
        val changed = nextTop != insetTopPx ||
            nextBottom != insetBottomPx ||
            nextLeft != insetLeftPx ||
            nextRight != insetRightPx ||
            nextImeBottom != imeBottomPx
        insetTopPx = nextTop
        insetBottomPx = nextBottom
        insetLeftPx = nextLeft
        insetRightPx = nextRight
        imeBottomPx = nextImeBottom
        if (changed) {
            runCatching {
                nativeOnInsetsChanged(
                    insetTopPx,
                    insetBottomPx,
                    insetLeftPx,
                    insetRightPx,
                    imeBottomPx
                )
            }
        }
        if (updateVisibility) {
            val imeVis = insets.isVisible(WindowInsets.Type.ime())
            if (imeVis != lastImeVisible) {
                lastImeVisible = imeVis
                runCatching { nativeOnImeVisibilityChanged(imeVis) }
            }
        }
    }

    override fun onSoftwareKeyboardVisibilityChanged(visible: Boolean) {
        super.onSoftwareKeyboardVisibilityChanged(visible)
        runOnUiThread {
            window.decorView.rootWindowInsets?.let {
                dispatchWindowInsets(it, updateVisibility = false)
            }
            window.decorView.requestApplyInsets()
        }
        if (visible != lastImeVisible) {
            lastImeVisible = visible
            runCatching { nativeOnImeVisibilityChanged(visible) }
        }
    }

    fun prepareIme(text: String, isSearch: Boolean) {
        runOnUiThread {
            runCatching {
                val action = if (isSearch) EditorInfo.IME_ACTION_SEARCH else EditorInfo.IME_ACTION_DONE
                val options =
                    EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_FLAG_NO_FULLSCREEN or action
                setImeEditorInfoFields(
                    InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_NORMAL,
                    action,
                    options
                )
                lastImeText = text
                val len = text.length
                setTextInputState(State(text, len, len, -1, -1))
                mSurfaceView?.let { sv ->
                    sv.isFocusable = true
                    sv.isFocusableInTouchMode = true
                    sv.requestFocus()
                }
            }
        }
    }

    fun syncImeText(text: String) {
        if (text == lastImeText) return
        runOnUiThread {
            runCatching {
                lastImeText = text
                val len = text.length
                setTextInputState(State(text, len, len, -1, -1))
            }
        }
    }

    override fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray
    ) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        runCatching { nativeOnPermissionResult() }
    }

    // ===== JNI-invoked helpers =====

    fun getFilesDirPath(): String = filesDir?.absolutePath.orEmpty()

    fun getCacheDirPath(): String = cacheDir?.absolutePath.orEmpty()

    fun getSystemLocaleTag(): String {
        val locale = resources.configuration.locales.get(0)
        return locale?.toLanguageTag() ?: "zh-CN"
    }

    fun isSystemDarkMode(): Boolean {
        val uiMode = resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK
        return uiMode == Configuration.UI_MODE_NIGHT_YES
    }

    /**
     * Reads all official Android 14+ Material Design 3 Dynamic Color (Monet / wallpaper) tokens
     * directly from `android.R.color.system_*` for both light and dark modes.
     */
    fun getSystemDynamicColorsJson(): String {
        return runCatching {
            fun rgb(resId: Int): Int = ContextCompat.getColor(this, resId) and 0x00FFFFFF
            fun packScheme(dark: Boolean): JSONObject = JSONObject().apply {
                if (dark) {
                    put("surface", rgb(android.R.color.system_surface_dark))
                    put("surfaceContainerLowest", rgb(android.R.color.system_surface_container_lowest_dark))
                    put("surfaceContainerLow", rgb(android.R.color.system_surface_container_low_dark))
                    put("surfaceContainer", rgb(android.R.color.system_surface_container_dark))
                    put("surfaceContainerHigh", rgb(android.R.color.system_surface_container_high_dark))
                    put("surfaceContainerHighest", rgb(android.R.color.system_surface_container_highest_dark))
                    put("onSurface", rgb(android.R.color.system_on_surface_dark))
                    put("onSurfaceVariant", rgb(android.R.color.system_on_surface_variant_dark))
                    put("outline", rgb(android.R.color.system_outline_dark))
                    put("outlineVariant", rgb(android.R.color.system_outline_variant_dark))
                    put("primary", rgb(android.R.color.system_primary_dark))
                    put("onPrimary", rgb(android.R.color.system_on_primary_dark))
                    put("primaryContainer", rgb(android.R.color.system_primary_container_dark))
                    put("onPrimaryContainer", rgb(android.R.color.system_on_primary_container_dark))
                    put("secondary", rgb(android.R.color.system_secondary_dark))
                    put("onSecondary", rgb(android.R.color.system_on_secondary_dark))
                    put("secondaryContainer", rgb(android.R.color.system_secondary_container_dark))
                    put("onSecondaryContainer", rgb(android.R.color.system_on_secondary_container_dark))
                    put("tertiary", rgb(android.R.color.system_tertiary_dark))
                    put("onTertiary", rgb(android.R.color.system_on_tertiary_dark))
                    put("tertiaryContainer", rgb(android.R.color.system_tertiary_container_dark))
                    put("onTertiaryContainer", rgb(android.R.color.system_on_tertiary_container_dark))
                    put("error", rgb(android.R.color.system_error_dark))
                    put("errorContainer", rgb(android.R.color.system_error_container_dark))
                    put("onErrorContainer", rgb(android.R.color.system_on_error_container_dark))
                    put("inverseSurface", rgb(android.R.color.system_neutral1_100))
                    put("inverseOnSurface", rgb(android.R.color.system_neutral1_800))
                } else {
                    put("surface", rgb(android.R.color.system_surface_light))
                    put("surfaceContainerLowest", rgb(android.R.color.system_surface_container_lowest_light))
                    put("surfaceContainerLow", rgb(android.R.color.system_surface_container_low_light))
                    put("surfaceContainer", rgb(android.R.color.system_surface_container_light))
                    put("surfaceContainerHigh", rgb(android.R.color.system_surface_container_high_light))
                    put("surfaceContainerHighest", rgb(android.R.color.system_surface_container_highest_light))
                    put("onSurface", rgb(android.R.color.system_on_surface_light))
                    put("onSurfaceVariant", rgb(android.R.color.system_on_surface_variant_light))
                    put("outline", rgb(android.R.color.system_outline_light))
                    put("outlineVariant", rgb(android.R.color.system_outline_variant_light))
                    put("primary", rgb(android.R.color.system_primary_light))
                    put("onPrimary", rgb(android.R.color.system_on_primary_light))
                    put("primaryContainer", rgb(android.R.color.system_primary_container_light))
                    put("onPrimaryContainer", rgb(android.R.color.system_on_primary_container_light))
                    put("secondary", rgb(android.R.color.system_secondary_light))
                    put("onSecondary", rgb(android.R.color.system_on_secondary_light))
                    put("secondaryContainer", rgb(android.R.color.system_secondary_container_light))
                    put("onSecondaryContainer", rgb(android.R.color.system_on_secondary_container_light))
                    put("tertiary", rgb(android.R.color.system_tertiary_light))
                    put("onTertiary", rgb(android.R.color.system_on_tertiary_light))
                    put("tertiaryContainer", rgb(android.R.color.system_tertiary_container_light))
                    put("onTertiaryContainer", rgb(android.R.color.system_on_tertiary_container_light))
                    put("error", rgb(android.R.color.system_error_light))
                    put("errorContainer", rgb(android.R.color.system_error_container_light))
                    put("onErrorContainer", rgb(android.R.color.system_on_error_container_light))
                    put("inverseSurface", rgb(android.R.color.system_neutral1_800))
                    put("inverseOnSurface", rgb(android.R.color.system_neutral1_50))
                }
            }
            JSONObject().apply {
                put("light", packScheme(false))
                put("dark", packScheme(true))
            }.toString()
        }.getOrDefault("")
    }

    fun getSafeInsetsPx(): String = "$insetTopPx,$insetBottomPx,$insetLeftPx,$insetRightPx,$imeBottomPx"

    fun setLightStatusBar(lightBg: Boolean) {
        runOnUiThread {
            val controller = WindowCompat.getInsetsController(window, window.decorView)
            controller.isAppearanceLightStatusBars = lightBg
            controller.isAppearanceLightNavigationBars = lightBg
        }
    }

    fun hasPermissionKind(kind: Int): Boolean {
        val perm = permissionForKind(kind) ?: return true
        return ContextCompat.checkSelfPermission(this, perm) == PackageManager.PERMISSION_GRANTED
    }

    fun requestPermissionKind(kind: Int) {
        val perm = permissionForKind(kind) ?: return
        runOnUiThread {
            ActivityCompat.requestPermissions(this, arrayOf(perm), REQ_CODE_BASE + kind)
        }
    }

    fun openAppSettings() {
        runOnUiThread {
            runCatching {
                val intent = Intent(
                    Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                    Uri.fromParts("package", packageName, null)
                ).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                startActivity(intent)
            }
        }
    }

    private fun permissionForKind(kind: Int): String? = when (kind) {
        1 -> Manifest.permission.READ_MEDIA_AUDIO
        2 -> Manifest.permission.BLUETOOTH_CONNECT
        3 -> Manifest.permission.POST_NOTIFICATIONS
        else -> null
    }

    fun scanLocalAudioJson(): String {
        val array = JSONArray()
        if (!hasPermissionKind(1)) return array.toString()

        val projection = arrayOf(
            MediaStore.Audio.Media._ID,
            MediaStore.Audio.Media.TITLE,
            MediaStore.Audio.Media.ARTIST,
            MediaStore.Audio.Media.ALBUM,
            MediaStore.Audio.Media.ALBUM_ID,
            MediaStore.Audio.Media.DURATION,
            MediaStore.Audio.Media.DATA,
            MediaStore.Audio.Media.RELATIVE_PATH,
            MediaStore.Audio.Media.DATE_ADDED
        )
        val selection = "${MediaStore.Audio.Media.IS_MUSIC} != 0 AND ${MediaStore.Audio.Media.DURATION} >= 3000"
        val sortOrder = "${MediaStore.Audio.Media.DATE_ADDED} DESC"

        runCatching {
            contentResolver.query(
                MediaStore.Audio.Media.EXTERNAL_CONTENT_URI,
                projection,
                selection,
                null,
                sortOrder
            )?.use { cursor ->
                val idCol = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media._ID)
                val titleCol = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.TITLE)
                val artistCol = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.ARTIST)
                val albumCol = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.ALBUM)
                val albumIdCol = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.ALBUM_ID)
                val durCol = cursor.getColumnIndexOrThrow(MediaStore.Audio.Media.DURATION)
                val dataCol = cursor.getColumnIndex(MediaStore.Audio.Media.DATA)
                val relCol = cursor.getColumnIndex(MediaStore.Audio.Media.RELATIVE_PATH)
                val addedCol = cursor.getColumnIndex(MediaStore.Audio.Media.DATE_ADDED)

                while (cursor.moveToNext()) {
                    val id = cursor.getLong(idCol)
                    val title = cursor.getString(titleCol)?.takeIf { it.isNotBlank() } ?: "Unknown"
                    val artist = cursor.getString(artistCol)?.takeIf { it.isNotBlank() } ?: "<unknown>"
                    val album = cursor.getString(albumCol)?.takeIf { it.isNotBlank() } ?: "<unknown>"
                    val albumId = cursor.getLong(albumIdCol)
                    val durationMs = cursor.getLong(durCol)
                    val filePath = if (dataCol >= 0) cursor.getString(dataCol) else null
                    val relPath = if (relCol >= 0) cursor.getString(relCol) else null
                    val dateAdded = if (addedCol >= 0) cursor.getLong(addedCol) else 0L

                    var folderPath = ""
                    var folderName = "Music"
                    if (!filePath.isNullOrEmpty()) {
                        val parent = File(filePath).parentFile
                        if (parent != null) {
                            folderPath = parent.absolutePath
                            folderName = parent.name
                        }
                    } else if (!relPath.isNullOrEmpty()) {
                        val trimmed = relPath.trimEnd('/')
                        folderPath = trimmed
                        folderName = trimmed.substringAfterLast('/')
                    }

                    val contentUri = ContentUris.withAppendedId(MediaStore.Audio.Media.EXTERNAL_CONTENT_URI, id)
                    val albumArtUri = if (albumId > 0) "content://media/external/audio/albumart/$albumId" else null

                    val obj = JSONObject().apply {
                        put("id", "local_$id")
                        put("title", title)
                        put("artist", artist)
                        put("album", album)
                        put("durationMs", durationMs)
                        put("uri", contentUri.toString())
                        if (!filePath.isNullOrEmpty()) put("filePath", filePath)
                        put("folderName", folderName.ifEmpty { "Music" })
                        put("folderPath", folderPath)
                        put("dateAddedSec", dateAdded)
                        if (albumArtUri != null) put("albumArtUri", albumArtUri)
                        put("source", "LOCAL")
                    }
                    array.put(obj)
                }
            }
        }
        return array.toString()
    }

    fun openContentFd(uriString: String): Int {
        return runCatching {
            contentResolver.openFileDescriptor(Uri.parse(uriString), "r")?.detachFd() ?: -1
        }.getOrDefault(-1)
    }

    fun readEmbeddedArtwork(uriString: String?): ByteArray? {
        if (uriString.isNullOrEmpty()) return null
        val uri = Uri.parse(uriString)
        if (uriString.startsWith("content://media/external/audio/albumart/")) {
            val bytes = runCatching {
                contentResolver.openInputStream(uri)?.use { it.readBytes() }
            }.getOrNull()
            if (bytes != null && bytes.isNotEmpty()) return bytes
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q && uriString.startsWith("content://")) {
            val thumb = runCatching {
                val bmp = contentResolver.loadThumbnail(uri, Size(512, 512), null)
                val out = ByteArrayOutputStream()
                bmp.compress(android.graphics.Bitmap.CompressFormat.JPEG, 88, out)
                bmp.recycle()
                out.toByteArray()
            }.getOrNull()
            if (thumb != null && thumb.isNotEmpty()) return thumb
        }
        val mmr = MediaMetadataRetriever()
        return try {
            if (uriString.startsWith("content://")) {
                mmr.setDataSource(this, uri)
            } else {
                mmr.setDataSource(uriString)
            }
            mmr.embeddedPicture?.takeIf { it.isNotEmpty() }
        } catch (_: Exception) {
            null
        } finally {
            runCatching { mmr.release() }
        }
    }

    fun saveQrToGallery(pngBytes: ByteArray?, prefix: String): String {
        if (pngBytes == null || pngBytes.isEmpty()) return ""
        return runCatching {
            val values = ContentValues().apply {
                put(MediaStore.Images.Media.DISPLAY_NAME, "${prefix}_${System.currentTimeMillis()}.png")
                put(MediaStore.Images.Media.MIME_TYPE, "image/png")
                put(MediaStore.Images.Media.RELATIVE_PATH, "${Environment.DIRECTORY_PICTURES}/Busic")
                put(MediaStore.Images.Media.IS_PENDING, 1)
            }
            val uri = contentResolver.insert(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, values)
                ?: return ""
            contentResolver.openOutputStream(uri)?.use { os ->
                os.write(pngBytes)
                os.flush()
            } ?: return ""
            val done = ContentValues().apply { put(MediaStore.Images.Media.IS_PENDING, 0) }
            contentResolver.update(uri, done, null, null)
            uri.toString()
        }.getOrDefault("")
    }

    fun deleteSavedQr(uriString: String?) {
        if (uriString.isNullOrEmpty()) return
        runCatching { contentResolver.delete(Uri.parse(uriString), null, null) }
    }

    fun launchPackage(packageName: String): Boolean {
        return runCatching {
            val intent = packageManager.getLaunchIntentForPackage(packageName) ?: return false
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            startActivity(intent)
            true
        }.getOrDefault(false)
    }

    fun openUrl(url: String): Boolean {
        return runCatching {
            val intent = Intent(Intent.ACTION_VIEW, Uri.parse(url))
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            startActivity(intent)
            true
        }.getOrDefault(false)
    }

    fun copyToClipboard(text: String) {
        runOnUiThread {
            runCatching {
                val cm = getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
                cm?.setPrimaryClip(ClipData.newPlainText("Busic", text))
            }
        }
    }

    fun getClipboardText(): String {
        return runCatching {
            val cm = getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
            val clip = if (cm?.hasPrimaryClip() == true) cm.primaryClip else null
            if (clip != null && clip.itemCount > 0) {
                clip.getItemAt(0).coerceToText(this)?.toString().orEmpty()
            } else {
                ""
            }
        }.getOrDefault("")
    }

    fun syncMediaNotification(
        trackId: String,
        title: String,
        artist: String,
        album: String,
        artworkPath: String,
        artworkUri: String,
        trackUri: String,
        isPlaying: Boolean,
        isBuffering: Boolean,
        positionMs: Long,
        durationMs: Long,
        pauseOnNoisy: Boolean,
        handleAudioFocus: Boolean,
        seq: Long,
        allowStartService: Boolean
    ) {
        val payload = BusicMediaService.SyncPayload(
            trackId = trackId,
            title = title,
            artist = artist,
            album = album,
            artworkPath = artworkPath,
            artworkUri = artworkUri,
            trackUri = trackUri,
            isPlaying = isPlaying,
            isBuffering = isBuffering,
            positionMs = positionMs,
            durationMs = durationMs,
            pauseOnNoisy = pauseOnNoisy,
            handleAudioFocus = handleAudioFocus,
            seq = seq
        )
        if (BusicMediaService.syncIfRunning(payload) || !allowStartService) {
            return
        }
        runCatching {
            val intent = Intent(this, BusicMediaService::class.java).apply {
                action = BusicMediaService.ACTION_SYNC
                payload.writeTo(this)
            }
            if (isPlaying) {
                ContextCompat.startForegroundService(this, intent)
            } else {
                startService(intent)
            }
        }.onFailure { err ->
            Log.w(TAG, "Failed to start BusicMediaService for sync (isPlaying=$isPlaying)", err)
        }
    }

    fun stopMediaNotification() {
        runCatching { stopService(Intent(this, BusicMediaService::class.java)) }
    }

    fun moveTaskToBackNative() {
        runOnUiThread { moveTaskToBack(true) }
    }

    companion object {
        private const val TAG = "BusicActivity"
        internal const val ACTION_OPEN_NOW_PLAYING = "cn.bin.busic.action.OPEN_NOW_PLAYING"
        const val EXTRA_OPEN_NOW_PLAYING = "cn.bin.busic.EXTRA_OPEN_NOW_PLAYING"
        private const val REQ_CODE_BASE = 4100

        internal fun shouldOpenNowPlaying(intent: Intent, expectedPackage: String): Boolean {
            if ((intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) != 0) {
                return false
            }
            return intent.action == ACTION_OPEN_NOW_PLAYING ||
                intent.getBooleanExtra(EXTRA_OPEN_NOW_PLAYING, false) ||
                isQuickSettingsLaunch(intent, expectedPackage)
        }

        internal fun isQuickSettingsLaunch(intent: Intent, expectedPackage: String): Boolean {
            // HyperOS opens the package directly from Control Center with NEW_TASK and CLEAR_TOP
            // (and without RESET_TASK_IF_NEEDED, unlike normal home-screen launcher icons).
            val quickSettingsFlags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP
            val taskFlags =
                intent.flags and (quickSettingsFlags or Intent.FLAG_ACTIVITY_RESET_TASK_IF_NEEDED)
            return intent.action == Intent.ACTION_MAIN &&
                intent.hasCategory(Intent.CATEGORY_LAUNCHER) &&
                intent.`package` == expectedPackage &&
                taskFlags == quickSettingsFlags
        }

        init {
            System.loadLibrary("busic")
        }

        @JvmStatic
        private external fun nativeOnPermissionResult()

        @JvmStatic
        private external fun nativeOnOpenNowPlaying()

        @JvmStatic
        private external fun nativeOnInsetsChanged(
            top: Int,
            bottom: Int,
            left: Int,
            right: Int,
            imeBottom: Int
        )

        @JvmStatic
        private external fun nativeOnAppLifecycle(resumed: Boolean)

        @JvmStatic
        private external fun nativeOnBackPressed()

        @JvmStatic
        private external fun nativeOnThemeChanged()

        @JvmStatic
        private external fun nativeOnImeTextChanged(
            text: String,
            selStart: Int,
            selEnd: Int,
            dismissed: Boolean
        )

        @JvmStatic
        private external fun nativeOnImeAction(action: Int)

        @JvmStatic
        private external fun nativeOnImeVisibilityChanged(visible: Boolean)
    }
}
