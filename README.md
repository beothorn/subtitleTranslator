# subtitleTranslator

It takes the **English subtitles of your videos and translates them to Brazilian
Portuguese (pt-BR)**, writing an `.srt` file next to each video. It can work
**fully offline** (no account, no internet after installation) or use **OpenAI**
for better quality.

* [Install on ZimaOS (easiest)](#install-on-zimaos)
* [Offline vs OpenAI](#offline-or-openai-which-one)
* [Other ways to run it](#running-without-the-zimaos-ui-docker-command-line) and [build from source](#command-line-usage-without-docker)

---

## Install on ZimaOS

You do not need to build or install anything by hand: a ready-made Docker image is
published on GitHub and ZimaOS downloads it for you. It already contains the
translator, `ffmpeg`, `mkvtoolnix` and the offline translation model.

### What you need

* A ZimaOS machine (ZimaBoard, ZimaCube, or any x86-64 PC running ZimaOS) with
  internet **only for the installation**.
* About **3 GB** of free disk space for the image.
* Your videos in a folder of the machine, for example `/DATA/Media`.
  Each video must have an **English subtitle track inside the file**
  (typical `.mkv` / `.mp4` files). Subtitles that are pictures (Blu-ray PGS /
  DVD) cannot be read; text subtitles (SubRip/SRT/ASS) work.

### Step by step (offline translation)

1. Open the ZimaOS web interface and go to the **App Store**.
2. Click the **"+" / Custom Install** button (top right) and choose
   **Docker Compose** / import. *(Menu names can change a little between ZimaOS
   versions; you are looking for the option that lets you paste a compose file.)*
3. Paste the contents of [docker-compose.yml](docker-compose.yml). It looks like this:

   ```yaml
   name: subtra
   services:
     subtra:
       image: ghcr.io/beothorn/subtitletranslator:latest
       container_name: subtra
       restart: "no"
       command: ["--scan", "/media", "--cache", "/data/cache.json"]
       volumes:
         - /DATA/Media:/media          # <- change to the folder with your videos
         - /DATA/AppData/subtra:/data  # cache lives here
   ```

4. **Change the left side of the `/media` line** to the folder that contains your
   videos (it is scanned recursively, subfolders included). Keep `:/media` as is.
   Do not touch the rest.
5. Click **Install** / **Submit**. ZimaOS downloads the image (a large download, the
   image is about 2 GB; only the first time) and starts the app.
6. The app starts translating right away. When it has finished it **stops by
   itself**; that is normal, it is not a crash. The `.srt` files appear next to
   your videos, with the same name (`Movie.mkv` -> `Movie.srt`).

### Following the progress

* In the ZimaOS dashboard click the three dots on the **Subtitle Translator** app
  and open **Logs**. You will see lines such as `translating lines 1-200 of 1004`
  and `completed 35%`, with an estimated time remaining, and finally
  `scan finished summary=ScanSummary { translated: 3, skipped: 12, failed: 0 }`.
* Or, over SSH: `docker logs -f subtra`.

### Translating new videos later

Just **start the app again** (click the app tile, or three dots -> **Start**).
It scans the folder again and only works on what is new. This is fast because of
the cache:

* Videos that already have an `.srt` next to them are skipped.
* Every processed video is remembered in `/DATA/AppData/subtra/cache.json`
  (by path, size and date), including videos **without English subtitles**, so
  they are not analysed again and again.
* If a video fails (for example, the machine ran out of disk), it is **not**
  remembered and is retried the next time.
* If you stop the app in the middle of a video, the next start **resumes** that
  video where it stopped.

To redo a video: delete its `.srt` **and** delete the cache file (or just its
entry). To redo everything: delete `/DATA/AppData/subtra/cache.json` and the
`.srt` files you want regenerated.

### Using it with Jellyfin / Plex / Emby / the ZimaOS player

The subtitle is saved as `Movie.srt` next to `Movie.mkv`. These players pick it up
automatically after a library refresh. If you want the language label to show,
rename it to `Movie.pt-BR.srt`.

---

## Offline or OpenAI: which one?

| | Offline (default) | OpenAI |
|---|---|---|
| Needs internet / account | No (only to download the image) | Yes, an OpenAI API key |
| Cost | Free | A few cents per movie (see below) |
| Quality | Literal, line by line, no context. Good for plain dialogue; weaker for jokes, slang and technical terms | Much better: it receives the video's topic and a glossary, and the surrounding lines |
| Speed on a low-power CPU | Slow-ish; leave it running (a movie can take a while on a small CPU) | Fast: 4 batches are sent in parallel, a movie takes about a minute |
| Privacy | Subtitle text never leaves your machine | Subtitle text is sent to OpenAI |

### Offline

This is what the steps above install. The model translates English to
**Brazilian** Portuguese (not European) and runs on a plain CPU, no GPU needed.
The first translated line of each start is slower, because the model is loading.
After the first run, you can even **unplug the internet**; nothing else is needed.

### With OpenAI

1. Get an API key at <https://platform.openai.com/api-keys> (you need billing
   credit on the account).
2. In ZimaOS, install a second custom app with
   [docker-compose.openai.yml](docker-compose.openai.yml):

   ```yaml
   name: subtra-openai
   services:
     subtra:
       image: ghcr.io/beothorn/subtitletranslator:latest
       container_name: subtra-openai
       restart: "no"
       command: ["--backend", "openai", "--model", "gpt-5-nano", "--scan", "/media", "--cache", "/data/cache.json"]
       environment:
         - OPENAI_API_KEY=sk-REPLACE_ME
       volumes:
         - /DATA/Media:/media
         - /DATA/AppData/subtra:/data
   ```

3. Replace `sk-REPLACE_ME` with your key and change the media folder, as before.
4. Install and it runs like the offline one (scan, translate, stop).

Notes:

* **Models.** `gpt-5-nano` is the cheap default. Change the name after `--model`
  to use another one (for example `gpt-6-luna`, `gpt-5-mini`). The list of
  models your key can use:
  `curl -s https://api.openai.com/v1/models -H "Authorization: Bearer $OPENAI_API_KEY"`.
* **Cost.** Roughly 1,000 subtitle lines (a movie or a long episode) is about
  40,000 input and 25,000 output tokens, which is a few cents with the cheap
  models (about 2-3 cents with `gpt-6-luna` at $0.10 / $0.50 per million tokens;
  check OpenAI's pricing page, prices change).
* **Your key** is written in the app's settings, so anyone with access to your
  ZimaOS admin can read it. Use a key with a spending limit.
* **Both apps share the same cache.** A video translated by one is skipped by the
  other. To re-translate a video with a different engine, delete its `.srt` and
  the cache file.
* Speed: `--jobs N` (default 4) controls how many batches go to OpenAI at once.
  Add `"--jobs", "8"` to `command` for more, if your account's rate limit allows.

---

## Running without the ZimaOS UI (Docker command line)

Over SSH on the ZimaOS machine (or on any computer with Docker). Offline:

```bash
docker run --rm \
  -v /DATA/Media:/media \
  -v /DATA/AppData/subtra:/data \
  ghcr.io/beothorn/subtitletranslator:latest \
  --scan /media --cache /data/cache.json
```

OpenAI:

```bash
docker run --rm \
  -e OPENAI_API_KEY=sk-... \
  -v /DATA/Media:/media \
  -v /DATA/AppData/subtra:/data \
  ghcr.io/beothorn/subtitletranslator:latest \
  --backend openai --model gpt-5-nano --scan /media --cache /data/cache.json
```

A single file instead of a whole folder:

```bash
docker run --rm -v /DATA/Media:/media ghcr.io/beothorn/subtitletranslator:latest \
  /media/Movies/Movie.mkv
```

Update to a newer version of the image:

```bash
docker pull ghcr.io/beothorn/subtitletranslator:latest
```

(then start the app again; in ZimaOS you can also reinstall the custom app).

### All options

| Option | Meaning |
|---|---|
| `--scan DIR` | Translate every video under `DIR` that has no `.srt` next to it |
| `--cache FILE` | Cache file for `--scan` (default `DIR/.subtra_cache.json`) |
| `--backend offline\|openai` | Engine. Default `offline` |
| `--model NAME` | OpenAI model (default `gpt-5-nano`, or `OPENAI_MODEL`) |
| `--api-key KEY` | OpenAI key (or `OPENAI_API_KEY`). Prefer the environment variable |
| `--offline-url URL` | Address of the offline server (or `OFFLINE_URL`) |
| `--jobs N` | Batches translated at the same time (default 4) |
| `--batch-size N` | Subtitle lines per batch (default 50) |
| `--debug` | Verbose logs |

### Troubleshooting

* **"denied" / "unauthorized" when downloading the image.** The image package on
  GitHub is private. The owner must open the package page on GitHub
  (*Packages -> subtitletranslator -> Package settings -> Change visibility ->
  Public*), or you must log in once with `docker login ghcr.io`.
* **The app "exits immediately".** That is how it works: it scans, translates and
  stops. Look at the logs to see what it did. Nothing to translate means
  `translated: 0`.
* **`no english subtitles found` in the logs.** The video has no subtitle track
  tagged as English (`eng`), or the subtitles are pictures (PGS/DVD). Such files
  are remembered and not retried.
* **A video has an `.srt` but you want it redone.** Delete the `.srt` and the
  cache file (see above).
* **Nothing happens / folder not found.** Check the left side of the `/media`
  line: it must be a folder that exists on the ZimaOS machine.
* **`offline translation server not reachable`.** Only happens if you override
  `--offline-url`; inside the image the server is started automatically.
* **OpenAI errors.** `401` = wrong key; `429` = rate limit or no credit (lower
  `--jobs`); timeouts are retried automatically.
* **Out of disk.** The image needs about 3 GB, and each video needs a little
  room for temporary subtitle files next to it.

---

## For maintainers: publishing the image

The workflow [.github/workflows/docker.yml](.github/workflows/docker.yml) builds the
image and pushes it to `ghcr.io/beothorn/subtitletranslator` on every push to
`main` (tag `latest`, plus the commit SHA) and on `v*` tags. The first time, open
the package on GitHub and set its visibility to **Public** so ZimaOS can download it
without logging in.

Build locally instead:

```bash
docker build -t ghcr.io/beothorn/subtitletranslator:latest .
```

To move a local build to ZimaOS without a registry:
`docker save ghcr.io/beothorn/subtitletranslator:latest | ssh user@zima docker load`.

---

## Command line usage (without Docker)

### Install Rust and dependencies

1. Install Rust via [rustup](https://rustup.rs/).
2. Install `ffmpeg` so the extractor can run. On Ubuntu:

   ```bash
   sudo apt-get update && sudo apt-get install -y ffmpeg
   ```

### Build

```bash
cargo build --release
```

The binary will be at `target/release/subtra`.

### Usage

Translate a video to Brazilian Portuguese with OpenAI:

```bash
export OPENAI_API_KEY=...  # your OpenAI key
subtra --backend openai /path/to/video.mkv
```

Without `--backend openai` the tool uses the offline engine, which expects a
translation server (the Docker image runs one for you; see above).

The model defaults to the cheap `gpt-5-nano`. Pick another one with `--model` (or `OPENAI_MODEL`),
and pass the key with `--api-key` (or `OPENAI_API_KEY`). Arguments win over environment variables:

```bash
subtra --backend openai --model gpt-5-mini --api-key sk-... /path/to/video.mkv
```

Note that a key given as an argument is visible in your shell history and in `ps`;
prefer the environment variable on shared machines.

This creates `/path/to/video.srt` with Portuguese subtitles.
Translate an existing SRT file:

```bash
subtra /path/to/subs.srt
```

This writes `/path/to/subs_pt_br.srt` without touching the original file.
Progress is logged as a percentage, each batch of 50 lines (configurable with `--batch-size`) reports an estimated
time remaining in minutes and seconds, and the tool saves a partial translation to
`/path/to/video_partial_translation_pt_br`. If interrupted, re-running the same
command resumes from where it left off. The translator automatically retries
OpenAI requests if they time out.

Batches are translated in parallel (4 at a time by default, change with `--jobs`;
use `--jobs 1` for sequential). Each batch gets the 4 previous English lines as context,
so output is the same regardless of `--jobs`. Higher values are faster but may hit
OpenAI rate limits.

```bash
subtra --jobs 8 video.mkv
```

Extract only the English subtitles from a video file:

```bash
subtra --onlyextract foo.mkv
```

This will create `foo_en.srt` in the same directory.

Show detailed logs for debugging:

```bash
subtra --debug video.mkv
```
This prints verbose progress messages for the translation pipeline while keeping third-party noise to a minimum.

Override the batch size if you want to translate a different number of lines per
request:

```bash
subtra --batch-size 100 video.mkv
```

### Offline engine and folder scan from the command line

`--backend offline` (the default) sends lines to a LibreTranslate-compatible server at
`--offline-url` / `OFFLINE_URL` (default `http://127.0.0.1:5000`); the Docker image runs
one for you. Without it, use `--backend openai`. `--scan DIR` and `--cache FILE` work
the same as described above.
