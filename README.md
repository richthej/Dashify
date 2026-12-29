# Dashify

A small native Windows client for Spotify, written in Rust. The music moves a liquid scene behind the whole window, and the interface is real refracting glass on top of it.

![Home](docs/home.jpg)

## Download

Get `Dashify.exe` from [Releases](../../releases/latest). It's one file of about 2.6 MB with nothing to install.

The app isn't signed, so Windows may show **Windows protected your PC** the first time. If you downloaded it from this page, choose **More info**, then **Run anyway**. You can also [build it yourself](#building).

**Just looking?** Choose **Look around first** when it opens. That is a demo with invented artists and generated music, and it needs no account.

## What you need

| | |
| --- | --- |
| **Windows 11** | What Dashify is made for |
| **Spotify Premium** | Needed for everything except the demo |
| **Your own Spotify Client ID** | Free from Spotify's developer dashboard. Dashify walks you through it |
| **Soloist and its API key** | Only to play sound on this PC. Both come from Spotify |
| **A Claude API key** | Optional, for daily picks. Billed separately by Anthropic |

Everyone uses their own Client ID and keys. They stay on your PC, and you shouldn't share them.

## Setup overview

1. **Open Dashify** and choose **Connect Spotify**.
2. **[Sign in](#1-sign-in-to-spotify):** create a free app on Spotify's developer dashboard, paste its Client ID into Dashify, and sign in.
3. **[Choose where sound comes out](#2-choose-where-sound-comes-out):** add Soloist and its key, then pick **Dashify** once in Spotify's own app to link this PC. Or skip Soloist and control Spotify on another device.
4. **[Turn on daily picks](#3-daily-picks-from-claude)** if you want them: paste a Claude API key and name some music you love.

You only do this once, apart from signing in again every 180 days and downloading a new Soloist every 90. The details for each step are below.

## Setting up

### 1. Sign in to Spotify

1. Open Dashify and choose **Connect Spotify**.
2. Follow the link to Spotify's developer dashboard and create an app. Any name works. Tick **Web API**.
3. Set its Redirect URI to exactly `http://127.0.0.1:8898/callback`. Dashify has a copy button for it.
4. Paste the app's **Client ID** into Dashify and choose **Sign in with Spotify**. You sign in on Spotify's own page in your browser.

Your playlists, liked songs, albums and artists then load. Sign-in is kept, encrypted for your Windows account, and lasts up to 180 days.

### 2. Choose where sound comes out

**On this PC.** Spotify's official background player, Soloist, does the playing.

1. In **Settings**, follow the link to download Soloist, and extract it.
2. Choose its `soloist.exe`.
3. Paste your API key from [Spotify's Soloist page](https://developer.spotify.com/dashboard/soloist) and choose **Save key**. It goes straight to Soloist, and Dashify doesn't keep a copy. To replace it later, use **Settings → Change API key**. This isn't the Client ID from step 1.
4. Once only, open Spotify on this PC or on a phone on the same network, play any song, and pick **Dashify** in its device list. The key alone isn't enough: this links Soloist to your account. Until then, Dashify shows these steps when you press play, and starts your song once it's linked.

If Spotify shows **Dashify** as unavailable, its app is turning Soloist away before it tries to sign in. That happens with some accounts ([managed Family accounts](https://github.com/spotify/soloist/issues/47), and [others for reasons Spotify hasn't given](https://github.com/spotify/soloist/issues/54)). You can still play on this PC: choose **Settings → Only control other devices**, keep the Spotify app open, and pick this PC in Dashify's device list.

Spotify's Soloist builds stop working after 90 days. Dashify tells you when it's time to download the current one.

**On another device.** Skip Soloist, and Dashify is a remote for any Spotify device. The visualizers follow whatever this PC is playing, so with a phone or speaker they stay calm.

### 3. Daily picks from Claude

![Daily picks, with sample songs](docs/picks.jpg)

1. Create a key at <https://platform.claude.com/settings/keys>. The Claude API is billed separately from a Claude subscription.
2. Paste it under **Daily picks** or **Settings → Claude**.
3. Name some artists or songs you love, and anything you want to avoid. Your own words work best: "songs that sound like a room at 2 a.m." is a good clue.

The first time you open Dashify each day, Claude picks ten songs, says why each one is there, and searches the web so it isn't limited to what it already knew. Mark picks **Love it**, **Not for me** or **I know this one**. The next set uses that, and repeats from your last 90 sets are filtered out.

- The page shows what each set cost. Web search adds at most 6 cents a set, on top of tokens.
- Opus 5.6 is the default. Anthropic keeps Opus 5.6 requests for 30 days. Sonnet and Haiku are cheaper.
- If Opus or Sonnet declines a request, Anthropic may answer it with another Claude model.
- Failed sets are tried at most twice a day by themselves, so a problem can't run up a bill.

**What Claude is sent:** what you typed, your verdicts, and its own earlier picks. Nothing from your Spotify account is sent, because Spotify's [developer terms](https://developer.spotify.com/terms) forbid giving its data to AI models. Dashify looks the finished picks up on Spotify afterwards.

## Your home screen

![Editing Home](docs/edit.jpg)

Choose **Edit** on Home. Drag blocks to reorder them, set each to **Half**, **Wide** or **Tall**, remove them, or add more: shortcuts, daily picks, recently played, on repeat, liked songs, playlists, albums, artists and visualizers. To pin a playlist, album or artist, open it and choose **Pin to Home**.

## Visualizers

| Key | Name | What it is |
| --- | --- | --- |
| 1 | Tide | A tank of liquid whose surface is the sound |
| 2 | Ferro | Magnetic glass with one spike per frequency |
| 3 | Dew | Beads of water that each hold the album cover |
| 4 | Reed | The album cover through fluted glass |
| 5 | Pool | Beats fall in as drops, and your cursor makes waves |
| 6 | Halo | A glass ring that splits the light |

![Visualizers](docs/visualizers.jpg)

## Finding things

- **Playlists:** type in **Search playlists** in the sidebar. Enter opens the first match, Esc clears it. Accents, capitals and word order don't matter.
- **A song's album:** click the song's title, in any list, the queue or the player. Clicking the rest of a row plays it.
- **Liked songs by genre:** press a chip above the list, such as **Indie** or **Jazz**. Play and Shuffle then use only those songs. Press the chip again to see everything.

Spotify doesn't tell apps what genre a song is, so Dashify carries a table of about 48,000 artists made from [Wikidata](https://www.wikidata.org) (public domain). Genres are looked up on your PC and nothing is sent anywhere. They describe the artist, not the single song, and artists missing from the table are under **Other**. `python tools/genres.py` rebuilds the table.

## Playlists and the queue

- **Add to a playlist:** press **+** on any song, in the queue or in the player bar, or right-click it. Pick a playlist, or type a name to make a new, private one. A check marks playlists that already have the song.
- **Remove from a playlist:** press a checked playlist in that same list, or right-click the song on the playlist's page. **Undo** puts it back where it was. If a song is in a playlist more than once, all copies go.
- **Permission:** if you signed in with version 0.1.0, Dashify asks Spotify for permission the first time you use this.
- **Queue:** press Q to see and scroll everything that comes next. Click a song to skip to it, or press its **↑** to play it next. To take a song out, right-click it and choose **Remove from queue**.
- **Song menu:** press **…** on any song or in the player bar, or right-click the song. It has playlists, Liked Songs, the queue, the artist, the album and sharing. Spotify doesn't let other apps use song radio, credits or Jam, so **Open in Spotify** takes you to the song there.
- **Shuffle:** Liked Songs and genres shuffle every song you have, not only the ones loaded so far. For albums and playlists, Spotify does the shuffling and tells apps only the next songs, so the queue shows fewer.

Spotify can't reorder its own queue for other apps. Dashify keeps the songs you move up and hands each one over shortly before its turn, so it has to stay open. Songs added from another Spotify app play before them. In an album or playlist, a song you moved up or took out is skipped when Spotify reaches its old place, which you may hear for a moment.

## Keys

| Key | Does |
| --- | --- |
| Space | Play or pause |
| Ctrl + ← → | Previous or next song |
| ← → | Skip 5 seconds |
| Ctrl + ↑ ↓ | Volume |
| / or Ctrl + F | Search |
| Ctrl + Shift + F | Search your playlists |
| F, F11 | Visualizer only, full screen |
| V or 1–6 | Change visualizer |
| Q | Queue |
| Esc | Back out |

## Building

Needs Rust 1.89 or later with the MSVC toolchain.

```powershell
cargo run --release
```

```powershell
cargo test
```

## Working on it

`main` always holds a version that builds and passes its tests. Make changes on a branch:

```powershell
git switch -c my-change
```

Commit, push the branch and open a pull request. GitHub builds Dashify and runs every test on each pull request and on `main`, and keeps the finished `Dashify.exe` with the run. Merge when the check is green.

To publish a new version, change `version` in `Cargo.toml`, merge that, then tag it. GitHub builds the tagged version and adds it to Releases:

```powershell
git tag v0.1.1
```

```powershell
git push origin v0.1.1
```

`--demo` starts in demo mode, `--mute` silences the demo music, and `--log` writes `%LOCALAPPDATA%\Dashify\dashify.log`. Settings and encrypted keys live in the same folder.

## Limits set by Spotify

- Personal apps can list songs only in playlists you own or collaborate on. Other playlists still play.
- Spotify limits how many requests a personal app makes. If it says stop, Dashify waits and tells you.

Dashify is an unofficial personal project and is not made or endorsed by Spotify or Anthropic.
