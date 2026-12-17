package cn.bin.busic

import android.app.ActivityOptions
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.ServiceInfo
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.media.MediaMetadata
import android.media.MediaMetadataRetriever
import android.media.session.MediaSession
import android.media.session.PlaybackState
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.SystemClock
import java.io.ByteArrayOutputStream
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

/**
 * Lightweight Android foreground Service wrapping the platform MediaSession,
 * MediaStyle notification, AudioFocus, and ACTION_AUDIO_BECOMING_NOISY events,
 * forwarding all user/system media controls directly to the pure-Rust audio engine.
 */
class BusicMediaService : Service() {

    private var mediaSession: MediaSession? = null
    private var audioManager: AudioManager? = null
    private var focusRequest: AudioFocusRequest? = null
    private var noisyRegistered: Boolean = false
    private var pauseOnNoisy: Boolean = true
    private var handleAudioFocus: Boolean = true
    private var foregroundStarted: Boolean = false
    private val mainHandler = Handler(Looper.getMainLooper())
    private val artworkExecutor: ExecutorService = Executors.newSingleThreadExecutor()

    private var latestTitle: String = "Busic"
    private var latestArtist: String = ""
    private var latestAlbum: String = ""
    private var latestIsPlaying: Boolean = false
    private var latestPositionMs: Long = 0L
    private var latestDurationMs: Long = 0L
    private var latestSyncElapsedMs: Long = 0L

    private var latestTrackArtId: String = ""
    private var latestArtworkPath: String = ""
    private var latestArtworkBitmap: Bitmap? = null
    private var artworkGeneration: Long = 0L

    private val noisyReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context?, intent: Intent?) {
            if (intent?.action == AudioManager.ACTION_AUDIO_BECOMING_NOISY && pauseOnNoisy) {
                runCatching { nativeOnAudioNoisy() }
            }
        }
    }

    private val focusListener = AudioManager.OnAudioFocusChangeListener { focusChange ->
        if (!handleAudioFocus) return@OnAudioFocusChangeListener
        if (focusChange == AudioManager.AUDIOFOCUS_LOSS ||
            focusChange == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT
        ) {
            runCatching { nativeOnAudioFocusLoss() }
        }
    }

    override fun onCreate() {
        super.onCreate()
        ensureChannel()
        audioManager = getSystemService(Context.AUDIO_SERVICE) as? AudioManager
        mediaSession = MediaSession(this, "BusicMediaSession").apply {
            setCallback(object : MediaSession.Callback() {
                override fun onPlay() = dispatchNativeAction(NATIVE_PLAY)
                override fun onPause() = dispatchNativeAction(NATIVE_PAUSE)
                override fun onSkipToNext() = dispatchNativeAction(NATIVE_NEXT)
                override fun onSkipToPrevious() = dispatchNativeAction(NATIVE_PREV)
                override fun onSeekTo(pos: Long) {
                    runCatching { nativeOnMediaSeek(pos) }
                }
            })
            setSessionActivity(createOpenNowPlayingPendingIntent())
            isActive = true
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent == null) return START_NOT_STICKY

        when (intent.action) {
            ACTION_PREV -> dispatchNativeAction(NATIVE_PREV)
            ACTION_TOGGLE -> dispatchNativeAction(NATIVE_TOGGLE)
            ACTION_NEXT -> dispatchNativeAction(NATIVE_NEXT)
            ACTION_SYNC -> {
                val title = intent.getStringExtra("title").orEmpty().ifEmpty { "Busic" }
                val artist = intent.getStringExtra("artist").orEmpty()
                val album = intent.getStringExtra("album").orEmpty()
                val artworkPath = intent.getStringExtra("artworkPath").orEmpty()
                val artworkUri = intent.getStringExtra("artworkUri").orEmpty()
                val trackUri = intent.getStringExtra("trackUri").orEmpty()
                val isPlaying = intent.getBooleanExtra("isPlaying", false)
                val posMs = intent.getLongExtra("positionMs", 0L)
                val durMs = intent.getLongExtra("durationMs", 0L)
                pauseOnNoisy = intent.getBooleanExtra("pauseOnNoisy", true)
                handleAudioFocus = intent.getBooleanExtra("handleAudioFocus", true)

                latestTitle = title
                latestArtist = artist
                latestAlbum = album
                latestIsPlaying = isPlaying
                latestPositionMs = posMs
                latestDurationMs = durMs
                latestSyncElapsedMs = SystemClock.elapsedRealtime()

                val trackArtId = "$artworkUri|$trackUri"
                val trackChanged = trackArtId != latestTrackArtId
                val pathArrived = artworkPath.isNotEmpty() && artworkPath != latestArtworkPath
                if (trackChanged) {
                    latestTrackArtId = trackArtId
                    latestArtworkPath = artworkPath
                    latestArtworkBitmap = null
                    requestArtworkLoadAsync(artworkPath, artworkUri, trackUri)
                } else if (latestArtworkBitmap == null && pathArrived) {
                    latestArtworkPath = artworkPath
                    requestArtworkLoadAsync(artworkPath, artworkUri, trackUri)
                }

                updateAudioFocusAndNoisy(isPlaying)
                updateMediaSession(title, artist, album, isPlaying, posMs, durMs, latestArtworkBitmap)
                val notification = buildNotification(title, artist, isPlaying, latestArtworkBitmap)

                if (isPlaying || !foregroundStarted) {
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                        startForeground(
                            NOTIFICATION_ID,
                            notification,
                            ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK
                        )
                    } else {
                        startForeground(NOTIFICATION_ID, notification)
                    }
                    foregroundStarted = true
                } else {
                    val nm = getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager
                    nm?.notify(NOTIFICATION_ID, notification)
                }
            }
        }
        return START_STICKY
    }

    private fun dispatchNativeAction(action: Int) {
        runCatching { nativeOnMediaAction(action) }
    }

    private fun updateAudioFocusAndNoisy(isPlaying: Boolean) {
        if (isPlaying) {
            if (!noisyRegistered) {
                registerReceiver(noisyReceiver, IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY))
                noisyRegistered = true
            }
            val am = audioManager
            if (handleAudioFocus && am != null && focusRequest == null) {
                val attrs = AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                    .build()
                val req = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
                    .setAudioAttributes(attrs)
                    .setOnAudioFocusChangeListener(focusListener)
                    .build()
                focusRequest = req
                am.requestAudioFocus(req)
            }
        } else if (noisyRegistered) {
            runCatching { unregisterReceiver(noisyReceiver) }
            noisyRegistered = false
        }
    }

    private fun requestArtworkLoadAsync(
        artworkPath: String,
        artworkUri: String,
        trackUri: String
    ) {
        val gen = ++artworkGeneration
        if (artworkPath.isEmpty() && artworkUri.isEmpty() && trackUri.isEmpty()) {
            return
        }
        runCatching {
            artworkExecutor.execute {
                val bmp = loadArtworkBitmap(artworkPath, artworkUri, trackUri)
                if (bmp != null) {
                    mainHandler.post {
                        if (gen != artworkGeneration || mediaSession == null) return@post
                        latestArtworkBitmap = bmp
                        val effectivePosMs = if (latestIsPlaying) {
                            latestPositionMs + (SystemClock.elapsedRealtime() - latestSyncElapsedMs).coerceAtLeast(0L)
                        } else {
                            latestPositionMs
                        }
                        updateMediaSession(
                            latestTitle,
                            latestArtist,
                            latestAlbum,
                            latestIsPlaying,
                            effectivePosMs,
                            latestDurationMs,
                            bmp
                        )
                        val notification = buildNotification(
                            latestTitle,
                            latestArtist,
                            latestIsPlaying,
                            bmp
                        )
                        val nm = getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager
                        nm?.notify(NOTIFICATION_ID, notification)
                    }
                }
            }
        }
    }

    private fun loadArtworkBitmap(
        artworkPath: String,
        artworkUri: String,
        trackUri: String
    ): Bitmap? {
        if (artworkPath.isNotEmpty()) {
            val file = File(artworkPath)
            if (file.isFile && file.length() > 0L) {
                decodeSampledBitmapFromFile(file.absolutePath, MAX_ARTWORK_DIM_PX)?.let { return it }
            }
        }

        if (artworkUri.startsWith("content://")) {
            runCatching {
                contentResolver.openInputStream(Uri.parse(artworkUri))?.use { stream ->
                    readBoundedBytes(stream, MAX_ARTWORK_BYTES)
                }
            }.getOrNull()?.let { bytes ->
                decodeSampledBitmapFromBytes(bytes, MAX_ARTWORK_DIM_PX)?.let { return it }
            }
        } else if (artworkUri.startsWith("http://") || artworkUri.startsWith("https://")) {
            downloadArtworkBytes(artworkUri)?.let { bytes ->
                decodeSampledBitmapFromBytes(bytes, MAX_ARTWORK_DIM_PX)?.let { return it }
            }
        }

        if (trackUri.startsWith("content://")) {
            val retriever = MediaMetadataRetriever()
            val embedded = try {
                retriever.setDataSource(this, Uri.parse(trackUri))
                retriever.embeddedPicture
            } catch (_: Throwable) {
                null
            } finally {
                runCatching { retriever.release() }
            }
            if (embedded != null && embedded.isNotEmpty()) {
                decodeSampledBitmapFromBytes(embedded, MAX_ARTWORK_DIM_PX)?.let { return it }
            }
        }
        return null
    }

    private fun downloadArtworkBytes(urlString: String): ByteArray? {
        return runCatching {
            val conn = (URL(urlString).openConnection() as? HttpURLConnection) ?: return null
            conn.connectTimeout = 8000
            conn.readTimeout = 8000
            conn.instanceFollowRedirects = true
            conn.setRequestProperty("User-Agent", "Mozilla/5.0 (Android 14; Busic)")
            try {
                if (conn.responseCode in 200..299) {
                    conn.inputStream.use { readBoundedBytes(it, MAX_ARTWORK_BYTES) }
                } else {
                    null
                }
            } finally {
                conn.disconnect()
            }
        }.getOrNull()
    }

    private fun readBoundedBytes(stream: java.io.InputStream, maxBytes: Int): ByteArray? {
        val out = ByteArrayOutputStream()
        val buf = ByteArray(8192)
        var total = 0
        while (true) {
            val n = stream.read(buf)
            if (n <= 0) break
            total += n
            if (total > maxBytes) return null
            out.write(buf, 0, n)
        }
        return out.toByteArray().takeIf { it.isNotEmpty() }
    }

    private fun decodeSampledBitmapFromFile(path: String, maxDim: Int): Bitmap? {
        return runCatching {
            val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeFile(path, bounds)
            val sample = computeInSampleSize(bounds.outWidth, bounds.outHeight, maxDim)
            val opts = BitmapFactory.Options().apply {
                inSampleSize = sample
                inPreferredConfig = Bitmap.Config.ARGB_8888
            }
            val raw = BitmapFactory.decodeFile(path, opts) ?: return null
            scaleDownIfNeeded(raw, maxDim)
        }.getOrNull()
    }

    private fun decodeSampledBitmapFromBytes(bytes: ByteArray, maxDim: Int): Bitmap? {
        return runCatching {
            val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
            val sample = computeInSampleSize(bounds.outWidth, bounds.outHeight, maxDim)
            val opts = BitmapFactory.Options().apply {
                inSampleSize = sample
                inPreferredConfig = Bitmap.Config.ARGB_8888
            }
            val raw = BitmapFactory.decodeByteArray(bytes, 0, bytes.size, opts) ?: return null
            scaleDownIfNeeded(raw, maxDim)
        }.getOrNull()
    }

    private fun computeInSampleSize(width: Int, height: Int, maxDim: Int): Int {
        var sample = 1
        val largest = maxOf(width, height)
        if (largest <= 0) return 1
        while (largest / (sample * 2) >= maxDim) {
            sample *= 2
        }
        return sample
    }

    private fun scaleDownIfNeeded(bitmap: Bitmap, maxDim: Int): Bitmap {
        val w = bitmap.width
        val h = bitmap.height
        val largest = maxOf(w, h)
        if (largest <= maxDim || w <= 0 || h <= 0) return bitmap
        val ratio = maxDim.toFloat() / largest.toFloat()
        val dstW = (w * ratio).toInt().coerceAtLeast(1)
        val dstH = (h * ratio).toInt().coerceAtLeast(1)
        return Bitmap.createScaledBitmap(bitmap, dstW, dstH, true)
    }

    private fun updateMediaSession(
        title: String,
        artist: String,
        album: String,
        isPlaying: Boolean,
        positionMs: Long,
        durationMs: Long,
        artwork: Bitmap?
    ) {
        val session = mediaSession ?: return
        val meta = MediaMetadata.Builder()
            .putString(MediaMetadata.METADATA_KEY_TITLE, title)
            .putString(MediaMetadata.METADATA_KEY_ARTIST, artist)
            .putString(MediaMetadata.METADATA_KEY_ALBUM, album)
            .apply {
                if (durationMs > 0) {
                    putLong(MediaMetadata.METADATA_KEY_DURATION, durationMs)
                }
                if (artwork != null) {
                    putBitmap(MediaMetadata.METADATA_KEY_ALBUM_ART, artwork)
                    putBitmap(MediaMetadata.METADATA_KEY_ART, artwork)
                }
            }
            .build()
        session.setMetadata(meta)

        val actions = PlaybackState.ACTION_PLAY or
            PlaybackState.ACTION_PAUSE or
            PlaybackState.ACTION_PLAY_PAUSE or
            PlaybackState.ACTION_SKIP_TO_NEXT or
            PlaybackState.ACTION_SKIP_TO_PREVIOUS or
            PlaybackState.ACTION_SEEK_TO
        val state = if (isPlaying) PlaybackState.STATE_PLAYING else PlaybackState.STATE_PAUSED
        val playbackState = PlaybackState.Builder()
            .setActions(actions)
            .setState(state, positionMs, if (isPlaying) 1.0f else 0.0f)
            .build()
        session.setPlaybackState(playbackState)
    }

    private fun createOpenNowPlayingPendingIntent(): PendingIntent {
        val intent = Intent(this, BusicActivity::class.java)
            .setAction(BusicActivity.ACTION_OPEN_NOW_PLAYING)
            .putExtra(BusicActivity.EXTRA_OPEN_NOW_PLAYING, true)
            .addFlags(
                Intent.FLAG_ACTIVITY_NEW_TASK or
                    Intent.FLAG_ACTIVITY_CLEAR_TOP or
                    Intent.FLAG_ACTIVITY_SINGLE_TOP
            )
        // Some Quick Settings players (including HyperOS) send the session/content PendingIntent
        // without granting background activity launch privileges on Android 15+.
        @Suppress("DEPRECATION")
        val launchOptions = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.VANILLA_ICE_CREAM) {
            ActivityOptions.makeBasic()
                .setPendingIntentCreatorBackgroundActivityStartMode(
                    ActivityOptions.MODE_BACKGROUND_ACTIVITY_START_ALLOWED
                )
                .toBundle()
        } else {
            null
        }
        return PendingIntent.getActivity(
            this,
            0,
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            launchOptions
        )
    }

    private fun buildNotification(
        title: String,
        artist: String,
        isPlaying: Boolean,
        artwork: Bitmap?
    ): Notification {
        val openPi = createOpenNowPlayingPendingIntent()

        val prevAction = Notification.Action.Builder(
            android.R.drawable.ic_media_previous,
            "Previous",
            serviceActionPendingIntent(ACTION_PREV, 1)
        ).build()
        val toggleAction = Notification.Action.Builder(
            if (isPlaying) android.R.drawable.ic_media_pause else android.R.drawable.ic_media_play,
            if (isPlaying) "Pause" else "Play",
            serviceActionPendingIntent(ACTION_TOGGLE, 2)
        ).build()
        val nextAction = Notification.Action.Builder(
            android.R.drawable.ic_media_next,
            "Next",
            serviceActionPendingIntent(ACTION_NEXT, 3)
        ).build()

        val style = Notification.MediaStyle()
            .setShowActionsInCompactView(0, 1, 2)
            .apply { mediaSession?.sessionToken?.let { setMediaSession(it) } }

        return Notification.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.mipmap.ic_launcher)
            .setLargeIcon(artwork)
            .setContentTitle(title)
            .setContentText(artist)
            .setContentIntent(openPi)
            .setOngoing(isPlaying)
            .setVisibility(Notification.VISIBILITY_PUBLIC)
            .addAction(prevAction)
            .addAction(toggleAction)
            .addAction(nextAction)
            .setStyle(style)
            .build()
    }

    private fun serviceActionPendingIntent(action: String, reqCode: Int): PendingIntent {
        val intent = Intent(this, BusicMediaService::class.java).setAction(action)
        return PendingIntent.getService(
            this,
            reqCode,
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )
    }

    private fun ensureChannel() {
        val nm = getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return
        val ch = NotificationChannel(CHANNEL_ID, "Playback", NotificationManager.IMPORTANCE_LOW).apply {
            setShowBadge(false)
            setSound(null, null)
        }
        nm.createNotificationChannel(ch)
    }

    override fun onDestroy() {
        super.onDestroy()
        artworkGeneration++
        artworkExecutor.shutdownNow()
        latestArtworkBitmap = null
        if (noisyRegistered) {
            runCatching { unregisterReceiver(noisyReceiver) }
            noisyRegistered = false
        }
        focusRequest?.let { req ->
            audioManager?.abandonAudioFocusRequest(req)
            focusRequest = null
        }
        mediaSession?.let { session ->
            session.isActive = false
            session.release()
            mediaSession = null
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    companion object {
        const val ACTION_SYNC = "cn.bin.busic.media.SYNC"
        private const val ACTION_PREV = "cn.bin.busic.media.PREV"
        private const val ACTION_TOGGLE = "cn.bin.busic.media.TOGGLE"
        private const val ACTION_NEXT = "cn.bin.busic.media.NEXT"

        private const val CHANNEL_ID = "busic_playback_channel"
        private const val NOTIFICATION_ID = 1001
        private const val MAX_ARTWORK_DIM_PX = 512
        private const val MAX_ARTWORK_BYTES = 4 * 1024 * 1024

        private const val NATIVE_PLAY = 1
        private const val NATIVE_PAUSE = 2
        private const val NATIVE_TOGGLE = 3
        private const val NATIVE_NEXT = 4
        private const val NATIVE_PREV = 5

        @JvmStatic
        private external fun nativeOnMediaAction(action: Int)

        @JvmStatic
        private external fun nativeOnMediaSeek(positionMs: Long)

        @JvmStatic
        private external fun nativeOnAudioNoisy()

        @JvmStatic
        private external fun nativeOnAudioFocusLoss()
    }
}
