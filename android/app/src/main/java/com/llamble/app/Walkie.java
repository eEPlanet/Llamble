package com.llamble.app;

import android.app.KeyguardManager;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.media.AudioAttributes;
import android.media.AudioDeviceInfo;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.media.MediaPlayer;
import android.net.Uri;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.PowerManager;
import android.provider.Settings;

import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.util.ArrayDeque;
import java.util.LinkedHashSet;
import java.util.Set;

/**
 * Walkie on the phone: someone held the button and talked, and it plays here by itself, or the
 * phone rings and it plays on a tap. The server already decided which (walkie.rs: who, mute
 * times...). What only the phone knows is decided here: silent, Do Not Disturb, headphones, a
 * phone call. Works with Llamble closed and the phone locked, from ListenerService.
 *
 * "through" = this person lets this message get past all that. It then plays like an alarm:
 * at the alarm volume, which silent and vibrate don't turn off. If nobody reacts to an urgent
 * one, the phone rings like an alarm until someone does.
 */
final class Walkie {
    static final String TALKING = "walkie_talking", RING = "walkie_ring", SAVED = "walkie_saved";
    private static final Handler ui = new Handler(Looper.getMainLooper());
    private static final Set<String> seen = new LinkedHashSet<>();
    private static final ArrayDeque<Note> line = new ArrayDeque<>();
    /** playing now, and the page over the lock screen that shows it */
    static Note playing;
    static Runnable changed;
    private static MediaPlayer player;
    private static AudioFocusRequest focus;
    private static int raised = -1, before;

    /** One Walkie message, as the server's notice describes it. */
    static final class Note {
        String id, tag, title, channel, file;
        boolean loud, through, headphones, urgent, followPhone, waitCall, canTalk, late;
        int volume, maxSecs;
        /** somebody saw it: tapped, answered or stopped it */
        volatile boolean touched;

        static Note of(JSONObject m) {
            Note n = new Note();
            n.id = m.optString("message_id");
            n.tag = m.optString("tag");
            n.title = m.optString("title", "Someone");
            n.channel = m.optString("channel_id");
            n.file = m.optString("file_id");
            n.loud = "loud".equals(m.optString("how"));
            n.through = m.optBoolean("through");
            n.headphones = m.optBoolean("headphones");
            n.urgent = m.optBoolean("urgent");
            n.followPhone = m.optBoolean("follow_phone", true);
            n.waitCall = m.optBoolean("wait_call", true);
            n.canTalk = m.optBoolean("can_talk");
            n.late = m.optBoolean("late");
            n.volume = Math.max(10, Math.min(100, m.optInt("volume", 70)));
            n.maxSecs = Math.max(5, m.optInt("max_secs", 30));
            return n;
        }

        Intent put(Intent i) {
            return i.putExtra("id", id).putExtra("tag", tag).putExtra("title", title).putExtra("channel", channel).putExtra("file", file)
                    .putExtra("through", through).putExtra("urgent", urgent).putExtra("can_talk", canTalk).putExtra("volume", volume).putExtra("max_secs", maxSecs);
        }

        static Note from(Intent i) {
            Note n = new Note();
            n.id = i.getStringExtra("id");
            n.tag = i.getStringExtra("tag");
            n.title = i.getStringExtra("title");
            n.channel = i.getStringExtra("channel");
            n.file = i.getStringExtra("file");
            n.through = i.getBooleanExtra("through", false);
            n.urgent = i.getBooleanExtra("urgent", false);
            n.canTalk = i.getBooleanExtra("can_talk", false);
            n.volume = i.getIntExtra("volume", 70);
            n.maxSecs = i.getIntExtra("max_secs", 30);
            return n;
        }
    }

    static void channels(Context c) {
        NotificationManager nm = c.getSystemService(NotificationManager.class);
        NotificationChannel t = new NotificationChannel(TALKING, "Walkie: someone is talking", NotificationManager.IMPORTANCE_HIGH);
        t.setDescription("Shown while a Walkie message plays by itself");
        t.setSound(null, null); // the voice is the sound
        nm.createNotificationChannel(t);
        NotificationChannel r = new NotificationChannel(RING, "Walkie: tap to hear it", NotificationManager.IMPORTANCE_HIGH);
        r.setDescription("The Walkie sound, for people whose messages wait for a tap");
        r.setSound(Uri.parse("android.resource://" + c.getPackageName() + "/" + R.raw.walkie_ring), new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_NOTIFICATION_RINGTONE).setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION).build());
        r.enableVibration(true);
        r.setVibrationPattern(new long[]{0, 60, 100, 60});
        nm.createNotificationChannel(r);
        nm.createNotificationChannel(new NotificationChannel(SAVED, "Walkie: saved while silent", NotificationManager.IMPORTANCE_LOW));
    }

    // ------------------------------------------------------------ one comes in

    /** Called with the server's notice, from any thread. */
    static void incoming(Context context, JSONObject m) {
        Context c = context.getApplicationContext();
        Note n = Note.of(m);
        if (n.id.isEmpty()) return;
        synchronized (seen) {
            // the app and the listener can both hear of it, and a new connection repeats what's unheard
            if (!seen.add(n.id)) return;
            if (seen.size() > 200) seen.remove(seen.iterator().next());
        }
        PowerManager.WakeLock w = c.getSystemService(PowerManager.class).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "llamble:walkie");
        w.setReferenceCounted(false); // (letting go twice is fine)
        w.acquire(120_000);
        new Thread(() -> {
            try {
                boolean loud = n.loud;
                if (!n.through) {
                    if (quiet(c, n)) {
                        show(c, n, SAVED);
                        state(c, n, "saved", false);
                        return;
                    }
                } else if (onCall(c, n)) {
                    loud = false; // it rings, and never talks over the call
                }
                if (n.headphones && !headphones(c)) loud = false;
                if (loud && fetch(c, n) != null && claim(c, n)) {
                    // (claimed by another device of theirs: it plays there, and stays quiet here)
                    ui.post(() -> {
                        line.add(n);
                        next(c);
                    });
                } else if (!loud || cached(c, n) == null) {
                    ring(c, n);
                }
            } finally {
                w.release();
            }
        }, "walkie").start();
    }

    /** Heard on another device, or taken back. */
    static void ended(Context c, String tag) {
        ui.post(() -> {
            if (playing == null || !playing.tag.equals(tag)) c.getSystemService(NotificationManager.class).cancel(tag, 1);
        });
    }

    private static boolean quiet(Context c, Note n) {
        return n.followPhone && silenced(c) || onCall(c, n);
    }

    /** The phone itself is on silent, vibrate or Do Not Disturb. */
    static boolean silenced(Context c) {
        return c.getSystemService(AudioManager.class).getRingerMode() != AudioManager.RINGER_MODE_NORMAL
                || c.getSystemService(NotificationManager.class).getCurrentInterruptionFilter() > NotificationManager.INTERRUPTION_FILTER_ALL;
    }

    private static boolean onCall(Context c, Note n) {
        return n.waitCall && (c.getSystemService(AudioManager.class).getMode() != AudioManager.MODE_NORMAL || VoiceService.running);
    }

    static boolean headphones(Context c) {
        for (AudioDeviceInfo d : c.getSystemService(AudioManager.class).getDevices(AudioManager.GET_DEVICES_OUTPUTS)) {
            switch (d.getType()) {
                case AudioDeviceInfo.TYPE_WIRED_HEADPHONES:
                case AudioDeviceInfo.TYPE_WIRED_HEADSET:
                case AudioDeviceInfo.TYPE_USB_HEADSET:
                case AudioDeviceInfo.TYPE_BLUETOOTH_A2DP:
                case AudioDeviceInfo.TYPE_HEARING_AID:
                case AudioDeviceInfo.TYPE_BLE_HEADSET:
                    return true;
            }
        }
        return false;
    }

    private static void ring(Context c, Note n) {
        show(c, n, n.through ? Notify.URGENT : RING);
        state(c, n, "rang", false);
        if (n.through && n.urgent) stopAlarmLater(c, n);
    }

    /** An alarm nobody answers for five minutes goes quiet, but stays there to tap. */
    private static void stopAlarmLater(Context c, Note n) {
        ui.postDelayed(() -> {
            for (android.service.notification.StatusBarNotification s : c.getSystemService(NotificationManager.class).getActiveNotifications())
                if (n.tag.equals(s.getTag())) show(c, n, SAVED);
        }, 5 * 60_000);
    }

    private static void show(Context c, Note n, String channel) {
        boolean talking = channel.equals(TALKING), saved = channel.equals(SAVED);
        Intent open = n.put(new Intent(c, WalkieActivity.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        int code = n.tag.hashCode();
        // Android opens the full-screen one whenever the phone wakes, so only a tap plays it
        PendingIntent full = PendingIntent.getActivity(c, code, open, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        PendingIntent tap = talking ? full : PendingIntent.getActivity(c, code + 1, new Intent(open).putExtra("play", true), PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        Notification.Builder b = new Notification.Builder(c, channel)
                .setSmallIcon(R.drawable.ic_walkie)
                .setColor(n.urgent ? 0xffef5b5f : 0xff8ad13c)
                .setContentTitle(n.title)
                .setContentText(talking ? "Talking to you over Walkie" : saved ? "Walkie message, saved. Tap to hear it" : "Walkie message. Tap to hear it")
                .setCategory(channel.equals(Notify.URGENT) ? Notification.CATEGORY_ALARM : Notification.CATEGORY_CALL)
                .setAutoCancel(true)
                .setContentIntent(tap);
        if (!saved) b.setFullScreenIntent(full, true);
        Notification note = b.build();
        if (channel.equals(Notify.URGENT) && n.urgent) note.flags |= Notification.FLAG_INSISTENT;
        NotificationManager nm = c.getSystemService(NotificationManager.class);
        nm.cancel(n.tag, 1); // (a notification can't change its sound: post it fresh)
        nm.notify(n.tag, 1, note);
    }

    // ------------------------------------------------------------ playing

    private static void next(Context c) {
        if (playing != null || line.isEmpty()) return;
        Note n = line.poll();
        // the phone may have been silenced while others were talking
        if (!n.through && quiet(c, n)) {
            show(c, n, SAVED);
            bg(() -> state(c, n, "saved", false));
            next(c);
            return;
        }
        // a call started, or the headphones came out, while it waited in line
        if (n.through && onCall(c, n) || n.headphones && !headphones(c)) {
            bg(() -> ring(c, n));
            next(c);
            return;
        }
        boolean away = c.getSystemService(KeyguardManager.class).isKeyguardLocked() || !c.getSystemService(PowerManager.class).isInteractive();
        show(c, n, TALKING);
        if (!play(c, n, true)) {
            bg(() -> ring(c, n));
            next(c);
            return;
        }
        bg(() -> state(c, n, "heard", true));
        // urgent, and it played to a phone nobody was holding: ring until someone comes
        if (n.urgent && n.through && away) nobody = () -> {
            if (n.touched) return;
            show(c, n, Notify.URGENT);
            stopAlarmLater(c, n);
        };
    }

    /** what to do if nobody reacts to the urgent one that just played */
    private static Runnable nobody;

    /** The Walkie sound (if it plays by itself), then the voice. False: it can't. */
    static boolean play(Context c, Note n, boolean byItself) {
        halt(c);
        File f = cached(c, n);
        if (f == null) return false;
        AudioManager am = c.getSystemService(AudioManager.class);
        AudioAttributes how = new AudioAttributes.Builder().setUsage(n.through && byItself && !n.headphones ? AudioAttributes.USAGE_ALARM : AudioAttributes.USAGE_MEDIA).setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build();
        focus = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT).setAudioAttributes(how).setOnAudioFocusChangeListener(x -> {
        }).build();
        am.requestAudioFocus(focus); // refused: it still plays, only not over quieter music
        playing = n;
        try {
            if (byItself) volume(c, am, n);
            if (byItself) {
                player = make(c, how, null);
                player.setOnCompletionListener(x -> voice(c, how, f));
            } else {
                player = make(c, how, f);
                player.setOnCompletionListener(x -> finished(c));
            }
            player.start();
        } catch (Exception e) {
            halt(c);
            return false;
        }
        tell();
        return true;
    }

    private static void voice(Context c, AudioAttributes how, File f) {
        try {
            MediaPlayer old = player;
            player = make(c, how, f);
            if (old != null) old.release();
            player.setOnCompletionListener(x -> finished(c));
            player.start();
        } catch (Exception e) {
            finished(c);
        }
    }

    private static MediaPlayer make(Context c, AudioAttributes how, File f) throws Exception {
        MediaPlayer m = new MediaPlayer();
        m.setAudioAttributes(how);
        m.setWakeMode(c, PowerManager.PARTIAL_WAKE_LOCK);
        if (f != null) m.setDataSource(f.getPath());
        else m.setDataSource(c, Uri.parse("android.resource://" + c.getPackageName() + "/" + R.raw.walkie_tone));
        m.prepare();
        return m;
    }

    /** Played to the end: put the sound back, and the next one in line. */
    private static void finished(Context c) {
        Note n = playing;
        halt(c);
        if (n != null) c.getSystemService(NotificationManager.class).cancel(n.tag, 1);
        Runnable r = nobody;
        nobody = null;
        if (r != null) ui.postDelayed(r, 15_000);
        next(c);
    }

    /** Someone stopped it (or is answering): the rest of the line is in Voicemail and the chat. */
    static void stop(Context c) {
        Note n = playing;
        if (n != null) {
            n.touched = true;
            c.getSystemService(NotificationManager.class).cancel(n.tag, 1);
        }
        nobody = null;
        line.clear();
        halt(c);
    }

    private static void halt(Context c) {
        MediaPlayer m = player;
        player = null;
        playing = null;
        if (m != null) m.release();
        AudioManager am = c.getSystemService(AudioManager.class);
        if (focus != null) am.abandonAudioFocusRequest(focus);
        focus = null;
        restore(c);
        tell();
    }

    /** Its own loudness: the phone's volume moves while it talks and goes back after. In
     *  headphones it never gets louder than what they're listening at. */
    private static void volume(Context c, AudioManager am, Note n) {
        int s = n.through && !n.headphones ? AudioManager.STREAM_ALARM : AudioManager.STREAM_MUSIC;
        if (s == AudioManager.STREAM_MUSIC && headphones(c)) return;
        try {
            int max = am.getStreamMaxVolume(s), was = am.getStreamVolume(s);
            int to = n.through ? max : Math.max(1, Math.round(max * n.volume / 100f));
            if (to == was) return;
            // written down first: if Android stops Llamble mid-sentence, it's put back next time
            ListenerService.prefs(c).edit().putInt("walkie_stream", s).putInt("walkie_volume", was).apply();
            raised = s;
            before = was;
            am.setStreamVolume(s, to, 0);
        } catch (Exception ignored) {
            // some phones refuse in Do Not Disturb: it plays at the volume it has
        }
    }

    static void restore(Context c) {
        SharedPreferences p = ListenerService.prefs(c);
        int s = raised >= 0 ? raised : p.getInt("walkie_stream", -1), v = raised >= 0 ? before : p.getInt("walkie_volume", 0);
        if (s < 0) return;
        raised = -1;
        p.edit().remove("walkie_stream").remove("walkie_volume").apply();
        try {
            c.getSystemService(AudioManager.class).setStreamVolume(s, v, 0);
        } catch (Exception ignored) {
        }
    }

    static void tell() {
        Runnable r = changed;
        if (r != null) ui.post(r);
    }

    static void bg(Runnable r) {
        new Thread(r, "walkie-net").start();
    }

    // ------------------------------------------------------------ the server

    /** One request as the person signed in here. Returns the status, 0 when it can't get through. */
    static int post(Context c, String path, String json, StringBuilder answer) {
        SharedPreferences p = ListenerService.prefs(c);
        String server = p.getString("server", null), token = p.getString("token", null);
        if (server == null || token == null) return 0;
        try {
            return finish(open(server, path, token, "application/json"), json.getBytes("UTF-8"), answer);
        } catch (Exception e) {
            return 0;
        }
    }

    /** The answer to a question, as the person signed in here. Null: it couldn't be asked. */
    static String get(Context c, String path) {
        SharedPreferences p = ListenerService.prefs(c);
        String server = p.getString("server", null), token = p.getString("token", null);
        if (server == null || token == null) return null;
        try {
            HttpURLConnection h = open(server, path, token, null);
            if (h.getResponseCode() != 200) return null;
            String s = new String(all(h.getInputStream(), 1_000_000), "UTF-8");
            h.disconnect();
            return s;
        } catch (Exception e) {
            return null;
        }
    }

    private static HttpURLConnection open(String server, String path, String token, String type) throws Exception {
        HttpURLConnection h = (HttpURLConnection) new URL(server.replaceAll("/+$", "") + path).openConnection();
        h.setConnectTimeout(10_000);
        h.setReadTimeout(20_000);
        h.setRequestProperty("Authorization", "Bearer " + token);
        if (type != null) {
            h.setRequestMethod("POST");
            h.setDoOutput(true);
            h.setRequestProperty("Content-Type", type);
        }
        return h;
    }

    private static int finish(HttpURLConnection h, byte[] body, StringBuilder answer) throws Exception {
        h.setFixedLengthStreamingMode(body.length);
        try (OutputStream o = h.getOutputStream()) {
            o.write(body);
        }
        int code = h.getResponseCode();
        InputStream in = code < 400 ? h.getInputStream() : h.getErrorStream();
        if (in != null && answer != null) answer.append(new String(all(in, 1_000_000), "UTF-8"));
        h.disconnect();
        return code;
    }

    private static byte[] all(InputStream in, int max) throws Exception {
        ByteArrayOutputStream o = new ByteArrayOutputStream();
        byte[] b = new byte[16384];
        for (int n; (n = in.read(b)) > 0; ) {
            o.write(b, 0, n);
            if (o.size() > max) throw new Exception("too big");
        }
        in.close();
        return o.toByteArray();
    }

    static void state(Context c, Note n, String to, boolean live) {
        for (int i = 0; i < 3; i++) {
            if (post(c, "/api/walkie/" + n.id + "/state", "{\"state\":\"" + to + "\",\"live\":" + live + "}", null) != 0) return;
            nap(2000);
        }
    }

    /** May this device be the one that plays it? (Can't ask: play it.) */
    private static boolean claim(Context c, Note n) {
        StringBuilder a = new StringBuilder();
        return post(c, "/api/walkie/" + n.id + "/claim", "{}", a) != 200 || a.indexOf("false") < 0;
    }

    private static void nap(long ms) {
        try {
            Thread.sleep(ms);
        } catch (InterruptedException ignored) {
        }
    }

    static File cached(Context c, Note n) {
        File f = new File(c.getCacheDir(), "walkie-" + n.id.replaceAll("[^A-Za-z0-9_-]", ""));
        return f.exists() ? f : null;
    }

    /** The recording, from the server or already here. Null: it couldn't be fetched. */
    static File fetch(Context c, Note n) {
        File have = cached(c, n);
        if (have != null) return have;
        File[] old = c.getCacheDir().listFiles((d, x) -> x.startsWith("walkie-"));
        if (old != null) for (File x : old) if (System.currentTimeMillis() - x.lastModified() > 24 * 3600_000L) x.delete();
        SharedPreferences p = ListenerService.prefs(c);
        String server = p.getString("server", null), token = p.getString("token", null);
        if (server == null || token == null) return null;
        for (int i = 0; i < 3; i++) {
            try {
                HttpURLConnection h = open(server, "/api/files/" + Uri.encode(n.file), token, null);
                if (h.getResponseCode() != 200) return null;
                File part = new File(c.getCacheDir(), "part-" + n.id.hashCode());
                try (FileOutputStream o = new FileOutputStream(part)) {
                    o.write(all(h.getInputStream(), 30_000_000));
                }
                File f = new File(c.getCacheDir(), "walkie-" + n.id.replaceAll("[^A-Za-z0-9_-]", ""));
                return part.renameTo(f) ? f : null;
            } catch (Exception e) {
                nap(1000 + i * 2000L);
            }
        }
        return null;
    }

    /** Send what was just said. Returns what to show. */
    static String say(Context c, String channel, File f, long ms, boolean urgent) {
        SharedPreferences p = ListenerService.prefs(c);
        String server = p.getString("server", null), token = p.getString("token", null);
        if (server == null || token == null) return "Open Llamble and sign in first";
        try (InputStream in = new java.io.FileInputStream(f)) {
            String mark = "llamble" + System.nanoTime();
            ByteArrayOutputStream o = new ByteArrayOutputStream();
            o.write(("--" + mark + "\r\nContent-Disposition: form-data; name=\"file\"; filename=\"Walkie.m4a\"\r\nContent-Type: audio/mp4\r\n\r\n").getBytes("UTF-8"));
            o.write(all(in, 30_000_000));
            o.write(("\r\n--" + mark + "--\r\n").getBytes("UTF-8"));
            StringBuilder a = new StringBuilder();
            int code = finish(open(server, "/api/files", token, "multipart/form-data; boundary=" + mark), o.toByteArray(), a);
            if (code != 200) return reason(a, "Couldn't send it");
            JSONObject voice = new JSONObject().put("duration_ms", ms).put("walkie", true).put("urgent", urgent);
            JSONObject msg = new JSONObject().put("content", "").put("voice", voice)
                    .put("attachments", new org.json.JSONArray().put(new JSONObject().put("id", new JSONObject(a.toString()).getString("id"))));
            a.setLength(0);
            code = post(c, "/api/channels/" + Uri.encode(channel) + "/messages", msg.toString(), a);
            if (code == 409) return "Walkie is off for them. Nothing was sent";
            return code == 200 ? "Sent" : reason(a, "Couldn't send it");
        } catch (Exception e) {
            return "Couldn't reach your server. Nothing was sent";
        }
    }

    private static String reason(StringBuilder a, String or) {
        try {
            return new JSONObject(a.toString()).optString("error", or);
        } catch (Exception e) {
            return or;
        }
    }

    // ------------------------------------------------------------ what only the owner can allow

    static void report(Context c, Bridge b) {
        NotificationManager nm = c.getSystemService(NotificationManager.class);
        NotificationChannel u = nm.getNotificationChannel(Notify.URGENT);
        b.send("walkie-state",
                "battery", c.getSystemService(PowerManager.class).isIgnoringBatteryOptimizations(c.getPackageName()),
                "full_screen", Build.VERSION.SDK_INT < 34 || nm.canUseFullScreenIntent(),
                "quiet", silenced(c),
                "dnd", u != null && u.canBypassDnd());
    }

    static void allow(MainActivity a, String what) {
        Uri me = Uri.parse("package:" + a.getPackageName());
        Intent i;
        if ("full_screen".equals(what) && Build.VERSION.SDK_INT >= 34) i = new Intent(Settings.ACTION_MANAGE_APP_USE_FULL_SCREEN_INTENT, me);
        else if ("dnd".equals(what)) i = new Intent(Settings.ACTION_CHANNEL_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, a.getPackageName()).putExtra(Settings.EXTRA_CHANNEL_ID, Notify.URGENT);
        else if (BuildConfig.SELF_UPDATE) i = new Intent("android.settings.REQUEST_IGNORE_BATTERY_OPTIMIZATIONS", me);
        else i = new Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS);
        try {
            a.startActivity(i);
        } catch (Exception e) {
            a.startActivity(new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, me));
        }
    }
}
