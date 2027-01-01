package com.llamble.app;

import android.Manifest;
import android.app.Activity;
import android.app.KeyguardManager;
import android.content.pm.PackageManager;
import android.content.Intent;
import android.net.Uri;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.media.MediaRecorder;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.view.Gravity;
import android.view.HapticFeedbackConstants;
import android.view.MotionEvent;
import android.view.View;
import android.view.WindowManager;
import android.view.accessibility.AccessibilityManager;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.text.SimpleDateFormat;
import java.util.ArrayList;
import java.util.Date;
import java.util.List;
import java.util.Locale;

/**
 * The Walkie screen, over the lock screen while someone talks to you: who it is, whether
 * they're there, what was said, and a button to hold and answer, without unlocking. It looks
 * like the screen in the app and shows nothing else of Llamble. It doesn't light a dark screen:
 * wake the phone and it's there until you answer or dismiss it. The microphone is on only
 * while the button is held and this page is showing.
 */
public class WalkieActivity extends Activity {
    private static final int BG = 0xff1a2440, SOFT = 0xff33415f, LIME = 0xffa6d052, DARK = 0xff14240c, TEXT = 0xffdce3ef, MUTED = 0xff93a1ba, GREEN = 0xff4cc38a, RED = 0xffef5b5f, LINE = 0xff2b3656;
    private static final long AGAIN_MS = 8000;
    private final Handler ui = new Handler(Looper.getMainLooper());
    private Walkie.Note n;
    private TextView status, label, urgentButton;
    private View talk;
    private LinearLayout list;
    private ScrollView scroll;
    private MediaRecorder rec;
    private File mine;
    private long started;
    private boolean away, urgent, showing;
    private float x0, y0;
    /** what was said here, newest last; and who has the screen open */
    private final List<Line> lines = new ArrayList<>();
    private boolean there;
    private String note;
    private final Runnable limit = () -> up(false);
    private final Runnable again = this::load;

    /** one thing that was said */
    private static final class Line {
        String id, file, who;
        long at, ms;
        boolean theirs, fresh;
    }

    @Override
    protected void onCreate(Bundle b) {
        super.onCreate(b);
        open(getIntent());
    }

    @Override
    protected void onNewIntent(Intent i) {
        super.onNewIntent(i);
        // someone else starts talking while you hold the button: you finish first
        if (rec != null) return;
        setIntent(i);
        open(i);
    }

    private void open(Intent i) {
        n = Walkie.playing != null ? Walkie.playing : Walkie.Note.from(i);
        if (n.id == null) {
            finish();
            return;
        }
        lines.clear();
        there = false;
        urgent = false;
        note = null;
        build();
        load();
        if (i.getBooleanExtra("play", false)) hear(current());
    }

    private Line current() {
        for (Line l : lines) if (l.id.equals(n.id)) return l;
        Line l = new Line();
        l.id = n.id;
        l.file = n.file;
        l.who = n.title;
        l.theirs = true;
        l.fresh = true;
        return l;
    }

    private boolean locked() {
        return getSystemService(KeyguardManager.class).isKeyguardLocked();
    }

    private int dp(float v) {
        return Math.round(v * getResources().getDisplayMetrics().density);
    }

    private GradientDrawable box(int color, float r) {
        GradientDrawable g = new GradientDrawable();
        g.setColor(color);
        g.setCornerRadius(dp(r));
        return g;
    }

    private TextView text(String s, float size, int color, boolean bold) {
        TextView t = new TextView(this);
        t.setText(s);
        t.setTextSize(size);
        t.setTextColor(color);
        if (bold) t.setTypeface(Typeface.DEFAULT_BOLD);
        t.setGravity(Gravity.CENTER);
        t.setPadding(0, dp(3), 0, dp(3));
        return t;
    }

    private TextView button(String s, int bg, int fg, Runnable r) {
        TextView t = text(s, 15, fg, true);
        t.setBackground(box(bg, 10));
        t.setMinHeight(dp(48));
        t.setPadding(dp(18), dp(8), dp(18), dp(8));
        t.setOnClickListener(v -> r.run());
        t.setAccessibilityDelegate(new Button());
        return t;
    }

    /** said as a button by a screen reader */
    private static final class Button extends View.AccessibilityDelegate {
        @Override
        public void onInitializeAccessibilityNodeInfo(View host, android.view.accessibility.AccessibilityNodeInfo info) {
            super.onInitializeAccessibilityNodeInfo(host, info);
            info.setClassName("android.widget.Button");
        }
    }

    private LinearLayout.LayoutParams size(int w, int h, int top) {
        LinearLayout.LayoutParams p = new LinearLayout.LayoutParams(w, h);
        p.topMargin = dp(top);
        p.gravity = Gravity.CENTER_HORIZONTAL;
        return p;
    }

    private void build() {
        final int wrap = LinearLayout.LayoutParams.WRAP_CONTENT, full = LinearLayout.LayoutParams.MATCH_PARENT;
        LinearLayout v = new LinearLayout(this);
        v.setOrientation(LinearLayout.VERTICAL);
        v.setGravity(Gravity.CENTER_HORIZONTAL);
        v.setBackgroundColor(BG);
        v.setPadding(dp(22), dp(20), dp(22), dp(18));
        v.setFitsSystemWindows(true);
        TextView face = text(n.title.isEmpty() ? "?" : n.title.substring(0, n.title.offsetByCodePoints(0, 1)).toUpperCase(Locale.getDefault()), 36, 0xffffffff, true);
        GradientDrawable round = box(0xffe2953c, 45);
        face.setBackground(round);
        v.addView(face, size(dp(90), dp(90), 8));
        v.addView(text(n.title, 28, 0xffffffff, true), size(full, wrap, 10));
        status = text("", 16, GREEN, true);
        status.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        v.addView(status, size(full, wrap, 0));
        scroll = new ScrollView(this);
        list = new LinearLayout(this);
        list.setOrientation(LinearLayout.VERTICAL);
        scroll.addView(list);
        LinearLayout.LayoutParams middle = new LinearLayout.LayoutParams(full, 0, 1);
        middle.topMargin = dp(14);
        v.addView(scroll, middle);
        talk = null;
        if (n.canTalk) {
            FrameLayout f = new FrameLayout(this);
            ImageView icon = new ImageView(this);
            icon.setImageResource(R.drawable.ic_walkie);
            icon.setColorFilter(DARK);
            f.addView(icon, new FrameLayout.LayoutParams(dp(64), dp(64), Gravity.CENTER));
            f.setBackground(box(LIME, 90));
            f.setContentDescription("Hold to reply");
            f.setFocusable(true);
            f.setAccessibilityDelegate(new Button());
            f.setOnTouchListener((x, e) -> touch(e));
            // a screen reader can't hold: one double tap starts, the next one sends
            f.setOnClickListener(x -> {
                if (!getSystemService(AccessibilityManager.class).isTouchExplorationEnabled()) return;
                if (rec == null) down();
                else up(false);
            });
            talk = f;
            v.addView(talk, size(dp(164), dp(164), 12));
            label = text("Hold to reply", 18, 0xffffffff, true);
            v.addView(label, size(full, wrap, 8));
            urgentButton = button("Mark urgent", BG, RED, () -> {
                urgent = !urgent;
                paintUrgent();
            });
            urgentButton.setTextSize(13);
            urgentButton.setMinHeight(dp(36));
            paintUrgent();
            v.addView(urgentButton, size(wrap, wrap, 6));
        }
        LinearLayout low = new LinearLayout(this);
        low.setGravity(Gravity.CENTER);
        low.addView(button("Dismiss", SOFT, TEXT, () -> {
            touched();
            finishAndRemoveTask();
        }));
        LinearLayout.LayoutParams second = new LinearLayout.LayoutParams(wrap, wrap);
        second.leftMargin = dp(12);
        low.addView(button("Open Llamble", SOFT, TEXT, this::openApp), second);
        v.addView(low, size(full, wrap, 16));
        setContentView(v);
        refresh();
    }

    private void paintUrgent() {
        GradientDrawable g = box(urgent ? RED : BG, 10);
        g.setStroke(dp(1), RED);
        urgentButton.setBackground(g);
        urgentButton.setTextColor(urgent ? 0xffffffff : RED);
        urgentButton.setText(urgent ? "Urgent: gets through if they allow it" : "Mark urgent");
    }

    private void openApp() {
        touched();
        Runnable go = () -> {
            startActivity(new Intent(this, MainActivity.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP).putExtra("open_walkie", n.channel));
            finishAndRemoveTask();
        };
        if (!locked()) {
            go.run();
            return;
        }
        getSystemService(KeyguardManager.class).requestDismissKeyguard(this, new KeyguardManager.KeyguardDismissCallback() {
            @Override
            public void onDismissSucceeded() {
                go.run();
            }
        });
    }

    /** What was said, and who has this screen open. Asked again every few seconds. */
    private void load() {
        ui.removeCallbacks(again);
        Walkie.Note it = n;
        boolean open = showing;
        Walkie.bg(() -> {
            String body = Walkie.get(getApplicationContext(), "/api/talk/walkie/" + Uri.encode(it.channel) + "?open=" + open);
            ui.post(() -> {
                if (isDestroyed() || it.channel == null || !it.channel.equals(n.channel)) return;
                if (body != null) read(body);
                if (showing) {
                    ui.removeCallbacks(again);
                    ui.postDelayed(again, AGAIN_MS);
                }
            });
        });
    }

    private void read(String body) {
        try {
            JSONObject d = new JSONObject(body);
            String me = d.optString("me");
            there = d.getJSONArray("here").length() > 0;
            String heard = d.getJSONArray("heard").toString();
            JSONArray h = d.getJSONArray("history");
            lines.clear();
            for (int i = 0; i < h.length(); i++) {
                JSONObject m = h.getJSONObject(i), a = m.getJSONObject("author");
                JSONArray files = m.optJSONArray("attachments");
                if (files == null || files.length() == 0) continue;
                Line l = new Line();
                l.id = m.getString("id");
                l.file = files.getJSONObject(0).getString("id");
                l.theirs = !a.optString("id").equals(me);
                l.who = l.theirs ? a.optString("display_name", n.title) : "You";
                l.at = m.optLong("created_at");
                l.ms = m.optJSONObject("voice") == null ? 0 : m.getJSONObject("voice").optLong("duration_ms");
                l.fresh = l.theirs && !heard.contains("\"" + l.id + "\"");
                lines.add(l);
            }
            refresh();
        } catch (Exception ignored) {
            // an older server: the one that came in is still there to play
        }
    }

    private void rows() {
        if (list == null) return;
        list.removeAllViews();
        List<Line> shown = new ArrayList<>();
        // on the lock screen: only what that person said to you, nothing of yours
        for (Line l : lines) if (l.theirs || !locked()) shown.add(l);
        boolean has = false;
        for (Line l : shown) has |= l.id.equals(n.id);
        if (!has) shown.add(current());
        for (Line l : shown) {
            LinearLayout row = new LinearLayout(this);
            row.setGravity(Gravity.CENTER_VERTICAL);
            row.setPadding(0, dp(7), 0, dp(7));
            boolean on = Walkie.playing != null && l.id.equals(Walkie.playing.id);
            TextView play = text(on ? "\u25a0" : "\u25b6", 16, l.fresh ? DARK : TEXT, true);
            play.setBackground(box(l.fresh ? LIME : SOFT, 10));
            row.addView(play, new LinearLayout.LayoutParams(dp(44), dp(44)));
            String when = l.at == 0 ? "" : "  " + android.text.format.DateFormat.getTimeFormat(this).format(new Date(l.at)) + " \u00b7 " + String.format(Locale.US, "%d:%02d", l.ms / 60000, l.ms / 1000 % 60);
            TextView who = text(l.who + when, 15, TEXT, false);
            who.setGravity(Gravity.START);
            LinearLayout.LayoutParams grow = new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1);
            grow.leftMargin = dp(12);
            row.addView(who, grow);
            if (l.fresh) row.addView(text("NEW", 11, LIME, true));
            row.setContentDescription((on ? "Stop " : "Play ") + l.who + when);
            row.setAccessibilityDelegate(new Button());
            row.setOnClickListener(x -> {
                if (Walkie.playing != null && l.id.equals(Walkie.playing.id)) Walkie.stop(getApplicationContext());
                else hear(l);
            });
            list.addView(row);
            View line = new View(this);
            line.setBackgroundColor(LINE);
            list.addView(line, new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, dp(1)));
        }
        scroll.post(() -> scroll.fullScroll(View.FOCUS_DOWN));
    }

    /** Someone is here: an urgent one needn't ring. */
    private void touched() {
        n.touched = true;
        if (Walkie.playing != null) Walkie.playing.touched = true;
        getSystemService(android.app.NotificationManager.class).cancel(n.tag, 1);
    }

    private void hear(Line l) {
        touched();
        Walkie.Note it = new Walkie.Note();
        it.id = l.id;
        it.file = l.file;
        it.channel = n.channel;
        it.tag = n.tag;
        it.title = n.title;
        it.volume = n.volume;
        it.through = n.through;
        it.urgent = l.id.equals(n.id) && n.urgent;
        it.canTalk = n.canTalk;
        it.maxSecs = n.maxSecs;
        it.touched = true;
        note = "Getting it\u2026";
        refresh();
        Walkie.bg(() -> {
            File f = Walkie.fetch(getApplicationContext(), it);
            ui.post(() -> {
                if (isDestroyed() || !it.channel.equals(n.channel)) return;
                if (f == null || !Walkie.play(getApplicationContext(), it, false)) {
                    note = "Couldn't get it. It's in Llamble's Inbox";
                    refresh();
                    return;
                }
                note = null;
                l.fresh = false;
                refresh();
                if (l.theirs) Walkie.bg(() -> Walkie.state(getApplicationContext(), it, "heard", false));
            });
        });
    }

    private void refresh() {
        // someone else starts talking: show who it is
        if (Walkie.playing != null && rec == null && Walkie.playing.channel != null && !Walkie.playing.channel.equals(n.channel)) {
            n = Walkie.playing;
            lines.clear();
            there = false;
            note = null;
            build();
            load();
            return;
        }
        if (rec == null) {
            status.setTextColor(GREEN);
            status.setText(note != null ? note : Walkie.playing != null ? "Talking to you over Walkie" : there ? "Has Walkie open \u00b7 can answer now" : "Walkie");
        }
        rows();
    }

    // ------------------------------------------------------------ answering

    private boolean touch(MotionEvent e) {
        switch (e.getActionMasked()) {
            case MotionEvent.ACTION_DOWN:
                x0 = e.getRawX();
                y0 = e.getRawY();
                down();
                break;
            case MotionEvent.ACTION_MOVE:
                boolean a = Math.hypot(e.getRawX() - x0, e.getRawY() - y0) > dp(140);
                if (rec != null && a != away) {
                    away = a;
                    talk.setBackground(box(a ? SOFT : GREEN, 90));
                    status.setText(a ? "Let go to throw it away" : "Talk now");
                    status.setTextColor(a ? RED : GREEN);
                }
                break;
            case MotionEvent.ACTION_UP:
                up(away);
                break;
            case MotionEvent.ACTION_CANCEL:
                up(true);
                break;
        }
        return true;
    }

    private void down() {
        if (rec != null) return;
        touched();
        away = false;
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            if (locked()) status.setText("Unlock the phone once to allow the microphone");
            requestPermissions(new String[]{Manifest.permission.RECORD_AUDIO}, 1);
            return;
        }
        Walkie.stop(getApplicationContext());
        try {
            mine = new File(getCacheDir(), "walkie-mine-" + System.currentTimeMillis() + ".m4a");
            rec = new MediaRecorder();
            rec.setAudioSource(MediaRecorder.AudioSource.VOICE_COMMUNICATION);
            rec.setOutputFormat(MediaRecorder.OutputFormat.MPEG_4);
            rec.setAudioEncoder(MediaRecorder.AudioEncoder.AAC);
            rec.setAudioSamplingRate(44100);
            rec.setAudioEncodingBitRate(96000);
            rec.setOutputFile(mine.getPath());
            rec.prepare();
            rec.start();
            started = SystemClock.elapsedRealtime();
            getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            talk.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS); // "you can talk now"
            talk.setBackground(box(GREEN, 90));
            label.setText("Let go to send");
            status.setTextColor(GREEN);
            status.setText("Talk now");
            ui.postDelayed(limit, n.maxSecs * 1000L);
        } catch (Exception e) {
            drop();
            status.setText("The microphone didn't open");
        }
    }

    private void up(boolean throwAway) {
        ui.removeCallbacks(limit);
        if (rec == null) return;
        long ms = SystemClock.elapsedRealtime() - started;
        boolean ok = !throwAway && ms >= 600;
        try {
            rec.stop();
        } catch (Exception e) {
            ok = false; // let go too fast: there's nothing in it
        }
        File f = mine;
        drop();
        talk.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY);
        if (!ok) {
            f.delete();
            status.setText(throwAway ? "Thrown away" : "Hold it while you talk");
            return;
        }
        status.setText("Sending\u2026");
        String channel = n.channel;
        boolean now = urgent;
        urgent = false;
        paintUrgent();
        Walkie.bg(() -> {
            String said = Walkie.say(getApplicationContext(), channel, f, ms, now);
            f.delete();
            ui.post(() -> {
                if (isDestroyed() || rec != null) return;
                status.setText(said);
                load();
            });
        });
    }

    private void drop() {
        if (rec != null) rec.release();
        rec = null;
        away = false;
        getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        status.setTextColor(GREEN);
        if (talk != null) {
            talk.setBackground(box(LIME, 90));
            label.setText("Hold to reply");
        }
    }

    /** Once this screen is really in front, the small notice behind it isn't needed. An urgent
     *  one keeps ringing until it's touched. */
    @Override
    public void onWindowFocusChanged(boolean focus) {
        super.onWindowFocusChanged(focus);
        ui.removeCallbacks(quiet);
        if (focus && n != null && !n.urgent) ui.postDelayed(quiet, 4000);
    }

    private final Runnable quiet = () -> getSystemService(android.app.NotificationManager.class).cancel(n.tag, 1);

    @Override
    protected void onResume() {
        super.onResume();
        showing = true;
        Walkie.changed = this::refresh;
        refresh();
        load();
    }

    @Override
    protected void onPause() {
        super.onPause();
        showing = false;
        ui.removeCallbacks(again);
        Walkie.changed = null;
        if (rec != null) up(true); // never recording while this page isn't showing
    }
}
