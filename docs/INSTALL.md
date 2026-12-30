# Install a Llamble server

Llamble's server is one container with everything inside it: the server, the web app, the voice and video server, and the optional AI. Pick the guide that matches your machine:

- [Any Linux machine with Docker](#any-linux-machine-docker-compose) (Debian, Ubuntu, Fedora and others)
- [Unraid](#unraid)
- [Proxmox VE](#proxmox-ve)
- TrueNAS SCALE: see [the README](../README.md#deploy-on-truenas-scale-install-via-yaml) (paste `deploy/truenas-compose.yaml`)
- Windows PC: download `LlambleServer-Setup.exe` from the [latest release](https://github.com/eEPlanet/Llamble/releases/latest)

All of them end the same way: [first start](#first-start), then [updates](#updates).

## What you need

- A 64-bit **x86** machine (Intel or AMD). ARM (Raspberry Pi, Apple Silicon Linux VMs) isn't built yet.
- **2 GB of memory** for chat, voice and video. The AI bot needs more (the setup page shows each model's size and memory), and it's optional.
- **A few GB of disk** for the image, plus your uploads and any AI models (a small model is 1 to 5 GB).
- These ports free on the machine: **8090** (the app at home), **7881/tcp** and **7882/udp** (voice and video), and **8443** if you'll use remote access. 8090 and 8443 can be moved to other numbers (if you move 8443, also set `LLAMBLE_HTTPS_HOST_PORT` to the new number, so the router steps in Remote Access show it). If the container uses the machine's own network (host networking), set `LLAMBLE_HTTPS_PORT` to move 8443 instead. **7881 and 7882 can't**, because calls are told to use exactly those.
- A **fixed address** on your home network for the machine (a DHCP reservation in your router), so phones and PCs keep finding it.

---

## Any Linux machine (docker compose)

1. Install Docker with the compose plugin if you don't have it. Docker's own one-line installer works on Debian, Ubuntu and Fedora:
   ```sh
   curl -fsSL https://get.docker.com | sudo sh
   ```
   Check it with `docker compose version`.
2. Make a folder and put the compose file in it:
   ```sh
   mkdir -p ~/llamble && cd ~/llamble
   curl -fsSLo docker-compose.yml https://raw.githubusercontent.com/eEPlanet/Llamble/main/deploy/docker-compose.yml
   ```
   (Or copy [deploy/docker-compose.yml](../deploy/docker-compose.yml) by hand. It has nothing you must fill in.)
3. Start it:
   ```sh
   sudo docker compose up -d
   ```
   The first start downloads the image (a few GB) and takes a few minutes.
4. If the machine runs a firewall (`ufw`, `firewalld`), open the ports:
   ```sh
   sudo ufw allow 8090/tcp && sudo ufw allow 7881/tcp && sudo ufw allow 7882/udp && sudo ufw allow 8443/tcp
   ```
5. Go to [First start](#first-start).

**Where the data is:** by default in a Docker volume called `llamble_llamble-data` (`docker volume inspect llamble_llamble-data` shows the folder). To keep it in a folder of your own, for example on a ZFS dataset or a backed-up disk, the compose file shows how: make the folder, give it to user **568** (the container runs as that user, not as root), and swap the volume line:
```sh
sudo mkdir -p /srv/llamble && sudo chown 568:568 /srv/llamble
```
```yaml
    volumes:
      - /srv/llamble:/data
```

**Graphics for pictures and voices (optional):** uncomment the `devices: /dev/dri` lines. If Llamble's Settings → AI Model says it can't use the graphics, the container also needs the machine's `render` group. Find its number with `getent group render | cut -d: -f3` and add it under the service:
```yaml
    group_add:
      - "993"   # the number that command printed
```

---

## Unraid

Two ways. The Docker page way needs no plugins; the compose way is the same file as on any Linux machine.

### Way 1: Unraid's Docker page (no plugins)

1. **Docker** tab → **Add Container**. Turn on **Advanced View** (top right).
2. Fill in:
   | Field | Value |
   |---|---|
   | Name | `llamble` |
   | Repository | `ghcr.io/eeplanet/llamble:latest` |
   | Network Type | `Bridge` (not br0: with its own address the port settings below are ignored) |
   | WebUI | `http://[IP]:[PORT:8080]/` |
3. Add the ports and the folder with **Add another Path, Port, Variable, Label or Device**:
   | Config Type | Name | Container | Host |
   |---|---|---|---|
   | Port (TCP) | App | `8080` | `8090` |
   | Port (TCP) | Remote access | `8443` | `8443` |
   | Port (TCP) | Voice TCP | `7881` | `7881` |
   | Port (UDP) | Voice UDP | `7882` | `7882` |
   | Path | Data | `/data` | `/mnt/user/appdata/llamble` |
   | Device (optional) | Graphics | `/dev/dri` | `/dev/dri` |
4. Before pressing **Apply**, give the data folder to the container's user (it runs as user 568, not root). In Unraid's terminal (the `>_` icon at the top):
   ```sh
   mkdir -p /mnt/user/appdata/llamble && chown 568:568 /mnt/user/appdata/llamble
   ```
5. **Apply**. Unraid downloads the image (a few GB) and starts it. Go to [First start](#first-start).

### Way 2: docker compose (Compose Manager plugin)

1. **Apps** tab → search for **Compose Manager** (or **Compose Manager Plus**) → install.
2. **Docker** tab → **Compose** section → **Add New Stack**, name it `llamble`.
3. Click the gear → **Edit Stack** → **Compose File**, and paste [deploy/docker-compose.yml](../deploy/docker-compose.yml). Swap the volume line for the appdata folder:
   ```yaml
       volumes:
         - /mnt/user/appdata/llamble:/data
   ```
   and run `mkdir -p /mnt/user/appdata/llamble && chown 568:568 /mnt/user/appdata/llamble` in the terminal first.
4. **Compose Up**. Go to [First start](#first-start).

**Unraid notes**
- Keep `appdata` on a pool (cache) disk, not only on the array: Llamble's database writes small changes all the time, and the array is slow at that and keeps disks spinning. In **Shares → appdata**, set Primary storage to your cache pool and Secondary to none.
- Unraid's own web page uses ports 80 and 443, which is why Llamble's remote access uses **8443** on the host. Your router forwards outside port 443 to Unraid's 8443 (Llamble's Settings → Remote Access shows the steps).
- **Backups:** the Appdata Backup plugin can back up `/mnt/user/appdata/llamble`. Stop Llamble during the backup (the plugin does this by default) so the database is copied whole.

---

## Proxmox VE

Run Llamble in a small **virtual machine** with Docker. Proxmox's own documentation recommends running Docker images in a VM rather than in a container, and Docker inside unprivileged LXC containers keeps breaking with updates (for example the `ip_unprivileged_port_start ... permission denied` error in late 2025).

### Recommended: a Debian VM

1. Download the Debian 13 netinst ISO to your Proxmox storage (**local → ISO Images → Download from URL**).
2. **Create VM**:
   - OS: the Debian ISO. System: defaults (q35 is fine).
   - Disk: **32 GB** or more (more if you'll use the AI; models are big). Tick **Discard** on SSD storage.
   - CPU: **2 cores** or more, type `host`.
   - Memory: **4096 MB** (8192 or more for the AI bot).
   - Network: `vmbr0`, VirtIO. The VM gets its own address on your home network.
3. Install Debian (no desktop needed: untick "Debian desktop environment", tick "SSH server").
4. In your router, reserve the VM's address so it doesn't change.
5. Log in to the VM and follow [Any Linux machine](#any-linux-machine-docker-compose) from step 1.

The VM's address is Llamble's address: forward your router's ports to the **VM**, not to the Proxmox host.

**Graphics (optional):** pictures and voices can use an Intel or AMD graphics chip only if you pass it through to the VM (PCI passthrough). Without it they run on the processor, which works but is slow. Chat, voice and video don't need graphics.

### If you prefer an LXC container

It works, but the Docker-in-LXC setup is fragile and Llamble can't help much when it breaks:
- Debian 13 template, **unprivileged**, with **Options → Features → nesting** and **keyctl** ticked.
- Same sizes as the VM above.
- Inside it, follow [Any Linux machine](#any-linux-machine-docker-compose).
- If `docker compose up` fails with `ip_unprivileged_port_start ... permission denied`, that's the Docker/AppArmor issue above, not Llamble. The quickest way out is the VM.

---

## First start

1. On a PC or phone **on the same home network**, open **`http://THE-MACHINE-IP:8090`** in a browser, or type that address in the Llamble app. Use the **IP address** (like `192.168.1.20`), not a name like `unraid.local` or a reverse proxy: Llamble learns the address that voice and video calls use from the first time someone connects by IP. If you got it wrong, fix it in **Settings → Settings & Updates → Server's home-network address**.
2. The setup page asks for your **account** (you're the owner; setup locks once it exists) and a **first server name** (optional), then shows your recovery code. After that, pick one:
   - **Walk me through it**: six short pages (who it's for, features, who can get in, away from home, backups, AI bot). What you leave for later waits on your Home page.
   - **Advanced setup**: straight to all the settings.

   You can run the walkthrough again from Settings → Settings & Updates.
   For safety, setup stays open for 10 minutes after the server starts. If the page says setup closed, restart Llamble (`sudo docker compose restart`, or Restart on Unraid's Docker page or in TrueNAS Apps) and open the page again.
3. Invite people from inside the app (the server's menu → **Invite People**). Accounts are invite-only.
4. For people outside your home: **Settings → Remote Access**. It walks you through either forwarding ports on your router (with a free DuckDNS name if you have no domain) or using your own relay on a small VPS so your home address stays hidden.
5. Games and apps are off until this instance is linked to a Llamble account. To link it: **Settings → Features → Link account** (a free account at the Llamble Store; the store checks and signs every game). Then add games from **Home → Play → Get games**.

Apps: Windows (`Llamble-Setup.exe`) and Android (`Llamble.apk`) are on the [latest release](https://github.com/eEPlanet/Llamble/releases/latest). Any browser works too, with one catch: browsers only allow the microphone and camera on a secure (`https://`) address. So at home over `http://THE-MACHINE-IP:8090`, chat works in a browser but **voice and video need the Windows or Android app**, or the `https://` address once Remote Access is on.

## Updates

Llamble has two channels (details in [RELEASES.md](RELEASES.md)):
- **`:latest`** (also `:stable`): the stable release. The compose file and the TrueNAS YAML use this. The Windows and Android apps follow the same stable releases.
- **`:edge`**: every test build, the day it's made. Only for people who agreed to test. The Windows and Android apps of everyone on an edge server follow it to the same test build by themselves.

To update:
- **docker compose** (Linux, Proxmox, Unraid with Compose Manager): in the folder with the compose file,
  ```sh
  sudo docker compose pull && sudo docker compose up -d
  ```
- **Unraid's Docker page:** **Check for Updates**, then **apply update** on Llamble.
- **TrueNAS:** Apps → Llamble → **Update**.

Your accounts, chats, files and models stay. Everyone reconnects by themselves within a few seconds.

Don't go back to an older version over the same data: newer versions may have changed the database. Restore a backup instead.

## Backups

**Settings → Backups** (Master Admin) backs up the whole instance while it runs: accounts, messages, files, settings, apps, games and the instance's own key. AI models and voices are left out, because they download again by themselves.

- Turn on **Back up by itself**, and add at least one place that isn't this machine: a shared folder on a PC or NAS, a server with SFTP, or cloud storage (Backblaze B2, Cloudflare R2, Wasabi, Amazon S3 and others that work the same way).
- Backups are locked with a **backup password** before they leave the machine. Save it somewhere else: without it nobody can open them.
- **Download** gives you one locked file to keep. It's a tar inside an [age](https://age-encryption.org) file, so it can also be opened without Llamble: `age -d "Llamble backup.llamble-backup" | tar x`. The places are ordinary [restic](https://restic.net) repositories.
- **Restore** goes back to a backup. How things were is backed up first, so you can undo it.

On a new install, the first page can **restore from a backup** (a file or a place).

### Move to another machine

1. Install Llamble in the new place, the same version or newer, and open it.
2. On the old one, open **Settings → Backups → Move this instance**. It shows its address and a move code.
3. On the new one, choose **Move an instance here** and type those in. The old one keeps working while files are copied, and closes for a moment for the last changes. Everyone stays signed in.
4. Send your router's ports to the new machine. The new instance lists them.

The old copy then only says where the instance went. Its data stays where it is until you delete it.

### Copying the files yourself

Everything is in `/data` inside the container (the volume or folder above). Stop Llamble (`docker compose stop`), copy the whole folder, and start it again (`docker compose start`). Snapshots of a ZFS dataset or a Proxmox VM backup work too.

## Something wrong?

See [TROUBLESHOOTING.md](TROUBLESHOOTING.md), and `docker compose logs --tail 100 llamble` for what the server says. Report problems at [github.com/eEPlanet/Llamble/issues](https://github.com/eEPlanet/Llamble/issues).
