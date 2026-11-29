package com.llamble.app;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;

import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;

/** "Decline" on the incoming-call notification: stop ringing and tell the server (the caller sees it). */
public class CallAction extends BroadcastReceiver {
    @Override
    public void onReceive(Context c, Intent intent) {
        String ch = intent.getStringExtra("channel_id");
        Notify.cancel(c, intent.getStringExtra("tag"));
        SharedPreferences p = ListenerService.prefs(c);
        String server = p.getString("server", null), token = p.getString("token", null);
        if (ch == null || server == null || token == null) return;
        PendingResult done = goAsync();
        new Thread(() -> {
            try {
                post(server, token, ch, "/ring/end", "{\"reason\":\"declined\"}");
            } finally {
                done.finish();
            }
        }).start();
    }

    /** POST to a call's ring right away, off the main thread (e.g. "/ring/answer" from the
     *  notification's Answer button, before the app has woken up). */
    static void send(Context c, String ch, String path, String body) {
        SharedPreferences p = ListenerService.prefs(c);
        String server = p.getString("server", null), token = p.getString("token", null);
        if (ch == null || server == null || token == null) return;
        new Thread(() -> post(server, token, ch, path, body)).start();
    }

    private static void post(String server, String token, String ch, String path, String body) {
        try {
            HttpURLConnection h = (HttpURLConnection) new URL(server.replaceAll("/+$", "") + "/api/channels/" + ch + path).openConnection();
            h.setRequestMethod("POST");
            h.setDoOutput(true);
            h.setConnectTimeout(10_000);
            h.setReadTimeout(10_000);
            h.setRequestProperty("Authorization", "Bearer " + token);
            h.setRequestProperty("Content-Type", "application/json");
            try (OutputStream o = h.getOutputStream()) {
                o.write(body.getBytes("UTF-8"));
            }
            h.getResponseCode();
            h.disconnect();
        } catch (Exception ignored) {
        }
    }
}
