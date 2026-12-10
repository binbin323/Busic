package cn.bin.busic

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
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.media.MediaMetadata
import android.media.session.MediaSession
import android.media.session.PlaybackState
import android.os.Build
import android.os.IBinder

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
                val isPlaying = intent.getBooleanExtra("isPlaying", false)
                val posMs = intent.getLongExtra("positionMs", 0L)
                val durMs = intent.getLongExtra("durationMs", 0L)
                pauseOnNoisy = intent.getBooleanExtra("pauseOnNoisy", true)
                handleAudioFocus = intent.getBooleanExtra("handleAudioFocus", true)

                updateAudioFocusAndNoisy(isPlaying)
                updateMediaSession(title, artist, album, isPlaying, posMs, durMs)
                val notification = buildNotification(title, artist, isPlaying)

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

    private fun updateMediaSession(
        title: String,
        artist: String,
        album: String,
        isPlaying: Boolean,
        positionMs: Long,
        durationMs: Long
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

    private fun buildNotification(title: String, artist: String, isPlaying: Boolean): Notification {
        val contentIntent = Intent(this, BusicActivity::class.java).apply {
            putExtra(BusicActivity.EXTRA_OPEN_NOW_PLAYING, true)
            addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
        }
        val openPi = PendingIntent.getActivity(
            this,
            0,
            contentIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )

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
