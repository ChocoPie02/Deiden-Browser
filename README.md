<div align="center">
  <img src="assets/logo.png" alt="Deiden Browser logo" width="120">
  <h1>Deiden Browser</h1>
  <p>
    The open source anti-detect browser for macOS, Windows and Linux.<br>
    Unlimited browser profiles, each with its own fingerprint, cookies and proxy.
  </p>
  <p>
    <a href="LICENSE"><img alt="License: AGPL-3.0" src="https://img.shields.io/badge/license-AGPL--3.0-blue"></a>
  </p>
  <p>
    <a href="#install">Install</a> ·
    <a href="#features">Features</a> ·
    <a href="#automation-and-ai-agents">Automation</a> ·
    <a href="#privacy">Privacy</a> ·
        <a href="#origin-and-credits">Credits</a>
  </p>
</div>

> [!IMPORTANT]
> **Deiden Browser is a fork and rebrand of [Donut Browser](https://github.com/donutbrowser/donutbrowser)**, created by its author and contributors and licensed under AGPL-3.0. Most of the code in this repository, the recordings and much of this README come from Donut Browser. Deiden is not affiliated with, endorsed by or supported by the Donut Browser project. Please report problems with Deiden here, not upstream. See [Origin and credits](#origin-and-credits) for what changed.

<p align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="public/clips/welcome-dark.webp">
  <img alt="The profile list of Deiden Browser. Five profiles start one after the other, and each row shows its status, its proxy location and its live traffic." src="public/clips/welcome-light.webp" width="100%">
</picture>
</p>

Websites link accounts that come from the same device, and then one ban can take all of them. In Deiden Browser, each account runs in its own profile, and each profile shows websites a different device. The fingerprints come from [Wayfern](https://wayfern.com), a Chromium fork that sets them in the engine, with no scripts on the page.

## Install

<!-- install-links-start -->
> **Note:** There are no pre-built Deiden releases yet, so build from source
> (see **Build from source** below). The links below go to the upstream Donut
> Browser releases. They install Donut Browser, not Deiden.

<details>
<summary>Upstream Donut Browser release links (reference only)</summary>

| OS | Package | x64 | ARM64 |
|---|---|---|---|
| macOS | DMG | | [Apple Silicon](https://github.com/donutbrowser/donutbrowser/releases/latest) |
| Windows | Installer | [setup.exe](https://github.com/donutbrowser/donutbrowser/releases/latest) | |
| Linux | deb / rpm / AppImage | [releases page](https://github.com/donutbrowser/donutbrowser/releases/latest) | |

</details>
<!-- install-links-end -->

## Build from source

```bash
git clone <your-fork-url> deiden-browser
cd deiden-browser
pnpm install
pnpm tauri build        # produces Deiden installers under src-tauri/target/release/bundle/
```

System dependencies on Debian/Ubuntu:

```bash
sudo apt install build-essential curl wget file libwebkit2gtk-4.1-dev \
     libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev \
     libglib2.0-dev libgtk-3-dev pkg-config
```

Package managers (Homebrew, apt/dnf repository, Nix) and nightly builds are not available for Deiden yet.

<details>
<summary>AppImage does not start</summary>

If the AppImage segfaults on launch, install libfuse2 (`sudo apt install libfuse2`, `yay -S libfuse2` or `sudo dnf install fuse-libs`), or run it without FUSE:

```bash
APPIMAGE_EXTRACT_AND_RUN=1 ./Donut_x.x.x_amd64.AppImage
```

If that gives an EGL display error, add `WEBKIT_DISABLE_DMABUF_RENDERER=1` or `GDK_BACKEND=x11` to the command. If it still fails, use the deb or rpm package.

</details>

<details>
<summary>Flatpak and Snap</summary>

Each is built from the deb and tested in its sandbox by the [Linux Packages](https://github.com/donutbrowser/donutbrowser/actions/workflows/linux-packages.yml) workflow.

```bash
flatpak install --user Donut_*_x86_64.flatpak
sudo snap install --dangerous Donut_*_amd64.snap
```

The Snap leaves the microphone, the camera and the keyring (used by profile import) disconnected until you run `sudo snap connect donutbrowser:audio-record`, `donutbrowser:camera` or `donutbrowser:password-manager-service`. The Flatpak cannot change the default browser, so select Deiden in your system settings.

</details>

<details>
<summary>Windows portable</summary>

The portable version keeps its profiles, logins and settings in the `data` folder next to `Deiden.exe`, and updates itself like the installed app. An update does not change `data`, `cache` or `logs`.

Portable copies of v0.35.5 and older cannot update themselves. To update one, quit Deiden and run this in PowerShell with the path of your portable folder:

```powershell
& ([scriptblock]::Create((irm https://raw.githubusercontent.com/donutbrowser/donutbrowser/main/scripts/update-portable.ps1))) -Path "D:\Deiden-Portable"
```

Or download [update-portable.ps1](scripts/update-portable.ps1), right-click it and select <kbd>Run with PowerShell</kbd>. It asks for the folder.

</details>

## Features

Each recording below shows the app itself.

<table>
<tr>
<td width="50%" valign="top">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="public/clips/crossOs-dark.webp">
  <img alt="The Create new profile dialog in Deiden Browser. The operating system of the fingerprint changes from macOS to Windows." src="public/clips/crossOs-light.webp" width="100%">
</picture>
<br>
<b>A fingerprint for each profile</b>
<br>
Each profile shows websites a different device. A profile can report macOS, Windows or Linux on any computer.
</td>
<td width="50%" valign="top">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="public/clips/vpn-dark.webp">
  <img alt="A profile row in Deiden Browser. The network picker opens, a search finds a WireGuard VPN named Zurich, and the profile gets it." src="public/clips/vpn-light.webp" width="100%">
</picture>
<br>
<b>A proxy or VPN for each profile</b>
<br>
HTTP, HTTPS, HTTP over TLS, SOCKS4, SOCKS5 and Shadowsocks proxies. WireGuard files and VLESS, VMess, Trojan and Hysteria2 links. Only that profile uses the route. [All types and options](https://deiden.example/docs/proxies).
</td>
</tr>
<tr>
<td width="50%" valign="top">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="public/clips/fingerprintGate-dark.webp">
  <img alt="A launch stops in Deiden Browser because the proxy exit is in Tokyo and the fingerprint reports the New York timezone. A button matches the fingerprint to the proxy." src="public/clips/fingerprintGate-light.webp" width="100%">
</picture>
<br>
<b>A check before each launch</b>
<br>
Deiden compares the timezone and language of the proxy exit with the fingerprint and stops a mismatch.
</td>
<td width="50%" valign="top">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="public/clips/synchronizer-dark.webp">
  <img alt="The Synchronizer dialog in Deiden Browser. A click in the leader profile goes to two follower profiles." src="public/clips/synchronizer-light.webp" width="100%">
</picture>
<br>
<b>Many profiles at the same time</b>
<br>
The Synchronizer repeats each click and keystroke of one profile in the profiles that follow it.
</td>
</tr>
<tr>
<td width="50%" valign="top">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="public/clips/automation-dark.webp">
  <img alt="A running profile in Deiden Browser shows its debugging port, its WebSocket URL and a Playwright example to copy." src="public/clips/automation-light.webp" width="100%">
</picture>
<br>
<b>Playwright, Puppeteer and Selenium</b>
<br>
Start a profile from the local REST API, then connect to it over the Chrome DevTools Protocol (CDP).
</td>
<td width="50%" valign="top">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="public/clips/agent-chat-dark.webp">
  <img alt="The Agent page in Deiden Browser. A person writes a task, and the agent does it in a profile while a live view shows the page." src="public/clips/agent-chat-light.webp" width="100%">
</picture>
<br>
<b>AI agents</b>
<br>
Connect Claude, Cursor, Codex or another MCP client, or give a task to the built-in agent. You see each step and can take over.
</td>
</tr>
</table>

| Area | What you get |
|---|---|
| Profiles | Unlimited local profiles, groups, tags, statuses, templates, bulk create, and a trash that keeps a deleted profile for 30 days |
| Fingerprints | Set in the Chromium engine by [Wayfern](https://wayfern.com), with an optional macOS, Windows or Linux identity on any computer |
| Network | A proxy or VPN for each profile, a connection check with exit IP, country, latency and UDP, and a setting that blocks a launch with no proxy or VPN |
| Ad blocking | A DNS blocklist for each profile that stops ads, trackers and malware domains |
| Accounts | Cookie import and export, 2FA codes kept with the profile, and extension groups shared by many profiles |
| Import | Bring cookies, logins and extensions from Chrome, Edge, Brave or another Chromium browser |
| Default browser | Each link from another app asks which profile opens it |
| Sync and teams | Optional sync of profiles, proxies and groups between devices, through a [deiden-sync](deiden-sync) server you host, and team profiles that lock while a member uses them |
| Keyboard | A command palette on <kbd>Ctrl</kbd>/<kbd>⌘</kbd> <kbd>K</kbd>, a shortcut for each page, and search by field such as `tag:work` |
| Languages | English, German, Spanish, French, Japanese, Korean, Portuguese, Russian, Turkish, Vietnamese and Chinese |

## Automation and AI agents

The local REST API on `127.0.0.1:10108` lists, creates, configures, starts and stops profiles, and each started profile gives a CDP endpoint:

```ts
import { chromium } from "playwright";

const browser = await chromium.connectOverCDP("http://127.0.0.1:9222"); // the port of the profile
const page = browser.contexts()[0].pages()[0];
await page.goto("https://example.com");
```

AI agents connect over the [Model Context Protocol](https://modelcontextprotocol.io) (MCP). Deiden shows what each agent does, lets it ask you a question, and lets you take over a profile and give it back.

Guides: [quickstart](https://deiden.example/docs/quickstart), [Playwright with Wayfern](https://deiden.example/docs/wayfern), [MCP](https://deiden.example/docs/mcp). Clients for the REST API: [Python](sdk/python) and [Node.js](sdk/node).

## Privacy

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="public/clips/selfHostedSync-dark.webp">
  <img alt="The sync settings of Deiden Browser. A self-hosted deiden-sync server URL and token are saved, and the connection test passes." src="public/clips/selfHostedSync-light.webp" width="100%">
</picture>

- No account is necessary. Profiles, cookies, logins and history stay on your computer.
- The app sends no telemetry and no analytics.
- A profile can have a password, which encrypts it on disk, or be ephemeral, which leaves no data when it closes.
- Sync is optional. With an end-to-end password, the server stores only ciphertext.
- You can [host the sync server yourself](https://deiden.example/docs/self-hosting) with Docker, free of charge.
- The source is open under AGPL-3.0.

## Contributing

Plenty of the most useful help involves no code at all.

- Tell other people about Deiden. Word of mouth is how most users find the project, so talking about it is a real contribution.
- Report bugs and request features in [GitHub Issues](https://github.com/ChocoPie02/Deiden-Browser/issues). Please do not send Deiden issues to the Donut Browser tracker.
- Fix and improve translations in `src/i18n/locales`.
- Write code. Start with [CONTRIBUTING.md](CONTRIBUTING.md).
- Star the repo so more people see it.

## Upstream contributors

Deiden would not exist without the people who built Donut Browser. This chart shows everyone who landed commits in [donutbrowser/donutbrowser](https://github.com/donutbrowser/donutbrowser):

<a href="https://gitdebt.com/donutbrowser/donutbrowser?ref=readme">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.gitdebt.com/api/repos/donutbrowser/donutbrowser/stats/contributors.svg?theme=dark&animate=1" />
    <img alt="Everyone who has landed commits in donutbrowser/donutbrowser, ranked by commit count" src="https://api.gitdebt.com/api/repos/donutbrowser/donutbrowser/stats/contributors.svg?theme=light&animate=1" />
  </picture>
</a>

## Origin and credits

### Where Deiden comes from

Deiden Browser started as a copy of [Donut Browser](https://github.com/donutbrowser/donutbrowser) v0.37.0, an open source anti-detect browser written by [zhom](https://github.com/zhom) and its contributors under the GNU AGPL-3.0. Deiden keeps that license, and Donut Browser's copyright notices stay in place. The Git history of this repository was started fresh when the fork was made public, so upstream commits are not in it. The authorship of that code is still theirs: see the [upstream repository](https://github.com/donutbrowser/donutbrowser) and its history.

"Donut Browser" is the name of the upstream project. Deiden uses it only to say where the code comes from, and does not claim it as its own.

### What Deiden changed

- **Name and branding.** User-facing names, the app id (`com.deiden.browser`) and the data folders say Deiden. Many internal identifiers (`donutbrowser_lib`, `donut-proxy`, the `.donut-sync/` storage layout) keep their upstream names. [BRAND_NOTES.md](BRAND_NOTES.md) lists the details.
- **No plan gates in the app.** Features that the upstream app shows only to paid accounts are open locally. Deiden does not use or resell Donut Browser's cloud services. Features that need a cloud server work only with a server you run.
- **Sync server.** `donut-sync` is renamed `deiden-sync`, for self-hosting.
- **New features.** A local MCP endpoint, a local script builder with recording and replay, and the Fury browser engine (being added). The plan is in [docs/architecture](docs/architecture).

### Third-party browsers and components

| Component | Used for | License | How Deiden gets it |
|---|---|---|---|
| [Wayfern](https://wayfern.com) | Chromium engine inherited from Donut Browser | Its own terms, which the app asks you to accept | Downloaded from wayfern.com at runtime, not part of this repository |
| [Camoufox](https://github.com/daijro/camoufox) | Firefox engine inherited from Donut Browser | MPL-2.0 | Downloaded from its GitHub releases at runtime |
| [Fury](https://github.com/furyteamtop/fury-antidetect-browser) | Chromium engine that will replace Wayfern and Camoufox | Core patches BSD-3-Clause, tooling AGPL-3.0-or-later, shared schema Apache-2.0 | A pinned release, checked by SHA-256, downloaded at runtime |
| [Xray-core](https://github.com/XTLS/Xray-core) | VLESS, VMess, Trojan and Hysteria2 routes | MPL-2.0 | Bundled as a sidecar, with its license file |
| [FingerprintJS](https://github.com/fingerprintjs/fingerprintjs) | Test harness that checks fingerprints | MIT | npm dependency, used in tests only |

The licenses of the other npm and Cargo dependencies are listed in the app (generated into `src/generated/licenses.json`). Wayfern, Camoufox, Fury, Xray-core and FingerprintJS are separate projects. They do not endorse Deiden.

### Source code

Deiden is licensed under the AGPL-3.0. If you distribute Deiden, or a modified version, or let people use a modified sync server over a network, you must offer them the corresponding source code under the same license. The source of this fork is this repository.

## Contact

For urgent questions or security vulnerability reports, email [contact@deiden.example](mailto:contact@deiden.example).

## License

Deiden Browser is licensed under the AGPL-3.0, like Donut Browser it is derived from. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
