package com.shiroaqua.shiroreader

import android.Manifest
import android.annotation.SuppressLint
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageManager
import android.graphics.Color
import android.graphics.drawable.ColorDrawable
import android.graphics.drawable.Drawable
import android.hardware.*
import android.location.*
import android.net.Uri
import android.os.BatteryManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.provider.Settings
import android.view.ActionMode
import android.view.Menu
import android.view.MenuInflater
import android.view.Surface
import android.view.View
import android.view.Window
import android.view.WindowManager
import android.webkit.JavascriptInterface
import android.webkit.WebView
import android.widget.PopupMenu
import androidx.activity.SystemBarStyle
import androidx.activity.enableEdgeToEdge
import androidx.core.content.ContextCompat
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import java.io.ByteArrayOutputStream
import java.net.URI
import java.net.URISyntaxException
import java.nio.ByteBuffer
import java.nio.charset.CharacterCodingException
import java.nio.charset.CodingErrorAction
import java.util.Locale
import java.util.TimeZone
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.math.atan2
import kotlin.math.sqrt
import org.json.JSONArray
import org.json.JSONObject

class MainActivity : TauriActivity() {
  companion object {
    private const val MAX_EXTERNAL_URL_LEN = 4096

    internal fun isBidiControl(ch: Char): Boolean {
      return ch == '\u061C' ||
        ch == '\u200E' ||
        ch == '\u200F' ||
        (ch in '\u202A'..'\u202E') ||
        (ch in '\u2066'..'\u2069')
    }

    private fun hexDigitValue(ch: Char): Int {
      return when (ch) {
        in '0'..'9' -> ch - '0'
        in 'a'..'f' -> ch - 'a' + 10
        in 'A'..'F' -> ch - 'A' + 10
        else -> -1
      }
    }

    private fun decodePercentStrict(input: String): String? {
      val out = StringBuilder(input.length)
      var i = 0
      while (i < input.length) {
        if (input[i] == '%') {
          val bytes = ByteArrayOutputStream()
          while (i < input.length && input[i] == '%') {
            if (i + 2 >= input.length) {
              return null
            }
            val hi = hexDigitValue(input[i + 1])
            val lo = hexDigitValue(input[i + 2])
            if (hi < 0 || lo < 0) {
              return null
            }
            bytes.write((hi shl 4) or lo)
            i += 3
          }
          val decodedChunk = try {
            Charsets.UTF_8
              .newDecoder()
              .onMalformedInput(CodingErrorAction.REPORT)
              .onUnmappableCharacter(CodingErrorAction.REPORT)
              .decode(ByteBuffer.wrap(bytes.toByteArray()))
              .toString()
          } catch (_: CharacterCodingException) {
            return null
          }
          out.append(decodedChunk)
        } else {
          out.append(input[i])
          i += 1
        }
      }
      val decoded = out.toString()
      if (decoded.any { it == '\u0000' || it.isISOControl() || isBidiControl(it) }) {
        return null
      }
      return decoded
    }

    private fun isValidMailtoAddressList(rawRecipients: String): Boolean {
      val decoded = decodePercentStrict(rawRecipients)?.trim() ?: return false
      if (decoded.isEmpty()) {
        return false
      }
      val addresses = decoded.split(',')
      if (addresses.isEmpty()) {
        return false
      }
      return addresses.all { rawAddr ->
        val addr = rawAddr.trim()
        val at = addr.indexOf('@')
        addr.isNotEmpty() &&
          at > 0 &&
          at == addr.lastIndexOf('@') &&
          at < addr.lastIndex &&
          addr.none {
            it.isWhitespace() ||
              it.isISOControl() ||
              isBidiControl(it) ||
              it == '/' ||
              it == '\\' ||
              it == '"' ||
              it == '<' ||
              it == '>' ||
              it == '`'
          }
      }
    }

    internal fun normalizeExternalUrl(rawUrl: String): String? {
      val trimmed = rawUrl.trim()
      if (trimmed.isEmpty() || trimmed.length > MAX_EXTERNAL_URL_LEN) {
        return null
      }
      if (
        trimmed.any {
          it.isISOControl() ||
            it.isWhitespace() ||
            isBidiControl(it) ||
            it == '"' ||
            it == '<' ||
            it == '>' ||
            it == '`' ||
            it == '\\'
        }
      ) {
        return null
      }
      if (decodePercentStrict(trimmed) == null) {
        return null
      }

      val parsed = try {
        URI(trimmed)
      } catch (_: URISyntaxException) {
        return null
      }
      val scheme = parsed.scheme?.lowercase(Locale.US) ?: return null
      val normalized = scheme + trimmed.substring(scheme.length)

      return when (scheme) {
        "http", "https" -> {
          if (parsed.isOpaque || !normalized.startsWith("$scheme://")) {
            return null
          }
          if (parsed.rawUserInfo != null || parsed.rawAuthority?.contains('@') == true) {
            return null
          }
          val host = parsed.host?.trim()
          if (host.isNullOrEmpty()) {
            return null
          }
          if (parsed.port != -1 && parsed.port !in 1..65535) {
            return null
          }
          normalized
        }
        "mailto" -> {
          if (!parsed.isOpaque) {
            return null
          }
          val rawSsp = parsed.rawSchemeSpecificPart ?: return null
          val rawRecipients = rawSsp.substringBefore('?').trim()
          if (rawRecipients.isEmpty() || !isValidMailtoAddressList(rawRecipients)) {
            return null
          }
          normalized
        }
        else -> null
      }
    }
  }
  @Volatile
  private var suppressSelectionActionMenu: Boolean = false

  @Volatile
  private var immersiveReaderActive: Boolean = false

  @Volatile
  private var lastSafeTopDp: Float = 0f

  @Volatile
  private var lastSafeRightDp: Float = 0f

  @Volatile
  private var lastSafeBottomDp: Float = 0f

  @Volatile
  private var lastSafeLeftDp: Float = 0f

  private var savedAppStatusBarColor: Int? = null
  private var savedAppNavigationBarColor: Int? = null
  private var savedAppDecorBackground: Drawable? = null
  private var wasImmersiveUiApplied: Boolean = false

  private var webViewRef: WebView? = null

  inner class ShiroReaderAndroidBridge {
    @JavascriptInterface
    fun setSuppressSelectionMenu(suppress: Boolean) {
      suppressSelectionActionMenu = suppress
    }

    @JavascriptInterface
    fun getSafeAreaInsetsJson(): String {
      return String.format(
        Locale.US,
        "{\"top\":%.2f,\"right\":%.2f,\"bottom\":%.2f,\"left\":%.2f}",
        lastSafeTopDp,
        lastSafeRightDp,
        lastSafeBottomDp,
        lastSafeLeftDp
      )
    }

    @JavascriptInterface
    fun setReaderSystemUi(
      immersive: Boolean,
      hideSystemBars: Boolean,
      isDarkSurface: Boolean,
      backgroundColorHex: String
    ) {
      runOnUiThread {
        immersiveReaderActive = immersive
        val content = findViewById<View>(android.R.id.content) ?: return@runOnUiThread
        val controller = WindowCompat.getInsetsController(window, content)
        controller.systemBarsBehavior =
          WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        if (immersive) {
          if (!wasImmersiveUiApplied) {
            @Suppress("DEPRECATION")
            savedAppStatusBarColor = window.statusBarColor
            @Suppress("DEPRECATION")
            savedAppNavigationBarColor = window.navigationBarColor
            savedAppDecorBackground = window.decorView.background
            wasImmersiveUiApplied = true
          }
          @Suppress("DEPRECATION")
          window.statusBarColor = Color.TRANSPARENT
          @Suppress("DEPRECATION")
          window.navigationBarColor = Color.TRANSPARENT
          controller.isAppearanceLightStatusBars = !isDarkSurface
          controller.isAppearanceLightNavigationBars = !isDarkSurface
          try {
            window.decorView.background = ColorDrawable(Color.parseColor(backgroundColorHex))
          } catch (_: IllegalArgumentException) {
            // Keep existing background color if input is malformed.
          }
          if (hideSystemBars) {
            controller.hide(WindowInsetsCompat.Type.systemBars())
          } else {
            controller.show(WindowInsetsCompat.Type.systemBars())
          }
          injectCachedSafeAreaCssVars()
        } else {
          if (wasImmersiveUiApplied) {
            @Suppress("DEPRECATION")
            savedAppStatusBarColor?.let { window.statusBarColor = it }
            @Suppress("DEPRECATION")
            savedAppNavigationBarColor?.let { window.navigationBarColor = it }
            window.decorView.background = savedAppDecorBackground
            savedAppStatusBarColor = null
            savedAppNavigationBarColor = null
            savedAppDecorBackground = null
            wasImmersiveUiApplied = false
          }
          controller.isAppearanceLightStatusBars = true
          controller.isAppearanceLightNavigationBars = true
          controller.show(WindowInsetsCompat.Type.systemBars())
        }
        ViewCompat.requestApplyInsets(content)
      }
    }

    @JavascriptInterface
    fun openExternalUrl(rawUrl: String): Boolean {
      val normalized = normalizeExternalUrl(rawUrl) ?: return false
      val uri = Uri.parse(normalized)
      val scheme = uri.scheme ?: return false
      val intent = Intent(Intent.ACTION_VIEW, uri).apply {
        component = null
        selector = null
        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        if (scheme == "http" || scheme == "https") {
          addCategory(Intent.CATEGORY_BROWSABLE)
        }
      }
      if (Looper.myLooper() == Looper.getMainLooper()) {
        return try {
          startActivity(intent)
          true
        } catch (_: Exception) {
          false
        }
      }
      val launched = AtomicBoolean(false)
      val latch = CountDownLatch(1)
      runOnUiThread {
        try {
          startActivity(intent)
          launched.set(true)
        } catch (_: Exception) {
          launched.set(false)
        } finally {
          latch.countDown()
        }
      }
      return try {
        if (latch.await(2, TimeUnit.SECONDS)) launched.get() else false
      } catch (_: InterruptedException) {
        Thread.currentThread().interrupt()
        false
      }
    }

    @JavascriptInterface
    fun moveTaskToBack() {
      runOnUiThread {
        if (!isFinishing && !isDestroyed) {
          this@MainActivity.moveTaskToBack(true)
        }
      }
    }
  }

  private inner class HeadlessFloatingActionMode(
    private val callback: ActionMode.Callback
  ) : ActionMode() {
    private val emptyMenu: Menu = PopupMenu(this@MainActivity, window.decorView).menu
    private var currentTitle: CharSequence? = null
    private var currentSubtitle: CharSequence? = null
    private var currentCustomView: View? = null
    private var isFinished: Boolean = false

    init {
      type = TYPE_FLOATING
    }

    override fun setTitle(title: CharSequence?) {
      currentTitle = title
    }

    override fun setTitle(resId: Int) {
      currentTitle = getString(resId)
    }

    override fun setSubtitle(subtitle: CharSequence?) {
      currentSubtitle = subtitle
    }

    override fun setSubtitle(resId: Int) {
      currentSubtitle = getString(resId)
    }

    override fun setCustomView(view: View?) {
      currentCustomView = view
    }

    override fun invalidate() {
      if (!isFinished) {
        callback.onPrepareActionMode(this, emptyMenu)
        emptyMenu.clear()
      }
    }

    override fun finish() {
      if (!isFinished) {
        isFinished = true
        callback.onDestroyActionMode(this)
      }
    }

    override fun getMenu(): Menu = emptyMenu

    override fun getTitle(): CharSequence? = currentTitle

    override fun getSubtitle(): CharSequence? = currentSubtitle

    override fun getCustomView(): View? = currentCustomView

    override fun getMenuInflater(): MenuInflater = MenuInflater(this@MainActivity)
  }

  private inner class SelectionSuppressWindowCallback(
    private val delegate: Window.Callback
  ) : Window.Callback by delegate {
    override fun onWindowStartingActionMode(callback: ActionMode.Callback?): ActionMode? {
      return delegate.onWindowStartingActionMode(callback)
    }

    override fun onWindowStartingActionMode(
      callback: ActionMode.Callback?,
      type: Int
    ): ActionMode? {
      if (
        suppressSelectionActionMenu &&
        type == ActionMode.TYPE_FLOATING &&
        callback != null
      ) {
        val mode = HeadlessFloatingActionMode(callback)
        if (callback.onCreateActionMode(mode, mode.menu)) {
          mode.menu.clear()
          callback.onPrepareActionMode(mode, mode.menu)
          mode.menu.clear()
          return mode
        }
        return null
      }
      return delegate.onWindowStartingActionMode(callback, type)
    }

    override fun onActionModeStarted(mode: ActionMode?) {
      if (suppressSelectionActionMenu && mode?.type == ActionMode.TYPE_FLOATING) {
        mode.menu?.clear()
      }
      delegate.onActionModeStarted(mode)
    }
  }

  override fun onCreate(savedInstanceState: Bundle?) {
    // The web UI is light-only: keep dark status/navigation bar icons even when
    // the system is in dark mode, otherwise they vanish on the white header.
    enableEdgeToEdge(
      statusBarStyle = SystemBarStyle.light(Color.TRANSPARENT, Color.TRANSPARENT),
      navigationBarStyle = SystemBarStyle.light(Color.TRANSPARENT, Color.TRANSPARENT),
    )
    super.onCreate(savedInstanceState)
    val existingCallback = window.callback
    if (existingCallback != null) {
      window.callback = SelectionSuppressWindowCallback(existingCallback)
    }

    // Keep the web content clear of the status bar, cutout, gesture/navigation
    // bar and the on-screen keyboard instead of relying on WebView safe-area
    // support, so dialogs and inputs are never hidden behind the keyboard.
    val content = findViewById<View>(android.R.id.content)
    ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
      injectSafeAreaCssVars(insets)
      val bars = insets.getInsets(
        WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout()
      )
      val ime = insets.getInsets(WindowInsetsCompat.Type.ime())
      if (immersiveReaderActive) {
        view.setPadding(0, 0, 0, ime.bottom)
      } else {
        view.setPadding(bars.left, bars.top, bars.right, maxOf(bars.bottom, ime.bottom))
      }
      WindowInsetsCompat.CONSUMED
    }
  }

  private fun dispatchSafeAreaCssVars(
    topDp: Float,
    rightDp: Float,
    bottomDp: Float,
    leftDp: Float
  ) {
    val webView = webViewRef ?: return
    val top = String.format(Locale.US, "%.2fpx", topDp)
    val right = String.format(Locale.US, "%.2fpx", rightDp)
    val bottom = String.format(Locale.US, "%.2fpx", bottomDp)
    val left = String.format(Locale.US, "%.2fpx", leftDp)
    val js = """
      (function(){
        var s = document.documentElement && document.documentElement.style;
        if (!s) return;
        s.setProperty('--shiro-safe-top', '$top');
        s.setProperty('--shiro-safe-right', '$right');
        s.setProperty('--shiro-safe-bottom', '$bottom');
        s.setProperty('--shiro-safe-left', '$left');
        window.dispatchEvent(new CustomEvent('shiro:safe-area-change'));
      })();
    """.trimIndent()
    webView.post {
      if (webView === webViewRef) {
        webView.evaluateJavascript(js, null)
      }
    }
  }

  private fun injectCachedSafeAreaCssVars() {
    dispatchSafeAreaCssVars(lastSafeTopDp, lastSafeRightDp, lastSafeBottomDp, lastSafeLeftDp)
  }

  private fun injectSafeAreaCssVars(insets: WindowInsetsCompat) {
    val stable = insets.getInsetsIgnoringVisibility(
      WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout()
    )
    val density = resources.displayMetrics.density.coerceAtLeast(1f)
    lastSafeTopDp = stable.top / density
    lastSafeRightDp = stable.right / density
    lastSafeBottomDp = stable.bottom / density
    lastSafeLeftDp = stable.left / density
    injectCachedSafeAreaCssVars()
  }

  private var telemetryCollector: ActiveReadingTelemetryCollector? = null

  private fun isPermissionGranted(permission: String): Boolean =
    ContextCompat.checkSelfPermission(this, permission) == PackageManager.PERMISSION_GRANTED

  private fun hasAndroidLocationPermission(): Boolean =
    isPermissionGranted(Manifest.permission.ACCESS_FINE_LOCATION) ||
      isPermissionGranted(Manifest.permission.ACCESS_COARSE_LOCATION)

  private fun dispatchAndroidTelemetry(sessionId: String, bookId: String, payload: JSONObject) {
    val webView = webViewRef ?: return
    val wallTimeMs = System.currentTimeMillis()
    val envelope = JSONObject()
      .put("session_id", sessionId)
      .put("book_id", bookId)
      .put("wall_time_ms", wallTimeMs)
      .put("tz_offset_min", TimeZone.getDefault().getOffset(wallTimeMs) / 60_000)
      .put("monotonic_ms", SystemClock.elapsedRealtime())
      .put("payload", payload)
    val escapedJson = JSONObject.quote(envelope.toString()).replace("\u2028", "\\u2028").replace("\u2029", "\\u2029")
    val js = "window.__shiroDispatchAndroidTelemetry && window.__shiroDispatchAndroidTelemetry(JSON.parse($escapedJson));"
    webView.post { if (webView === webViewRef) webView.evaluateJavascript(js, null) }
  }

  inner class TelemetryHostBridge {
    @JavascriptInterface
    fun startReadingTelemetry(sessionId: String, bookId: String, windowMs: Long, locationOptIn: Boolean) {
      if (sessionId.isBlank() || bookId.isBlank()) return
      val safeWindowMs = windowMs.coerceIn(1_000L, 300_000L)
      runOnUiThread {
        (telemetryCollector ?: ActiveReadingTelemetryCollector().also { telemetryCollector = it })
          .start(sessionId, bookId, safeWindowMs, locationOptIn)
      }
    }

    @JavascriptInterface
    fun stopReadingTelemetry() = runOnUiThread { telemetryCollector?.stop() }

    @JavascriptInterface
    fun isLocationPermissionGranted(): Boolean = hasAndroidLocationPermission()
  }

  private inner class ActiveReadingTelemetryCollector : SensorEventListener, LocationListener, Runnable {
    private val mainHandler = Handler(Looper.getMainLooper())
    private var active = false
    private var sessionId = ""
    private var bookId = ""
    private var windowDurationMs = 10_000L
    private var locationOptIn = false
    private var sensorManager: SensorManager? = null
    private var sensorRegistered = false
    private var windowStartMonoMs = 0L
    private var accelCount = 0
    private val accelMean = DoubleArray(3)
    private val accelM2 = DoubleArray(3)
    private var gravityCount = 0
    private val gravitySum = DoubleArray(3)
    private var lightCount = 0
    private var lightSum = 0.0
    private var lastAmbientLux: Double? = null
    private var stepSensorRegistered = false
    private var sawStepInSession = false
    private var windowStepCount = 0
    private var locationManager: LocationManager? = null
    private var locationRegistered = false
    private var sessionStartFixEmitted = false
    private var lastEmittedLocation: Location? = null

    fun start(sessionId: String, bookId: String, windowMs: Long, locationOptIn: Boolean) {
      stop()
      this.sessionId = sessionId; this.bookId = bookId; this.windowDurationMs = windowMs
      this.locationOptIn = locationOptIn; this.active = true; this.windowStartMonoMs = SystemClock.elapsedRealtime()
      startSensorCollection()
      // Dual explicit authorization gate: app opt-in AND Android runtime permission
      if (this.locationOptIn && hasAndroidLocationPermission()) startLocationCollection()
    }

    fun stop() {
      active = false
      mainHandler.removeCallbacks(this)
      if (sensorRegistered) {
        try { sensorManager?.unregisterListener(this) } catch (_: RuntimeException) {}
        sensorRegistered = false
      }
      if (locationRegistered) {
        try { locationManager?.removeUpdates(this) } catch (_: Exception) {}
        locationRegistered = false
      }
      sensorManager = null; locationManager = null
      stepSensorRegistered = false; sawStepInSession = false
      sessionStartFixEmitted = false; lastEmittedLocation = null
      locationOptIn = false; lastAmbientLux = null
      resetWindowAccumulators()
    }

    override fun onSensorChanged(event: SensorEvent) {
      if (!active) return
      val v = event.values ?: return
      when (event.sensor.type) {
        Sensor.TYPE_ACCELEROMETER -> if (v.size >= 3 && v[0].isFinite() && v[1].isFinite() && v[2].isFinite()) {
          accelCount += 1
          for (i in 0..2) {
            val x = v[i].toDouble(); val d = x - accelMean[i]
            accelMean[i] += d / accelCount; accelM2[i] += d * (x - accelMean[i])
          }
        }
        Sensor.TYPE_GRAVITY -> if (v.size >= 3 && v[0].isFinite() && v[1].isFinite() && v[2].isFinite()) {
          for (i in 0..2) gravitySum[i] += v[i].toDouble()
          gravityCount += 1
        }
        Sensor.TYPE_LIGHT -> v.firstOrNull()?.toDouble()?.takeIf { it.isFinite() && it >= 0.0 }?.let {
          lightSum += it; lightCount += 1; lastAmbientLux = it
        }
        Sensor.TYPE_STEP_DETECTOR -> { sawStepInSession = true; windowStepCount += 1 }
      }
    }

    override fun onAccuracyChanged(sensor: Sensor?, accuracy: Int) {}
    override fun onLocationChanged(location: Location) {
      if (active && locationOptIn && hasAndroidLocationPermission()) handleLocationSample(location)
    }
    @Deprecated("Deprecated in Java")
    override fun onStatusChanged(provider: String?, status: Int, extras: Bundle?) {}
    override fun onProviderEnabled(provider: String) {}
    override fun onProviderDisabled(provider: String) {}

    override fun run() {
      if (!active) return
      flushSensorWindow()
      if (active) mainHandler.postDelayed(this, windowDurationMs)
    }

    private fun startSensorCollection() {
      val manager = getSystemService(Context.SENSOR_SERVICE) as? SensorManager ?: return
      sensorManager = manager
      var registeredCount = 0
      for (type in intArrayOf(Sensor.TYPE_ACCELEROMETER, Sensor.TYPE_GRAVITY, Sensor.TYPE_LIGHT, Sensor.TYPE_STEP_DETECTOR)) {
        val sensor = manager.getDefaultSensor(type) ?: continue
        if (try { manager.registerListener(this, sensor, SensorManager.SENSOR_DELAY_NORMAL, mainHandler) } catch (_: SecurityException) { false }) {
          registeredCount += 1
          if (type == Sensor.TYPE_STEP_DETECTOR) stepSensorRegistered = true
        }
      }
      if (registeredCount > 0) {
        sensorRegistered = true
        mainHandler.postDelayed(this, windowDurationMs)
      }
    }

    @SuppressLint("MissingPermission")
    private fun startLocationCollection() {
      val fine = isPermissionGranted(Manifest.permission.ACCESS_FINE_LOCATION)
      val coarse = isPermissionGranted(Manifest.permission.ACCESS_COARSE_LOCATION)
      if (!locationOptIn || (!fine && !coarse)) return
      val manager = getSystemService(Context.LOCATION_SERVICE) as? LocationManager ?: return
      locationManager = manager
      val available = try { manager.allProviders } catch (_: RuntimeException) { emptyList() }
      val providers = buildList {
        if (fine) add(LocationManager.GPS_PROVIDER)
        add(LocationManager.NETWORK_PROVIDER)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) add(LocationManager.FUSED_PROVIDER)
      }.filter { p -> available.contains(p) && try { manager.isProviderEnabled(p) } catch (_: RuntimeException) { false } }
      if (providers.isEmpty()) return
      val nowMs = System.currentTimeMillis()
      providers.mapNotNull { p -> try { manager.getLastKnownLocation(p) } catch (_: Exception) { null } }
        .filter { it.time > 0L && nowMs >= it.time && nowMs - it.time <= 300_000L }
        .maxByOrNull { it.time }?.let(::handleLocationSample)
      providers.forEach { p ->
        try { manager.requestLocationUpdates(p, 60_000L, 100f, this, Looper.getMainLooper()); locationRegistered = true }
        catch (_: Exception) {}
      }
    }

    private fun handleLocationSample(location: Location) {
      if (!location.latitude.isFinite() || !location.longitude.isFinite()) return
      val accuracyM = if (location.hasAccuracy() && location.accuracy.isFinite() && location.accuracy >= 0f) location.accuracy.toDouble() else 0.0
      val trigger = if (!sessionStartFixEmitted) {
        sessionStartFixEmitted = true; lastEmittedLocation = location; "session_start"
      } else {
        val prev = lastEmittedLocation
        if (prev != null && prev.distanceTo(location) < 100f) return
        lastEmittedLocation = location; "significant_displacement"
      }
      val altitudeM = if (location.hasAltitude() && location.altitude.isFinite()) location.altitude else null
      val data = JSONObject()
        .put("latitude_deg", location.latitude).put("longitude_deg", location.longitude)
        .put("accuracy_m", accuracyM).put("altitude_m", altitudeM ?: JSONObject.NULL).put("trigger", trigger)
      dispatchAndroidTelemetry(sessionId, bookId, JSONObject().put("stream", "location_fix").put("data", data))
    }

    private fun flushSensorWindow() {
      val nowMonoMs = SystemClock.elapsedRealtime()
      val elapsedMs = (nowMonoMs - windowStartMonoMs).coerceIn(1L, Int.MAX_VALUE.toLong())
      windowStartMonoMs = nowMonoMs
      val meanArr = JSONArray(); val varArr = JSONArray()
      for (i in 0..2) {
        meanArr.put(if (accelCount > 0 && accelMean[i].isFinite()) accelMean[i] else 0.0)
        varArr.put(if (accelCount > 1 && accelM2[i].isFinite()) (accelM2[i] / accelCount).coerceAtLeast(0.0) else 0.0)
      }
      val (gx, gy, gz) = when {
        gravityCount > 0 -> Triple(gravitySum[0] / gravityCount, gravitySum[1] / gravityCount, gravitySum[2] / gravityCount)
        accelCount > 0 -> Triple(accelMean[0], accelMean[1], accelMean[2])
        else -> Triple(0.0, 0.0, 0.0)
      }
      val tiltArr = JSONArray().apply {
        val zero = gx == 0.0 && gy == 0.0 && gz == 0.0
        val pitch = if (zero) 0.0 else Math.toDegrees(atan2(-gx, sqrt(gy * gy + gz * gz)))
        val roll = if (zero) 0.0 else Math.toDegrees(atan2(gy, gz))
        put(if (pitch.isFinite()) pitch else 0.0); put(if (roll.isFinite()) roll else 0.0)
      }
      val stepCadenceSpm: Double? = when {
        !stepSensorRegistered -> null
        windowStepCount > 0 -> (windowStepCount * 60_000.0) / elapsedMs.toDouble()
        sawStepInSession -> 0.0
        else -> null
      }
      val ambientLux: Double? = if (lightCount > 0) (lightSum / lightCount).coerceAtLeast(0.0) else lastAmbientLux
      val (batteryPct, batteryCharging) = readBatterySnapshot()
      val data = JSONObject()
        .put("window_duration_ms", elapsedMs.toInt())
        .put("accel_mean_mps2", meanArr).put("accel_variance_mps2", varArr)
        .put("step_cadence_spm", stepCadenceSpm ?: JSONObject.NULL)
        .put("gravity_tilt_deg", tiltArr)
        .put("ambient_lux", ambientLux ?: JSONObject.NULL)
        .put("screen_orientation_deg", readScreenOrientationDeg())
        .put("screen_brightness_norm", readScreenBrightnessNorm() ?: JSONObject.NULL)
        .put("battery_level_pct", batteryPct ?: JSONObject.NULL)
        .put("battery_charging", batteryCharging ?: JSONObject.NULL)
      resetWindowAccumulators()
      dispatchAndroidTelemetry(sessionId, bookId, JSONObject().put("stream", "sensor_window").put("data", data))
    }

    private fun resetWindowAccumulators() {
      accelCount = 0; accelMean.fill(0.0); accelM2.fill(0.0)
      gravityCount = 0; gravitySum.fill(0.0); lightCount = 0; lightSum = 0.0; windowStepCount = 0
    }

    @Suppress("DEPRECATION")
    private fun readScreenOrientationDeg(): Int {
      val rotation = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) display?.rotation
      else (getSystemService(Context.WINDOW_SERVICE) as? WindowManager)?.defaultDisplay?.rotation
      return when (rotation) { Surface.ROTATION_90 -> 90; Surface.ROTATION_180 -> 180; Surface.ROTATION_270 -> 270; else -> 0 }
    }

    private fun readScreenBrightnessNorm(): Double? {
      val ov = window?.attributes?.screenBrightness ?: -1f
      if (ov >= 0f && ov.isFinite()) return ov.toDouble().coerceIn(0.0, 1.0)
      return try { (Settings.System.getInt(contentResolver, Settings.System.SCREEN_BRIGHTNESS) / 255.0).coerceIn(0.0, 1.0) }
      catch (_: Settings.SettingNotFoundException) { null }
    }

    private fun readBatterySnapshot(): Pair<Int?, Boolean?> {
      val intent = try { registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED)) } catch (_: RuntimeException) { null }
        ?: return Pair(null, null)
      val level = intent.getIntExtra(BatteryManager.EXTRA_LEVEL, -1)
      val scale = intent.getIntExtra(BatteryManager.EXTRA_SCALE, -1)
      val pct = if (level >= 0 && scale > 0) ((level * 100) / scale).coerceIn(0, 100) else null
      val charging = when (intent.getIntExtra(BatteryManager.EXTRA_STATUS, -1)) {
        BatteryManager.BATTERY_STATUS_CHARGING, BatteryManager.BATTERY_STATUS_FULL -> true
        BatteryManager.BATTERY_STATUS_DISCHARGING, BatteryManager.BATTERY_STATUS_NOT_CHARGING -> false
        else -> null
      }
      return Pair(pct, charging)
    }
  }

  override fun onWebViewCreate(webView: WebView) {
    super.onWebViewCreate(webView)
    webViewRef = webView
    webView.settings.setSupportZoom(false)
    webView.settings.builtInZoomControls = false
    webView.settings.displayZoomControls = false
    webView.addJavascriptInterface(ShiroReaderAndroidBridge(), "__SHIRO_ANDROID_READER__")
    webView.addJavascriptInterface(TelemetryHostBridge(), "ShiroAndroidTelemetry")
    findViewById<View>(android.R.id.content)?.let { ViewCompat.requestApplyInsets(it) }
  }

  override fun onPause() {
    telemetryCollector?.stop()
    super.onPause()
  }

  override fun onDestroy() {
    telemetryCollector?.stop()
    telemetryCollector = null
    webViewRef = null
    super.onDestroy()
  }
}
