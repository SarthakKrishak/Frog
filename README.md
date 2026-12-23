<p><img src="assets/logo-256.png" width="96" alt="Frog"></p>

# Frog

A Windows browser on the Chromium engine that does as little work as possible: ads and trackers
are blocked before they load, background tabs are frozen, and the browser's own interface is
native code that uses no CPU when nothing changes.

## Run it

Needs Windows 10 or 11 with the WebView2 runtime (part of Windows 11), and Rust with the MSVC
toolchain to build.

```
cargo build --release
target\release\frog.exe
```

Everything Frog stores is in `%LOCALAPPDATA%\Frog`. Use `--profile-dir=PATH` for a separate
profile and `--private` for a private window.

The same program is its own installer. Copied to `FrogSetup.exe`, or started with `--install`, it
opens setup: it installs for the current user into `%LOCALAPPDATA%\Programs\Frog`, adds shortcuts,
and registers Frog in Windows' lists of apps and browsers. `--uninstall` removes that again and
keeps the browsing data unless told otherwise. Add `--quiet` to either to skip the window.

The website is in `site/`. `node tools/site.mjs --serve` puts the release build on its download
page and serves it on http://127.0.0.1:8080. The bar, footer and download notice shared by its pages
are in `tools/parts.html`; run `tools/site.mjs` after changing them. `node tools/pond.mjs` redraws the
pond pictures from the shader in `tools/pond.html`. The fonts in `site/fonts` are under the SIL Open
Font License, included beside them.

## Release a version

```
node tools/bump.mjs 0.2.0     # sets the number and starts a changelog entry
```

Fill in the entry in `site/changelog.html`, commit and push to the main branch. GitHub Actions
(`.github/workflows/release.yml`) then runs the unit tests, builds the installer, publishes it as a GitHub
release. Pushes that don't change the version only update the website.

Vercel puts the website online at https://frog-browser.vercel.app on every push to the main branch, as `vercel.json` says. Its build runs
`node tools/site.mjs --released`, which fills in the version, size and checksum of the newest release and
links to its installer on GitHub. A new release is ready some minutes after its push, so the pages also
ask `api/release.mjs` which one to offer.

Installed copies ask that repository for a newer version 10 seconds after they start and every four
hours, and show a toast with the entry's title. After "Update" they download the installer, check
its size and SHA-256, replace themselves and restart with the same tabs. If that would lose something, such as
unsent typing or a private window, they ask first.

This needs two things, once:

- The repository must be public. Installed copies have no login, so they can't see private releases.
- To set up Vercel, import the repository there and deploy it with the settings it suggests.

A build learns its repository from `GITHUB_REPOSITORY`, or `FROG_REPO=owner/name` when built by
hand. Without either it never looks for updates. The checksum guards against damaged downloads; the
protection against tampering is HTTPS and the GitHub account, so keep two-factor sign-in on.

## How it works

| Part | Choice | Why |
| --- | --- | --- |
| Engine | WebView2, Microsoft's build of Chromium | The same engine as Edge, security-patched by Windows, and no Chromium fork to build and maintain |
| Interface | Rust, Win32 and Direct2D | No web page behind the toolbar and tabs, so no extra process and no idle repainting |
| Blocking | [`adblock`](https://github.com/brave/adblock-rust), Brave's engine, with Brave's default lists | Network rules, element hiding and scriptlets |
| Storage | SQLite for history, JSON for settings and session | |

Where the CPU savings come from:

- **Blocked requests** never download, parse or run.
- **Background tabs** are hidden at once, frozen after 30 seconds, and their memory is released
  after 30 minutes. Tabs playing sound or downloading stay awake, tabs with unsent typing
  keep their memory, and "Keep Awake" in a tab's menu exempts it.
- **Restored tabs** load only when you open them.
- **A new tab** starts no web process.
- **Video** on YouTube, Twitch, Vimeo and Dailymotion is asked for in a format the graphics chip
  decodes. Without that, many PCs are sent AV1 and decode it on the processor. If the chip decodes
  neither AV1 nor VP9, H.264 is used. There's a switch for it in settings.

**Usage**, in the toolbar, lists the CPU and memory of each page, each extension and Frog itself, and
turns amber when something takes too much. That is 0.35 to 0.8 of a processor core for five seconds,
depending on the PC; half that for a page nobody sees or hears; less when the PC is full; or an
eighth of the memory, between 600 MB and 2 GB. CPU is a share of the whole computer and memory is
the private working set, as in Task Manager. The panel measures every second while it is open.
Closed, Frog checks every 10 seconds, or every minute while minimized.

**CPU budget**, in the settings, caps what Frog takes. Windows job objects hold heavy pages back,
background ones first, and let go once they are calm.

**Ask Frog** is a chat beside the page. It calls Claude, OpenAI or Gemini directly with the user's own
key, which Windows encrypts for their account. `src/provider.rs` has each provider's protocol and prices,
`src/ai.rs` the tools and the rules for what Frog asks first, and `assets/agent.js` reads and works pages from
an isolated world. `src/teach.rs` repeats tasks shown once, and `src/voice.rs` uses the speech recognition
in Windows while a key is held. `node tools/e2e-ai.mjs` checks all of it against a stand-in provider.

A page you are looking at costs about what it costs in any Chromium browser, minus its ads.

## Source

| File | Contents |
| --- | --- |
| `src/app.rs` | Tabs, windows, sleeping, commands |
| `src/web.rs` | WebView2 set-up and events |
| `src/video.rs` | Which video formats the graphics chip decodes |
| `src/usage.rs` | The Usage panel: CPU and memory of every page and part of Frog, and what counts as too much |
| `src/ext.rs`, `src/import.rs` | Chrome Web Store extensions; bookmarks and history from other browsers |
| `src/setup.rs` | Installing and removing |
| `src/update.rs` | Finding new versions, the update toast, and replacing a running Frog |
| `src/shield.rs` | Blocking engine, list updates, element hiding |
| `src/window.rs`, `src/popup.rs` | Main window; menus, command palette, shield panel |
| `src/peek.rs`, `src/card.rs` | Peeked links and extension pop-ups; hover cards and the names of buttons |
| `src/access.rs` | What screen readers see of the tabs, toolbar and menus |
| `src/gfx.rs`, `src/theme.rs` | Drawing and colours |
| `src/store.rs` | Settings, session, history |
| `src/pages.rs`, `assets/pages/` | Frog's own `frog://` pages |

Engine and window callbacks can arrive while the app state is in use. They must queue their work
with `dispatch::later` rather than borrow the state directly.

## Tests

```
tools/dev.sh             # build and unit tests (Git Bash)
node tools/e2e.mjs       # browsing, blocking, sleeping, restoring; drives the real app
node tools/e2e-features.mjs   # splits, usage, extensions, notes, import
node tools/e2e-windows.mjs    # nothing gets lost: windows, typing, downloads, pop-ups, profiles
node tools/e2e-extensions.mjs # extension updates, against a stand-in for the Web Store
node tools/e2e-setup.mjs      # installs and removes Frog in a throwaway folder and registry key
node tools/e2e-update.mjs     # updates a throwaway installed copy, with a damaged download on the way
powershell -File tools/bench.ps1   # CPU and memory against Brave and Chrome, about 6 minutes
node tools/bench-video.mjs --quality=hd1080   # the same with YouTube tabs, about 40 s a browser
```

Put `powershell -NoProfile -File tools/aside.ps1` in front to run a suite on a desktop of its own, where its
windows don't show and can't take the keyboard from you.

## Measured

Four YouTube tabs, three paused and one playing 1080p at 60 frames a second, `tools/bench-video.mjs`,
new profiles, on a PC with a GTX 1650 and Radeon graphics on 23 December 2026. Three rounds each,
percent of the whole processor over 15 seconds:

| | Round 1 | Round 2 | Round 3 | Format YouTube sent | Private memory |
| --- | --- | --- | --- | --- | --- |
| Frog | 3.3 | 4.3 | 4.5 | VP9 | 1,453 to 1,484 MB |
| Chrome | 9.7 | 14.7 | 11.9 | AV1 | 1,148 to 1,522 MB |
| Brave | 18.6 | 13.1 | 11.5 | AV1 | 1,537 to 1,661 MB |
| Frog, video saver off | 11.5 | | | AV1 | 1,421 MB |

One more run on the final build gave Frog 5.5 and Brave 13.9. The difference is the format: this PC decodes VP9 in hardware and AV1 on the processor. On a PC
that decodes AV1 in hardware, expect no difference. At 480p one run each gave 2.9 to 5.3% for all
of them, too close to rank. With all four playing at 480p, one run each: Frog 4.7, Chrome 4.5,
Brave 10.6. Memory is about the same everywhere.

Five sites open (The Verge, The Guardian, CNN, weather.com, Wikipedia), default settings, new
profiles, on a 2-core, 8 GB PC on 23 December 2026. Frog and Brave: three rounds. Chrome: two
rounds, from an earlier session the same night. Ranges show every round.

| | CPU time, first minute | CPU at 50 to 60 s, % of one core | Private memory |
| --- | --- | --- | --- |
| Frog | 33.3 to 34.1 s | 5.9 to 16.6 | 852 to 878 MB |
| Brave | 39.3 to 41.0 s | 3.8 to 62.5 | 976 to 1,068 MB |
| Chrome | 68.7 to 76.5 s | 8.1 to 67.3 | 1,540 to 2,825 MB |

Frog used less CPU in the first minute and less memory than Brave in every round. The settled
figure varies too much between rounds to rank the two. An earlier build of Frog once measured 49%
there; the cause was not found, and it has not been seen since.

## Not there yet

- Sync and code signing. Until it is signed, Windows may warn about or block the installer; the
  website says so before the download.
- Extensions run, but WebView2 gives them no toolbar of their own. Frog opens their pop-ups itself,
  and those that depend on knowing the current tab may not find it.
- Imports leave passwords behind.
- Screen-reader support for the toolbar, tabs and menus. Web pages are accessible as usual.
- A tab whose memory was released loses its back and forward history.

## Licences

Bundled filter lists: [EasyList and EasyPrivacy](https://easylist.to), by the EasyList authors,
used under CC BY-SA 3.0. The `adblock` crate is MPL-2.0. Frog is not affiliated with Brave, Dia,
Google or Microsoft.
