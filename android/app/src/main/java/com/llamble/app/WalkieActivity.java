package com.llamble.app;

import android.Manifest;
import android.app.Activity;
import android.app.KeyguardManager;
import android.content.pm.PackageManager;
import android.content.Intent;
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
import android.widget.LinearLayout;
import android.widget.TextView;

import java.io.File;

/**
 * Over the lock screen while someone talks to you over Walkie: who it is, Play or Stop, and a
 * button to hold and answer, without unlocking. It shows nothing else of Llamble. The
 * microphone is on only while the button is held and this page is showing.
 */
public class WalkieActivity extends Activity {
    private static final int BG = 0xff0f1626, SOFT = 0xff33415f, LIME = 0xffa6d052, DARK = 0xff14240c, TEXT = 0xffdce3ef, MUTED = 0xff93a1ba, GREEN = 0xff4cc38a, RED = 0xffef5b5f;
    private final Handler ui = new Handler(Looper.getMainLooper());
    private Walkie.Note n;
    private TextView status, talk, act;
    private MediaRecorder rec;
    private File mine;
    private long started;
    private boolean played, away;
    private float x0, y0;
    private final Runnable limit = () -> up(false);

    @Override
    protected void onCreate(Bundle b) {
        super.onCreate(b);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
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
        played = Walkie.playing != null;
        if (n.id == null) {
            finish();
            return;
        }
        build();
        if (i.getBooleanExtra("play", false)) hear();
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
        TextView t = text(s, 16, fg, true);
        t.setBackground(box(bg, 10));
        t.setMinHeight(dp(52));
        t.setPadding(dp(16), dp(10), dp(16), dp(10));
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

    private void build() {
        LinearLayout v = new LinearLayout(this);
        v.setOrientation(LinearLayout.VERTICAL);
        v.setGravity(Gravity.CENTER);
        v.setBackgroundColor(BG);
        v.setPadding(dp(24), dp(24), dp(24), dp(24));
        v.addView(text(n.title, 30, 0xffffffff, true));
        status = text("", 17, GREEN, true);
        status.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        v.addView(status);
        LinearLayout.LayoutParams wide = new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        wide.topMargin = dp(20);
        act = button("Play", LIME, DARK, () -> {
            if (Walkie.playing != null) Walkie.stop(getApplicationContext());
            else hear();
        });
        v.addView(act, wide);
        talk = null;
        if (n.canTalk) {
            talk = text("Hold to talk", 21, DARK, true);
            talk.setBackground(box(LIME, 110));
            talk.setAccessibilityDelegate(new Button());
            talk.setOnTouchListener((x, e) -> touch(e));
            // a screen reader can't hold: one double tap starts, the next one sends
            talk.setOnClickListener(x -> {
                if (!getSystemService(AccessibilityManager.class).isTouchExplorationEnabled()) return;
                if (rec == null) down();
                else up(false);
            });
            LinearLayout.LayoutParams p = new LinearLayout.LayoutParams(dp(200), dp(200));
            p.topMargin = dp(32);
            v.addView(talk, p);
            v.addView(text("Slide away to throw it out", 13, MUTED, false));
        }
        LinearLayout.LayoutParams low = new LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT);
        low.topMargin = dp(28);
        v.addView(button("Close", SOFT, TEXT, () -> {
            touched();
            finishAndRemoveTask();
        }), low);
        setContentView(v);
        refresh();
    }

    /** Someone is here: an urgent one needn't ring. */
    private void touched() {
        n.touched = true;
        if (Walkie.playing != null) Walkie.playing.touched = true;
        getSystemService(android.app.NotificationManager.class).cancel(n.tag, 1);
    }

    private void hear() {
        touched();
        status.setText("Getting it…");
        Walkie.Note it = n;
        Walkie.bg(() -> {
            File f = Walkie.fetch(getApplicationContext(), it);
            ui.post(() -> {
                if (isDestroyed() || it != n) return;
                if (f == null || !Walkie.play(getApplicationContext(), it, false)) {
                    status.setText("Couldn't get it. It's in Voicemail in Llamble");
                    return;
                }
                played = true;
                Walkie.bg(() -> Walkie.state(getApplicationContext(), it, "heard", false));
            });
        });
    }

    private void refresh() {
        boolean on = Walkie.playing != null;
        // the next one in line is someone else: show who's talking now
        if (on && rec == null && Walkie.playing.id != null && !Walkie.playing.id.equals(n.id)) {
            n = Walkie.playing;
            played = true;
            build();
            return;
        }
        if (on) played = true;
        act.setText(on ? "Stop" : played ? "Play again" : "Play");
        act.setBackground(box(on ? SOFT : LIME, 10));
        act.setTextColor(on ? TEXT : DARK);
        if (rec == null) status.setText(on ? "Talking to you" : played ? "Walkie" : "Walkie message. Tap Play to hear it");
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
                    talk.setBackground(box(a ? SOFT : GREEN, 110));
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
            if (getSystemService(KeyguardManager.class).isKeyguardLocked()) status.setText("Unlock the phone once to allow the microphone");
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
            talk.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS); // "you can talk now"
            talk.setBackground(box(GREEN, 110));
            talk.setText("Let go to send");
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
        status.setText("Sending…");
        String channel = n.channel;
        Walkie.bg(() -> {
            String said = Walkie.say(getApplicationContext(), channel, f, ms);
            f.delete();
            ui.post(() -> {
                if (!isDestroyed() && rec == null) status.setText(said);
            });
        });
    }

    private void drop() {
        if (rec != null) rec.release();
        rec = null;
        away = false;
        status.setTextColor(GREEN);
        if (talk != null) {
            talk.setBackground(box(LIME, 110));
            talk.setText("Hold to talk");
        }
    }

    @Override
    protected void onResume() {
        super.onResume();
        Walkie.changed = this::refresh;
        if (Walkie.playing != null) refresh();
    }

    @Override
    protected void onPause() {
        super.onPause();
        Walkie.changed = null;
        if (rec != null) up(true); // never recording while this page isn't showing
    }
}
