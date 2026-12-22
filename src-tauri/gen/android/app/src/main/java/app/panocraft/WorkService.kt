package app.panocraft

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import android.util.Log

/**
 * Tells Android (and the user, by a notification) that a panorama is being
 * made, so that it goes on with the screen off or another application in front.
 */
class WorkService : Service() {
  private var awake: PowerManager.WakeLock? = null

  override fun onBind(intent: Intent?): IBinder? = null

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    val note = notification(this, last)
    if (Build.VERSION.SDK_INT >= 35) startForeground(ID, note, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROCESSING)
    else startForeground(ID, note, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
    if (awake == null) {
      awake = getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "PanoCraft:panorama").apply { acquire(3 * 3600 * 1000L) }
    }
    running = this
    // ended before it had begun
    if (last == null) stopSelf()
    return START_NOT_STICKY
  }

  /** Android gives such services a daily time limit: the job goes on while the application is open. */
  override fun onTimeout(startId: Int, fgsType: Int) = stopSelf()

  override fun onDestroy() {
    running = null
    awake?.let { if (it.isHeld) it.release() }
    super.onDestroy()
  }

  private data class State(val title: String, val text: String, val progress: Int)

  companion object {
    private const val ID = 1
    private const val CHANNEL = "work"
    private var running: WorkService? = null
    private var last: State? = null

    @Synchronized
    fun tell(context: Context, title: String, text: String, progress: Int) {
      last = State(title, text, progress)
      if (running != null) {
        context.getSystemService(NotificationManager::class.java).notify(ID, notification(context, last))
        return
      }
      try {
        context.startForegroundService(Intent(context, WorkService::class.java))
      } catch (e: Exception) {
        // not allowed from the background: the job goes on without it
        Log.w("PanoCraft", "service", e)
      }
    }

    @Synchronized
    fun stop(context: Context) {
      last = null
      running?.stopSelf()
    }

    private fun notification(context: Context, s: State?): Notification {
      val manager = context.getSystemService(NotificationManager::class.java)
      if (manager.getNotificationChannel(CHANNEL) == null) {
        manager.createNotificationChannel(NotificationChannel(CHANNEL, "Panorama en cours", NotificationManager.IMPORTANCE_LOW))
      }
      val open = PendingIntent.getActivity(context, 0, Intent(context, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
      val note = Notification.Builder(context, CHANNEL)
        .setSmallIcon(R.drawable.ic_work)
        .setContentTitle(s?.title ?: "PanoCraft")
        .setContentText(s?.text ?: "")
        .setProgress(100, s?.progress ?: 0, false)
        .setContentIntent(open)
        .setOngoing(true)
        .setOnlyAlertOnce(true)
      // (Android would otherwise wait ten seconds before showing it)
      if (Build.VERSION.SDK_INT >= 31) note.setForegroundServiceBehavior(Notification.FOREGROUND_SERVICE_IMMEDIATE)
      return note.build()
    }
  }
}
