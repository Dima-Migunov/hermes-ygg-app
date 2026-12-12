package com.number0.hermes_ygg_app

import android.app.Activity
import app.tauri.annotation.Command
import app.tauri.annotation.InvokeArg
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.JSObject
import app.tauri.plugin.Plugin
import com.number0.hermesyggapp.yggstackmobile.Yggstackmobile

@InvokeArg
internal class StartArgs {
  lateinit var keyHex: String
  var peers: String = ""
  var mapping: String = ""
}

/**
 * Calls the gomobile-built Yggdrasil node (see `android/yggstackmobile`
 * and `scripts/build-android-aar.sh`). Commands run on a background
 * thread: mobile commands are dispatched on the main thread, and
 * starting a node must never block the UI.
 */
@TauriPlugin
class YggNodePlugin(private val activity: Activity) : Plugin(activity) {
  private val node = Yggstackmobile.newNode()

  @Command
  fun start(invoke: Invoke) {
    val args = invoke.parseArgs(StartArgs::class.java)
    Thread {
      try {
        val port = node.start(args.keyHex, args.peers, "", args.mapping, "")
        val ret = JSObject()
        ret.put("port", port)
        invoke.resolve(ret)
      } catch (error: Exception) {
        invoke.reject(error.message ?: "failed to start the Yggdrasil node")
      }
    }.start()
  }

  @Command
  fun stop(invoke: Invoke) {
    Thread {
      try {
        node.stop()
        invoke.resolve()
      } catch (error: Exception) {
        invoke.reject(error.message ?: "failed to stop the Yggdrasil node")
      }
    }.start()
  }
}
