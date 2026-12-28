# AVPN

A free VPN app with a glass design for **Windows**, **Mac** and **iPhone**. No account, no payment, no ads.

![AVPN connected to France](docs/screenshot.png)

## Download

| | File | What to do |
|---|---|---|
| **Windows 10/11** | [AVPN-Setup.exe](https://github.com/AdamMouddene/AVPN/releases/latest/download/AVPN-Setup.exe) | Double-click it. No administrator password needed. |
| **Mac** (macOS 11+) | [AVPN-Mac.dmg](https://github.com/AdamMouddene/AVPN/releases/latest/download/AVPN-Mac.dmg) | Open it and drag AVPN to Applications. |
| **iPhone** (iOS 16+) | [AVPN.ipa](https://github.com/AdamMouddene/AVPN/releases/latest/download/AVPN.ipa) | Install by USB: [step-by-step guide](docs/install-iphone.md). |

The apps are not signed with a paid certificate, so the first start shows a warning:

- **Windows:** "Windows protected your PC" → **More info** → **Run anyway**.
- **Mac:** open AVPN once, then **System Settings → Privacy & Security → Open Anyway**.

Then pick a country and press the power button. Closing the window while connected keeps the VPN on; use the AVPN icon near the clock to open it or quit.

## Locations

| | Browser only | Whole device |
|---|---|---|
| Countries | France, Germany, Netherlands, United Kingdom, Switzerland, Sweden, Italy, Poland, Austria | Japan, South Korea and others; the list changes daily |
| Available on | Windows, Mac | Windows |
| How | Three relays of the [Tor](https://www.torproject.org) network | One volunteer server of [VPN Gate](https://www.vpngate.net) |
| Covers | Browsers and apps that use the system proxy | Every app |
| Who can see what | No single relay knows both you and the site | The server knows your address and the sites you visit |

On iPhone both kinds cover every app. They run in the free apps Orbot and OpenVPN Connect, which AVPN sets up and controls.

AVPN says "protected" only after a request through the tunnel shows that your address changed. Tor exits are used only when at least two databases agree on their country.

## What it does not protect

- Do not use it for banking or anything sensitive. Turn it off for that.
- Whoever runs the last server can read plain `http://` pages. `https://` pages stay encrypted. Never ignore a certificate warning.
- VPN Gate servers all share one certificate, so in theory one volunteer could impersonate another. VPN Gate keeps connection logs.
- Browser only: other apps keep your real address, and video calls in the browser (WebRTC) can reveal it.
- Whole device: there is no kill switch. If the tunnel drops, traffic goes direct until it reconnects.
- Many sites show captchas or block shared addresses.

## Build it yourself

| Folder | What |
|---|---|
| `ui/` | The interface, shared by every app |
| `desktop/` | Windows and Mac app (Rust, Tauri) |
| `ios/` | iPhone app (Swift, one file, no Xcode project) |
| `phone/` | Server list code used by the iPhone app; can also be hosted as a web app |

- Windows: `desktop/build-installer.ps1`
- Mac: `cd desktop && npx @tauri-apps/cli@2 build`
- iPhone: `ios/build.sh` on a Mac with Xcode
- Tests: `cargo test --release` in `desktop/`, `node --test` in `phone/`

Every version is built and tested by GitHub Actions: [Windows](.github/workflows/build.yml), [Mac and iPhone](.github/workflows/apple.yml). The downloads above come from there.

Third-party parts and their licences: [THIRD-PARTY.md](THIRD-PARTY.md).
