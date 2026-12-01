package com.llamble.app;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;

/** A game lobby question answered on its notification (Join / Not now): the page acts on it
 *  (it's running: Llamble is in a call), without opening the app over whatever you're doing. */
public class AskAction extends BroadcastReceiver {
    @Override
    public void onReceive(Context c, Intent i) {
        String id = i.getStringExtra("id");
        if (id == null) return;
        Notify.cancel(c, "ask-" + id);
        Speak.stop();
        if (Bridge.current != null) Bridge.current.send("ask-answer", "id", id, "yes", i.getBooleanExtra("yes", false));
    }
}
