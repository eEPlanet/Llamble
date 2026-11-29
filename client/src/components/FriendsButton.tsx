// "Just friends": only your friends hear you, and you hear only them. A plain on/off button
// that sits with the mic and headphones everywhere you can talk (lit green when on).
import { setFriendsOnly, useVoice } from "../voice";
import { Icon } from "./common";

/** `call`: the round buttons in a room; otherwise the small one by your name. */
export function FriendsButton({ call }: { call?: boolean }) {
  const on = useVoice((s) => s.friendsOnly);
  const title = on
    ? "Just friends is on: only your friends hear you, and you hear only them (your screen and camera still go to everyone). Click to talk with everyone."
    : "Just friends: only your friends hear you, and you hear only them";
  return (
    <button
      className={call ? "call-btn" + (on ? " friends" : "") : "icon-btn" + (on ? " green" : "")}
      title={title}
      aria-label={on ? "Just friends: on" : "Just friends: off"}
      aria-pressed={on}
      onClick={() => setFriendsOnly(!on)}
    >
      <Icon name="usersHeart" size={call ? 22 : 18} />
    </button>
  );
}
