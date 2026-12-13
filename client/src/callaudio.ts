import { isAndroidApp } from "./android";

// Android app: voice is call sound, not media sound.
//
// The web view decides once, when it opens a sound output, whether that output plays as call
// sound (Android's "voice call" volume) or as media sound (the media volume). It picks call
// sound only while a microphone with voice processing is open. Calls used to connect first and
// open the mic after, and a muted, deafened or re-joined call might never open it, so other
// people's voices often came out as MEDIA sound: with the media volume down they were silent,
// whatever the call volume said (and the volume buttons, which change the call volume in a
// call, did nothing for them).
//
// So in the Android app a voice call or lobby voice holds the mic open from BEFORE it connects
// until it ends. Every voice that starts playing during it is then call sound. The mic is held
// even while muted (nothing is sent: muting stops sending, as before), the same as a phone call.
// Streams, videos and game sound that start outside a call stay media sound. Listen-only rooms
// (no permission to talk) don't open the mic, so they play as media sound.

const holders = new Set<string>();
let held: MediaStream | null = null;
let opening: Promise<void> | null = null;
let settings: MediaTrackConstraints = {};

function live() {
  return !!held && held.getAudioTracks().some((t) => t.readyState === "live");
}

function stop() {
  held?.getTracks().forEach((t) => t.stop());
  held = null;
}

/** `who` ("voice", "lobby") needs call sound; `mic` = the same mic settings the call will use, so
 *  the phone opens the mic once for both. Waits until the mic is open (or refused). */
export async function holdCallAudio(who: string, mic?: MediaTrackConstraints) {
  if (!isAndroidApp || !navigator.mediaDevices?.getUserMedia) return;
  holders.add(who);
  if (mic) settings = mic;
  if (live()) return;
  if (!opening) {
    opening = navigator.mediaDevices
      .getUserMedia({ audio: { ...settings, echoCancellation: settings.echoCancellation ?? true } })
      .then((s) => {
        if (holders.size) {
          stop();
          held = s;
        } else s.getTracks().forEach((t) => t.stop());
      })
      .catch(() => {}) // no mic permission: nothing we can do, sound stays media sound
      .finally(() => (opening = null));
  }
  await opening;
}

/** `who` no longer needs call sound; the mic closes when nobody does. */
export function releaseCallAudio(who: string) {
  holders.delete(who);
  if (!holders.size) stop();
}

/** The call's mic settings changed (echo cancellation and such): open the held mic again with
 *  them, before the call opens its new mic (the newest mic gets the sound on Android). */
export async function renewCallAudio(mic: MediaTrackConstraints) {
  if (!held) return;
  settings = mic;
  stop();
  if (holders.size) await holdCallAudio([...holders][0]);
}

/** for tests */
export function callAudioHeld() {
  return live();
}
