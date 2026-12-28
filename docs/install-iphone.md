# Install AVPN on an iPhone by USB

You need a Windows PC or a Mac, a USB cable and an Apple ID. A free Apple ID is enough. It takes about 10 minutes the first time.

## 1. Prepare the computer

1. Download [AVPN.ipa](https://github.com/AdamMouddene/AVPN/releases/latest/download/AVPN.ipa).
2. Install [Sideloadly](https://sideloadly.io). On Windows it also needs iTunes and iCloud from Apple's website, not from the Microsoft Store; Sideloadly's page links to them.

## 2. Copy AVPN to the iPhone

1. Plug in the iPhone, unlock it and tap **Trust**.
2. Open Sideloadly and drag `AVPN.ipa` onto it.
3. Enter your Apple ID and press **Start**. Apple needs it to sign the app for your phone. Sideloadly is a separate program, not part of AVPN; if you prefer, create a second Apple ID just for this.

## 3. Allow it on the iPhone

1. **Settings → General → VPN & Device Management** → tap your Apple ID → **Trust**.
2. **Settings → Privacy & Security → Developer Mode** → turn it on → restart. The switch appears only after step 2.

## 4. First connection

Open AVPN, pick a country and press the power button. AVPN shows what to do, once per country:

- **European countries:** install the free app **Orbot** and enter the exit country code AVPN shows you.
- **Direct countries, such as Japan:** install the free app **OpenVPN Connect**, tap **Add** in AVPN and open the file with OpenVPN Connect. User name and password are both `vpn`.

## Good to know

- **Apple makes free installs expire after 7 days.** Plug in and press Start in Sideloadly again; your settings stay. Sideloadly can also renew it by itself while your computer is on: keep automatic refresh on when you install, let the Sideloadly Daemon start with the computer, and turn on Wi-Fi syncing for the iPhone in iTunes, Apple Devices or Finder. A paid Apple developer account makes it last a year.
- **Why the helper apps?** Apple lets an app run a VPN itself only with that paid account.
- To turn off a European country, tap Stop in Orbot. AVPN opens it for you.
