package com.llamble.app;

import android.app.Notification;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.ServiceInfo;
import android.net.ConnectivityManager;
import android.net.Network;
import android.os.Build;
import android.os.IBinder;

import org.json.JSONObject;

import java.io.BufferedReader;
import java.io.InputStreamReader;
import java.net.HttpURLConnection;
import java.net.URL;

/**
 * Notifications while Llamble is closed, without Google: one small connection to your own
 * Llamble server that only carries "you have a DM / @mention" notices (a few bytes every
 * few minutes in between). Runs on its own, so it keeps working after Llamble is swiped
 * away and starts again after the phone restarts. Off when Notifications are off in
 * Llamble's settings; steps aside while Llamble is on screen (the app shows them then).
 *
 * Android requires a "Listening for messages" notification for this; long-press it and
 * turn that category off to hide it. Listening carries on.
 */
public class ListenerService extends Service {
    static final String PREFS = "listener";
    static volatile boolean appVisible;
    private static volatile Thread loop;
    private static volatile HttpURLConnection current;

    static SharedPreferences prefs(Context c) {
        return c.getSharedPreferences(PREFS, MODE_PRIVATE);
    }

    /** The page tells us: on/off, and which server and login to listen with. */
    static void configure(Context c, boolean on, String server, String token) {
        SharedPreferences.Editor e = prefs(c).edit().putBoolean("on", on);
        if (server != null && !server.isEmpty()) e.putString("server", server);
        if (token != null && !token.isEmpty()) e.putString("token", token);
        if (!on && token == null) e.remove("token");
        e.apply();
        if (on) start(c);
        else c.stopService(new Intent(c, ListenerService.class));
    }

    static void start(Context c) {
        SharedPreferences p = prefs(c);
        if (!p.getBoolean("on", false) || p.getString("token", null) == null) return;
        try {
            c.startForegroundService(new Intent(c, ListenerService.class));
        } catch (Throwable ignored) {
            // only allowed while Llamble is open or right after the phone starts; tried again then
        }
    }

    /** Llamble came on screen / left it. */
    static void setAppVisible(boolean v) {
        appVisible = v;
        HttpURLConnection c = current;
        if (v && c != null) c.disconnect(); // the app has its own connection now
        Thread t = loop;
        if (!v && t != null) t.interrupt(); // reconnect in a moment rather than after a back-off
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        Notification n = new Notification.Builder(this, Notify.LISTENING)
                .setSmallIcon(R.drawable.ic_stat)
                .setContentTitle("Listening for messages")
                .setContentText("Long-press to hide this. Llamble keeps listening.")
                .setOngoing(true)
                .setContentIntent(Notify.open(this, null, false))
                .build();
        int type = Build.VERSION.SDK_INT >= 34 ? ServiceInfo.FOREGROUND_SERVICE_TYPE_REMOTE_MESSAGING : ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC;
        try {
            startForeground(9, n, type);
        } catch (Exception e) {
            stopSelf();
            return START_NOT_STICKY;
        }
        if (loop == null) {
            Notify.channels(this); // after an update, before Llamble is opened: new kinds of notices
            if (Walkie.playing == null) Walkie.restore(this);
            loop = new Thread(this::run, "llamble-listener");
            loop.start();
            ((ConnectivityManager) getSystemService(CONNECTIVITY_SERVICE)).registerDefaultNetworkCallback(netBack);
        }
        return START_STICKY;
    }

    // back on a network: reconnect in a moment (see pause)
    private final ConnectivityManager.NetworkCallback netBack = new ConnectivityManager.NetworkCallback() {
        @Override
        public void onAvailable(Network network) {
            Thread t = loop;
            if (t != null) t.interrupt();
        }
    };

    // When to try again after the connection drops: a random wait that grows with each failed
    // try (1-5 s, then up to 10, 20, 40, 60 s), starting over after a connection that stayed up.
    // Every phone that lost the server in the same second (a restart for an update) coming back
    // in the same second looks like an attack to some routers (CrowdSec banned the server for it).
    static final long FIRST_MIN = 1000, FIRST_MAX = 5000, CAP = 60_000, STABLE = 30_000;
    // the server said it's restarting: come back at a random moment in 2-15 s
    static final long RESTART_MIN = 2000, RESTART_MAX = 15_000;

    static long between(long lo, long hi) {
        return lo + (long) (Math.random() * Math.max(0, hi - lo));
    }

    /** The wait before try number `attempt` (0 = the first after a drop). */
    static long delayFor(int attempt) {
        if (attempt <= 0) return between(FIRST_MIN, FIRST_MAX);
        return between(FIRST_MIN, Math.min(CAP, FIRST_MAX << Math.min(attempt, 20)));
    }

    /** The server's "come back in" when it's in the restart range, else a random one in it. */
    static long restartDelay(long hint) {
        return hint >= RESTART_MIN && hint <= RESTART_MAX ? hint : between(RESTART_MIN, RESTART_MAX);
    }

    private void run() {
        int attempt = 0;
        while (loop == Thread.currentThread()) {
            if (appVisible) {
                sleep(30_000);
                continue;
            }
            long opened = 0, restartIn = -1;
            SharedPreferences p = prefs(this);
            String server = p.getString("server", null), token = p.getString("token", null);
            if (server == null || token == null || !p.getBoolean("on", false)) {
                stopSelf();
                return;
            }
            try {
                HttpURLConnection c = (HttpURLConnection) new URL(server + "/api/notify/stream").openConnection();
                current = c;
                c.setRequestProperty("Authorization", "Bearer " + token);
                c.setRequestProperty("Accept", "text/event-stream");
                c.setConnectTimeout(20_000);
                c.setReadTimeout(7 * 60_000); // the server says something every 3 minutes
                int code = c.getResponseCode();
                if (code == 401) {
                    p.edit().remove("token").apply(); // signed out: stop until the app signs in again
                    stopSelf();
                    return;
                }
                if (code != 200) throw new Exception("HTTP " + code);
                opened = System.currentTimeMillis();
                try (BufferedReader r = new BufferedReader(new InputStreamReader(c.getInputStream(), "UTF-8"))) {
                    String line, event = null;
                    while ((line = r.readLine()) != null && !appVisible) {
                        if (line.startsWith("event:")) event = line.substring(6).trim();
                        else if (line.startsWith("data:") && "notify".equals(event)) show(line.substring(5).trim());
                        else if (line.startsWith("data:") && "bye".equals(event)) {
                            // the server is restarting (an update) and said when to come back
                            try {
                                restartIn = new JSONObject(line.substring(5).trim()).optLong("retry_in_ms", 0);
                            } catch (Exception ignored) {
                                restartIn = 0;
                            }
                        }
                        else if (line.isEmpty()) event = null;
                    }
                }
            } catch (Exception ignored) {
            } finally {
                current = null;
            }
            if (!appVisible) {
                if (opened > 0 && System.currentTimeMillis() - opened >= STABLE) attempt = 0;
                long wait;
                if (restartIn >= 0) {
                    wait = restartDelay(restartIn);
                    attempt = Math.max(attempt, 1);
                } else {
                    wait = delayFor(attempt);
                    attempt++;
                }
                pause(wait);
            }
        }
    }

    private void show(String data) {
        if (appVisible && !data.contains("\"call_end\"") && !data.contains("\"urgent_end\"") && !data.contains("\"walkie_end\"")) return;
        try {
            JSONObject m = new JSONObject(data);
            String kind = m.optString("kind");
            if ("call".equals(kind)) {
                Notify.call(this, m.optString("tag"), m.optString("title"), m.optString("body"), m.optString("channel_id"), m.optLong("ring_id"), m.optString("from"), m.isNull("party") ? null : m.optString("party"), m.optBoolean("guest"), m.optBoolean("urgent"), m.optBoolean("through", m.optBoolean("urgent")));
                return;
            }
            if ("urgent".equals(kind)) {
                Notify.urgent(this, m.optString("tag"), m.optString("title"), m.optString("body"), m.optString("channel_id"), m.optBoolean("through", true));
                return;
            }
            if ("walkie".equals(kind)) {
                Walkie.incoming(this, m);
                return;
            }
            if ("walkie_end".equals(kind)) {
                Walkie.ended(this, m.optString("tag"));
                return;
            }
            if ("call_end".equals(kind) || "urgent_end".equals(kind)) {
                Notify.cancel(this, m.optString("tag"));
                return;
            }
            Notify.message(this, m.optString("tag"), m.optString("title"), m.optString("body"), m.optString("channel_id"), m.isNull("guild_id") ? null : m.optString("guild_id"));
        } catch (Exception ignored) {
        }
    }

    /** Wait before trying again; back on a network (or Llamble left the screen): try in a moment, a little jittered. */
    private static void pause(long ms) {
        try {
            Thread.sleep(ms);
        } catch (InterruptedException e) {
            sleep(between(0, 2000));
        }
    }

    private static void sleep(long ms) {
        try {
            Thread.sleep(ms);
        } catch (InterruptedException ignored) {
        }
    }

    @Override
    public void onDestroy() {
        Thread t = loop;
        loop = null;
        if (t != null) t.interrupt();
        HttpURLConnection c = current;
        if (c != null) new Thread(c::disconnect).start();
        try {
            ((ConnectivityManager) getSystemService(CONNECTIVITY_SERVICE)).unregisterNetworkCallback(netBack);
        } catch (Exception ignored) {
        }
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
