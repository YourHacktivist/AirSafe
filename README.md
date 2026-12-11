<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/banner-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="docs/banner-light.png">
    <img src="docs/banner-light.png" width="100%" alt="AirSafe: stay safe in your Airbnb rental">
  </picture>
</p>

<p align="center"><strong>Stay safe in your Airbnb rental.</strong></p>

<p align="center">A project of <a href="https://sentry-agency.com"><img src="docs/sentry-mask.png" height="20" alt="" align="absmiddle">&nbsp;Sentry</a></p>

AirSafe looks for hidden cameras and Bluetooth trackers when you arrive in a rental. It runs from a laptop, needs no administrator rights and does not depend on nmap. Each device found on the local network, over Bluetooth Low Energy or among nearby Wi-Fi networks gets a verdict, a probable kind and the findings that led to it.

The project is aimed at people with no knowledge of cybersecurity and gives them a tool that is easy to pick up. The scan starts from a single button and needs no configuration. Each verdict comes with a plain-language explanation of what was found, and a checklist guides the visual inspection of the rental.

AirSafe is a project of [Sentry](https://sentry-agency.com), a French agency that maps the digital footprint of individuals and companies and helps businesses integrate artificial intelligence. The app's design follows the Sentry website.

## How it works

The local network scan reads the system neighbour table, then sweeps the subnet with ARP on Windows or a UDP poke elsewhere. It listens for mDNS, SSDP and ONVIF WS-Discovery answers, fetches the UPnP description each device announces, and probes 26 common camera and service ports over TCP (46 with the deep port scan option), reading HTTP and RTSP answers and FTP, SSH or Telnet banners. Vendor names come from the IEEE OUI registries, which are compressed into the executable.

The Bluetooth scan decodes manufacturer data, service UUIDs and Matter advertisements. It recognises AirTag and other Find My accessories, Tile, Samsung SmartTag, Chipolo, Pebblebee, Google Find Hub (formerly Find My Device) tags and trackers that use the IETF DULT format. For Find My, SmartTag, Chipolo, Google and DULT trackers, it also tells whether the tracker is away from its owner.

The Wi-Fi scan lists nearby access points and flags the setup networks that many cheap cameras broadcast, such as `IPC-…`, `MV…` or `robot_…`.

Every observation is matched against `src-tauri/data/signatures.json`, plus a few built-in checks for the network gateway, private MAC addresses, an answering RTSP port and connected or open Wi-Fi networks. By default a strong signal adds 60 points, a medium one 30 and a weak one 10, and a reassuring one removes 40. Some rules set their own weight, for example a phone or TV maker's MAC prefix removes 20 and an Apple proximity advertisement removes 30. The total is kept between 0 and 100. A device with 60 points or more is marked Suspicious when its probable kind is a camera or a tracker. Any other device with 25 points or more is marked To check. Each rule carries a bilingual explanation (French and English) that the app shows next to the verdict.

AirSafe only detects devices that emit something on the network, over Bluetooth or as a Wi-Fi access point. A camera that records to an SD card without any network connection, or one that uses a mobile data link, will not show up. The scan complements a visual inspection of the rooms.

## Platforms

The packages for each system are on the [releases page](https://github.com/YourHacktivist/AirSafe/releases/latest).

| System | Packages | Notes |
| --- | --- | --- |
| Windows 10 and 11 | Setup (NSIS, per user) and Portable exe | Uses WebView2, already present on current systems. The portable build keeps its data in an `AirSafe-data` folder next to the executable. |
| Linux | deb, rpm, AppImage | Needs WebKitGTK 4.1, BlueZ for Bluetooth and NetworkManager (`nmcli`) for Wi-Fi. |
| macOS 11 and later | dmg (universal from CI) | Asks for Bluetooth access when the app starts and for local network access on the first scan. Wi-Fi scanning is not available. Built by CI, not yet tested on hardware. |

## Building

You need Node.js 22.12 or later and a stable Rust toolchain, version 1.85 or later. On Linux, install a C toolchain and the WebKitGTK and D-Bus headers first:

```sh
sudo apt install build-essential pkg-config libwebkit2gtk-4.1-dev libdbus-1-dev librsvg2-dev patchelf
```

Then install the dependencies and start the app in development mode:

```sh
npm ci
npm run tauri dev
```

`npm run release` builds the Windows installer and the portable executable into `release/`. On Linux, `scripts/release.sh` builds the deb, rpm and AppImage into `release/`. On macOS it builds a dmg for the architecture of that Mac only. The universal dmg comes from CI, which passes `--target universal-apple-darwin`. The GitHub Actions workflow in `.github/workflows/build.yml` runs the checks, the Rust tests and the three builds.

`npm run data` rebuilds `src-tauri/data/oui.bin` and `bt.bin` from the copies in `data/raw` (Wireshark's export of the IEEE OUI registries and the Bluetooth SIG lists). It needs Python 3 available as `python`. Run `npm run data -- --download` to fetch fresh copies of the registries first.

`npm run brand` writes the logo to `src/assets/logo.svg` and renders `docs/banner.html` to the two banner images with a headless Chrome or Edge. The app icons come from the logo with `npx tauri icon src/assets/logo.svg`.

## Privacy

The scan only talks to devices on the local network, with one exception. For each device found, AirSafe asks the computer's DNS server for the name registered to its address (reverse DNS). That server is usually the router, which may forward the question to the internet provider, or a public resolver if the computer is set to use one. Apart from these lookups, AirSafe sends nothing to the internet.

Between sessions it keeps a few things in the WebView's local storage: the language and theme, the report options, the checklist ticks and the devices you marked as known, identified by their IP address, Bluetooth address or Wi-Fi BSSID. It writes a report to your Downloads folder only when you ask for one.

## Credits

The interface uses IBM Plex Sans, IBM Plex Mono and Cormorant Garamond, all under the SIL Open Font License 1.1 (see `src/assets/fonts/OFL.txt`).

## License

AirSafe is released under the GNU General Public License v3.0 (see `LICENSE`).
