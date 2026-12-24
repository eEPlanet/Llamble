# Troubleshooting a Llamble server

Problems seen on real installs, how to tell which one you have, and how to fix it. Newest at the top of each section.

## Llamble won't start after an update

### The image can't be downloaded (DNS)
**What you see:** the app won't start after an update. TrueNAS says `Failed 'up' action for 'llamble' app`. Its log (`/var/log/app_lifecycle.log`) says `lookup ghcr.io on <your router>:53: ... i/o timeout`. Often every other app that updates at the same time fails the same way.

**What it means:** the NAS can't look up web addresses, so it can't download the new image. Nothing is wrong with Llamble.

**Check** (TrueNAS → System → Shell):
```
nslookup ghcr.io <your router's address>
ping -c 2 1.1.1.1
```
- Ping works, lookup fails: your DNS is down. Restart your DNS server (on the router, or the DNS app if it runs on this same NAS; if the NAS's own DNS app is stopped, nothing resolves).
- Both fail: the NAS is blocked or offline. Check your firewall's block lists first (next problem).

### The firewall banned the NAS as a "port scanner"
**What you see:** the same DNS failure as above, and your firewall's intrusion protection (for example CrowdSec on OPNsense) has a ban on the NAS's address, for a scenario like `pf-scan-multi_ports`.

**What it means:** when Llamble restarts, every phone and PC connected to it drops at once. The firewall has already forgotten those connections, so the NAS's last replies to them (from Llamble's port, such as 8443, to many different ports on the people's side) are blocked as "state violation" and logged. A burst of those looks like a port scan, so the NAS gets banned, and then it can't reach DNS.

**Fix it without allowlisting the NAS:**
1. Remove only that one ban (the decision for the NAS's address).
2. Add one firewall rule on the NAS's interface, at the **top** of its list: Block, TCP, source = the NAS's address (a single host, /32), source port = Llamble's HTTPS port (for example 8443), destination any, **logging off**. Description: "Llamble stray replies, no log". Apply.
   - These leftover replies were already being blocked; now they just aren't logged, so the scan detection doesn't count them. Live connections are matched before any rule, so Llamble keeps working.
3. Start Llamble again.

**Check it worked:** in the firewall's live log, filter on the NAS's address. Restart Llamble while a phone on cell data has it open. No new lines for the NAS's Llamble port means it's fixed; no new ban later means it stays fixed.

Since Llamble (version after Dec 6, 2026), apps wait a random few seconds before reconnecting after a restart, so this burst is much smaller.

### The image can't be downloaded ("unauthorized")
**What you see:** `Head "https://ghcr.io/v2/<owner>/llamble/manifests/latest": unauthorized`.

**What it means:** the image address in your install YAML is wrong or old (the image moved to `ghcr.io/eeplanet/llamble`), or the image isn't public. Update the image line in the YAML. Llamble's images are public; the NAS never needs to sign in to download them.

### Too many downloads at once
**What you see:** `toomanyrequests` in the app log.

**What it means:** the image registry limited how fast you download, usually when many apps update at once. Wait a few minutes and start the app again; update apps a few at a time.

## People can't reach Llamble from outside

### Times out from cell data, works at home
**Check, in order:**
1. The NAS answers on its HTTPS port inside the network (`https://<NAS address>:8443` gives a certificate error right away, not "refused" or spinning). If not, the install YAML is missing the port line.
2. The port forward: destination port is Llamble's port, and the **source port is any** (putting the port in the source box is the most common mistake).
3. Turn on logging for the WAN allow rule and watch the live log while a phone tries. Nothing arriving at all points to the forward, or your internet provider blocking the port.

### "http" and "not secure" when opening the NAS by its address
Expected. The secure address only works through your Llamble's domain name once its certificate exists.

### Voice and video won't start in a browser at home
**What you see:** "Voice and video need a secure (https://) connection in a browser" when joining a voice space, with Llamble open at `http://NAS_IP:8090`.

Browsers only let a page use the microphone and camera on a secure (https://) address, so chat works over `http://` but calls don't. Use the Windows or Android app (they're fine over `http://` at home), or turn on **Settings → Remote Access** and open the `https://` address it gives you in the browser.
