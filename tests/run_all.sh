#!/usr/bin/env bash
# Runs every server test suite against a fresh server each time. Usage: tests/run_all.sh [server-binary]
set -u
cd "$(dirname "$0")"; T=$(pwd)
BIN=$(realpath ${1:-$T/../server/target/debug/llamble-server})
python3 mock_llama.py >/dev/null 2>&1 & M1=$!
python3 mock_hf.py >/dev/null 2>&1 & M2=$!
python3 mock_namecheap_livekit.py >/dev/null 2>&1 & M3=$!
python3 mock_smtp.py >/dev/null 2>&1 & M4=$!
trap 'kill $M1 $M2 $M3 $M4 2>/dev/null; pkill -f fake_livekit.py; pkill -f fake_llama_server.py' EXIT
sleep 1
# lets the remote test check "I handle it myself" mode against a name that resolves
grep -q manual.llamble.test /etc/hosts 2>/dev/null || { [ -w /etc/hosts ] && echo "127.0.0.1 manual.llamble.test" >> /etc/hosts; }
FAIL=0
run() { # name, extra env..., -- test args...
  local name=$1; shift; local envs=(); while [ "$1" != "--" ]; do envs+=("$1"); shift; done; shift
  pkill -f llamble-server 2>/dev/null; pkill -f fake_livekit.py; sleep 0.8
  local D=$(mktemp -d)
  env LLAMBLE_SKIP_TUTORIAL=1 LLAMBLE_DATA=$D LLAMBLE_BIND=127.0.0.1:8099 LLAMBLE_ACME_STAGING=1 LLAMBLE_LIVEKIT_BIN=/nonexistent "${envs[@]}" "$BIN" >$D/log 2>&1 &
  local P=$!
  for _ in $(seq 1 60); do curl -sf -o /dev/null http://127.0.0.1:8099/api/info && break; sleep 0.25; done
  local INV=$(cat $D/ADMIN_INVITE.txt 2>/dev/null)
  local args=(); for a in "$@"; do a="${a//@INV@/$INV}"; args+=("${a//@DATA@/$D}"); done
  if timeout 240 python3 "${args[@]}" >$D/out 2>&1; then echo "PASS $name"; else echo "FAIL $name (see $D)"; tail -5 $D/out; FAIL=1; fi
  kill $P 2>/dev/null; wait $P 2>/dev/null
}
LK=(LIVEKIT_URL=ws://NASIP:7880 LIVEKIT_API_KEY=devkey LIVEKIT_API_SECRET=devsecretdevsecretdevsecretdevsecret)
run smoke "${LK[@]}" -- smoke.py http://127.0.0.1:8099 @INV@
run bot LLAMBLE_LLAMA_URL=http://127.0.0.1:8098 -- bot_test.py http://127.0.0.1:8099 @INV@
run setup FAKE_LLAMA_LOAD_SECS=4 LLAMBLE_HF_ENDPOINT=http://127.0.0.1:8097 LLAMBLE_LLAMA_BIN=$T/fake_llama_server.py -- setup_test.py http://127.0.0.1:8099
run gpu_pool LLAMBLE_LLAMA_URL=http://127.0.0.1:8098 -- gpu_pool_test.py http://127.0.0.1:8099
run remote "${LK[@]}" LLAMBLE_HTTPS_PORT=8453 LLAMBLE_HTTPS_HOST_PORT=8444 LLAMBLE_DDNS_ENDPOINT=http://127.0.0.1:8096 LLAMBLE_CLOUDFLARE_API=http://127.0.0.1:8096/client/v4 LLAMBLE_DUCKDNS_ENDPOINT=http://127.0.0.1:8096/duck LLAMBLE_IP_ECHO=http://127.0.0.1:8096/trace LIVEKIT_INTERNAL_URL=http://127.0.0.1:8095 -- remote_test.py http://127.0.0.1:8099 8453
run relay LLAMBLE_LIVEKIT_BIN=$T/fake_livekit.py FAKE_LK_OUT=/tmp/fake_lk.yaml -- relay_test.py http://127.0.0.1:8099 "$BIN"
run relay_other_port LLAMBLE_HTTPS_PORT=8453 LLAMBLE_LIVEKIT_BIN=$T/fake_livekit.py FAKE_LK_OUT=/tmp/fake_lk.yaml -- relay_test.py http://127.0.0.1:8099 "$BIN" 8453
# connect over the network address: relayed (localhost) visitors only get the per-account limit
LAN_IP=$(hostname -I 2>/dev/null | awk "{print \$1}")
run accounts -- accounts_test.py http://127.0.0.1:8099
run party_pages LLAMBLE_JANITOR_S=1 -- party_pages_test.py http://127.0.0.1:8099
run shows LLAMBLE_LIVEKIT_BIN=$T/fake_livekit.py FAKE_LK_OUT=/tmp/fake_lk2.yaml -- shows_test.py http://127.0.0.1:8099
run soundboard LLAMBLE_LIVEKIT_BIN=$T/fake_livekit.py FAKE_LK_OUT=/tmp/fake_lk3.yaml -- soundboard_test.py http://127.0.0.1:8099
IMP=$(mktemp -d); python3 -c "f=open('$IMP/unsloth_Qwen3-4B-Instruct-2507-GGUF_Qwen3-4B-Instruct-2507-Q4_K_M.gguf','wb'); f.write(b'GGUF'); f.truncate(60_000_000)"
run import LLAMBLE_IMPORT_DIR=$IMP LLAMBLE_LLAMA_BIN=$T/fake_llama_server.py -- import_test.py http://127.0.0.1:8099
run voicebot LLAMBLE_LIVEKIT_BIN=$T/fake_livekit.py FAKE_LK_OUT=/tmp/fake_lk4.yaml LLAMBLE_LLAMA_URL=http://127.0.0.1:8098 LLAMBLE_VOICE_MODELS_URL=http://127.0.0.1:8094 LLAMBLE_STT_BIN=$T/fake_stt.py LLAMBLE_TTS_BIN=$T/fake_tts.py FAKE_STT_MAP=/tmp/fake_stt_map.json -- voicebot_test.py http://127.0.0.1:8099
run images LLAMBLE_LLAMA_URL=http://127.0.0.1:8098 LLAMBLE_HF_ENDPOINT=http://127.0.0.1:8093 LLAMBLE_SD_BIN=$T/fake_sd.py -- images_test.py http://127.0.0.1:8099
run presence_race -- presence_race_test.py http://127.0.0.1:8099
run activity -- activity_test.py http://127.0.0.1:8099
run share -- share_test.py http://127.0.0.1:8099
run pushes -- pushes_test.py http://127.0.0.1:8099
run calls LLAMBLE_LIVEKIT_BIN=$T/fake_livekit.py FAKE_LK_OUT=/tmp/fake_lk5.yaml -- calls_test.py http://127.0.0.1:8099
run voice_chat LLAMBLE_LIVEKIT_BIN=$T/fake_livekit.py FAKE_LK_OUT=/tmp/fake_lk6.yaml -- voice_chat_test.py http://127.0.0.1:8099
run stay_in_call "${LK[@]}" LIVEKIT_INTERNAL_URL=http://127.0.0.1:8093 -- stay_in_call_test.py http://127.0.0.1:8099
run voicemsg -- voicemsg_test.py http://127.0.0.1:8099
run whatsnew -- whatsnew_test.py http://127.0.0.1:8099 @DATA@
run silence LLAMBLE_LIVEKIT_BIN=$T/fake_livekit.py FAKE_LK_OUT=/tmp/fake_lk6.yaml -- silence_test.py http://127.0.0.1:8099 @DATA@
run talk LLAMBLE_JANITOR_S=2 LLAMBLE_VOICEMAIL_KEEP_S=4 -- talk_test.py http://127.0.0.1:8099 @DATA@
run walkie LLAMBLE_JANITOR_S=2 -- walkie_test.py http://127.0.0.1:8099 @DATA@
run social -- social_test.py http://127.0.0.1:8099
run invites -- invites_test.py http://127.0.0.1:8099
run greeting LLAMBLE_VOICE_MODELS_URL=http://127.0.0.1:8094 LLAMBLE_STT_BIN=$T/fake_stt.py LLAMBLE_TTS_BIN=$T/fake_tts.py -- greeting_test.py http://127.0.0.1:8099
run discover -- discover_test.py http://127.0.0.1:8099
run status -- status_test.py http://127.0.0.1:8099
run watch "${LK[@]}" -- watch_test.py http://127.0.0.1:8099
run jellyfin -- jellyfin_test.py http://127.0.0.1:8099
run home -- home_test.py http://127.0.0.1:8099
run mentions -- mentions_test.py http://127.0.0.1:8099
run demo -- demo_test.py http://127.0.0.1:8099
run safety -- safety_test.py http://127.0.0.1:8099
run play LLAMBLE_PLAY=1 LLAMBLE_PLAY_SIGNUPS_PER_DAY=5 LLAMBLE_STORE_URL=http://127.0.0.1:8188 -- play_test.py http://127.0.0.1:8099
run setup-window LLAMBLE_SETUP_MINUTES=0 -- setup_window_test.py http://127.0.0.1:8099
run forum -- forum_test.py http://127.0.0.1:8099
run forum-read -- forum_read_test.py http://127.0.0.1:8099
run games LLAMBLE_GAME_ACCOUNT_SYNC_S=2 LLAMBLE_GAME_GRACE_MS=1500 LLAMBLE_GAME_BOT_PAUSE_MS=200 LLAMBLE_GAME_MATCH_PAUSE_MS=300 LLAMBLE_STORE_URL=http://127.0.0.1:8188 -- games_test.py http://127.0.0.1:8099
run licenses LLAMBLE_GAME_ACCOUNT_SYNC_S=2 LLAMBLE_GAME_GRACE_MS=1500 LLAMBLE_GAME_BOT_PAUSE_MS=200 LLAMBLE_STORE_URL=http://127.0.0.1:8188 -- licenses_test.py http://127.0.0.1:8099
run games_rt LLAMBLE_GAME_GRACE_MS=4000 LLAMBLE_GAME_IDLE_S=2 LLAMBLE_GAME_MINUTE_MS=4000 LLAMBLE_STORE_URL=http://127.0.0.1:8188 -- games_rt_test.py http://127.0.0.1:8099
run games_native LLAMBLE_STORE_URL=http://127.0.0.1:8188 -- games_native_test.py http://127.0.0.1:8099
run games_voice "${LK[@]}" LIVEKIT_INTERNAL_URL=http://127.0.0.1:8087 LLAMBLE_GAME_VOICE_MS=300 LLAMBLE_STORE_URL=http://127.0.0.1:8188 -- games_voice_test.py http://127.0.0.1:8099
run voice_kick "${LK[@]}" LIVEKIT_INTERNAL_URL=http://127.0.0.1:8087 -- voice_kick_test.py http://127.0.0.1:8099
run games_solo LLAMBLE_STORE_URL=http://127.0.0.1:8188 -- games_solo_test.py http://127.0.0.1:8099
run games_store_parts LLAMBLE_STORE_URL=http://127.0.0.1:8188 -- games_store_parts_test.py http://127.0.0.1:8099 @DATA@
run games_hosted LLAMBLE_GAME_HOST_PLATFORMS=linux-x64 LLAMBLE_GAME_TEST_NETWORK=1 LLAMBLE_GAME_GRACE_MS=3000 LLAMBLE_GAME_FORFEIT_MS=1500 LLAMBLE_STORE_URL=http://127.0.0.1:8188 -- games_hosted_test.py http://127.0.0.1:8099
run games_idle "${LK[@]}" LIVEKIT_INTERNAL_URL=http://127.0.0.1:8087 LLAMBLE_LOBBY_IDLE_MS=1500 LLAMBLE_LOBBY_STILL_MS=1500 LLAMBLE_STORE_URL=http://127.0.0.1:8188 -- games_idle_test.py http://127.0.0.1:8099
run games_lobby "${LK[@]}" LIVEKIT_INTERNAL_URL=http://127.0.0.1:8087 LLAMBLE_GAME_VOICE_MS=300 LLAMBLE_GAME_ROUND_PAUSE_MS=300 LLAMBLE_GAME_WARM_MS=1500 LLAMBLE_GAME_IDLE_S=1 LLAMBLE_STORE_URL=http://127.0.0.1:8188 -- games_lobby_test.py http://127.0.0.1:8099
run updates LLAMBLE_GAME_UPDATE_SOFT_S=0 LLAMBLE_GAME_UPDATE_TICK_MS=300 LLAMBLE_STORE_URL=http://127.0.0.1:8188 -- updates_test.py http://127.0.0.1:8099
run speech LLAMBLE_MING_BIN=$T/fake_ming.py FAKE_MING_RTF_FILE=/tmp/fake_ming_rtf FAKE_MING_LOG=/tmp/fake_ming.log FAKE_MING_NO_GPU=1 LLAMBLE_TTS_RECOVER_MS=4000 LLAMBLE_HF_ENDPOINT=http://127.0.0.1:8097 LLAMBLE_VOICE_MODELS_URL=http://127.0.0.1:8094 LLAMBLE_TTS_BIN=$T/fake_tts.py LLAMBLE_STORE_URL=http://127.0.0.1:8188 LLAMBLE_TTS_DAY_MS=6000 LLAMBLE_TTS_EXPIRE_POLL_MS=200 -- speech_test.py http://127.0.0.1:8099
run apps LLAMBLE_STORE_URL=http://127.0.0.1:8188 LLAMBLE_APP_PLACES_TICK_MS=500 LLAMBLE_APP_SEAT_DAY_MS=1500 -- apps_test.py http://127.0.0.1:8099
run app_lobbies LLAMBLE_STORE_URL=http://127.0.0.1:8188 LLAMBLE_APP_LOBBY_IDLE_MS=2000 "${LK[@]}" -- app_lobbies_test.py http://127.0.0.1:8099
run apps_idle LLAMBLE_STORE_URL=http://127.0.0.1:8188 LLAMBLE_APP_IDLE_S=2 LLAMBLE_APP_IDLE_TICK_MS=300 LLAMBLE_APP_HERE_MS=1500 -- apps_idle_test.py http://127.0.0.1:8099
run space_types LLAMBLE_STORE_URL=http://127.0.0.1:8188 -- space_types_test.py http://127.0.0.1:8099
run start_with LLAMBLE_STORE_URL=http://127.0.0.1:8188 -- start_with_test.py http://127.0.0.1:8099
run restricted "${LK[@]}" -- restricted_test.py http://127.0.0.1:8099
run firstsetup LLAMBLE_SKIP_TUTORIAL=0 LLAMBLE_STORE_URL=http://127.0.0.1:8188 -- firstsetup_test.py http://127.0.0.1:8099
run features "${LK[@]}" LIVEKIT_INTERNAL_URL=http://127.0.0.1:8087 LLAMBLE_GAME_VOICE_MS=300 LLAMBLE_STORE_URL=http://127.0.0.1:8188 -- features_test.py http://127.0.0.1:8099
run staff_log "${LK[@]}" -- staff_log_test.py http://127.0.0.1:8099 @DATA@
run duties "${LK[@]}" LLAMBLE_DUTIES_TICK_MS=100 -- duties_test.py http://127.0.0.1:8099 @DATA@
run town LLAMBLE_STORE_URL=http://127.0.0.1:8188 -- town_test.py http://127.0.0.1:8099
# Report a bug and Contact support against the real Llamble Store (its binary: LLAMBLE_STORE_BIN, from the Llamble-Store repo)
if [ -x "${LLAMBLE_STORE_BIN:-}" ]; then run bugs LLAMBLE_STORE_URL=http://127.0.0.1:8188 -- bugs_test.py http://127.0.0.1:8099 "$LLAMBLE_STORE_BIN"; run support LLAMBLE_SUPPORT_POLL_S=1 LLAMBLE_STORE_URL=http://127.0.0.1:8188 -- support_test.py http://127.0.0.1:8099 "$LLAMBLE_STORE_BIN" @DATA@; else echo "SKIP bugs and support (set LLAMBLE_STORE_BIN to the Llamble Store binary)"; fi
run stage "${LK[@]}" -- stage_test.py http://127.0.0.1:8099
run alarms -- alarms_test.py http://127.0.0.1:8099
NEWS_KEY=$(python3 -c "import base64;from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey as K;from cryptography.hazmat.primitives import serialization as s;print(base64.b64encode(K.from_private_bytes(bytes(range(32))).public_key().public_bytes(s.Encoding.Raw,s.PublicFormat.Raw)).decode())")
run news LLAMBLE_NEWS_TEST_KEY=$NEWS_KEY -- news_test.py http://127.0.0.1:8099
run news_store LLAMBLE_NEWS_TEST=1 LLAMBLE_VERSION=0.2.88 LLAMBLE_NEWS_FIRST_SECS=600 -- news_test.py http://127.0.0.1:8099 store
run login_guard LLAMBLE_BIND=0.0.0.0:8099 -- login_guard_test.py http://${LAN_IP:-127.0.0.1}:8099
# Backups start servers of their own, so the five parts run side by side (needs restic and rclone:
# LLAMBLE_RESTIC and LLAMBLE_RCLONE, or on the PATH)
pkill -f llamble-server 2>/dev/null
if [ -x "$(command -v "${LLAMBLE_RESTIC:-restic}")" ] && [ -x "$(command -v "${LLAMBLE_RCLONE:-rclone}")" ]; then
  B=$(mktemp -d); for p in local places setup move duty; do (LLAMBLE_BIN="$BIN" timeout 240 python3 backup_test.py $p >"$B/$p" 2>&1; echo $? >"$B/$p.rc") & J[${#J[@]}]=$!; done; wait "${J[@]}"
  for p in local places setup move duty; do if [ "$(cat "$B/$p.rc")" = 0 ]; then echo "PASS backup_$p"; else echo "FAIL backup_$p (see $B/$p)"; tail -5 "$B/$p"; FAIL=1; fi; done
else echo "SKIP backups (set LLAMBLE_RESTIC and LLAMBLE_RCLONE)"; fi
exit $FAIL
