# subtitleTranslator

It takes the **English subtitles of your videos and translates them to Brazilian
Portuguese (pt-BR)**, writing an `.srt` file next to each video. It can work
**fully offline** (no account, no internet after installation) or use **OpenAI**
for better quality.

* [Install on ZimaOS (easiest)](#install-on-zimaos)
* [Using the web page](#using-the-web-page)
* [Offline vs OpenAI](#offline-or-openai-which-one)
* [Docker command line](#running-without-the-zimaos-ui-docker-command-line) and [build from source](#command-line-usage-without-docker)

---

## Install on ZimaOS

The ZimaOS version is a small **web server on port 8080**. You open its page, type the
folder with your videos, press one button, and it finds the videos and writes the
translated `.por.srt` files. You do not need to build or install anything by hand: a
ready-made Docker image is published on GitHub and ZimaOS downloads it for you. It
already contains the translator, `ffmpeg`, `mkvtoolnix` and the offline translation model.

### What you need

* A ZimaOS machine (ZimaBoard, ZimaCube, or any x86-64 PC running ZimaOS) with
  internet **for the installation** (and for OpenAI, if you choose to use it).
* About **4 GB** of free disk space for the image (it contains all the offline models).
* Your videos in a folder of the machine, for example `/DATA/Media`.
  Each video must have an **English subtitle track inside the file**
  (typical `.mkv` / `.mp4` files). Subtitles that are pictures (Blu-ray PGS /
  DVD) cannot be read; text subtitles (SubRip/SRT/ASS) work.

### Step by step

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
       restart: unless-stopped
       ports:
         - "8080:8080"
       environment:
         - SUBTRA_USER=admin           # <- login of the web page (change it)
         - SUBTRA_PASSWORD=change-me   # <- password of the web page (CHANGE IT)
       volumes:
         - /DATA/Media:/media          # <- change to the folder with your videos
         - /DATA/AppData/subtra:/data  # cache lives here
   ```

4. **Choose your login:** change `SUBTRA_USER` and `SUBTRA_PASSWORD` to the user and
   password you want. The web page asks for them (the browser shows a login box) and
   nothing works without them. Avoid putting a space or quotes in the password.
   **Change the left side of the `/media` line** to the folder that contains your
   videos (it is scanned recursively, subfolders included). Keep `:/media` as is.
   Do not touch the rest. **Only folders inside this one can be analysed.**
5. Click **Install** / **Submit**. ZimaOS downloads the image (a large download, the
   image is about 3.5 GB; only the first time) and starts the app.
6. Click the **Subtitle Translator** tile on the ZimaOS dashboard, or open
   `http://<your-zima-ip>:8080` in any browser on your network, and log in with the
   user and password from step 4.

The app keeps running; it does nothing until you press the button.

---

## Using the web page

The page has:

| Field | What to do |
|---|---|
| **Folder to analyse** | The folder to scan, as the container sees it. It starts as `/media`, which is the folder you chose in step 4. You can type a subfolder, e.g. `/media/Series/Show 1`. Folders outside `/media` are refused. |
| **OpenAI API key (optional)** | Leave it **empty** to translate **offline**. Type a key (`sk-...`) to translate with **OpenAI**. |
| **Offline engine** | Which offline translator to use when no key is typed (see the table below). It is greyed out while a key is typed, because OpenAI is used then. |
| **Label under the key** | Tells you which engine will be used: *"Will use offline translation"* or *"Will use OpenAI (gpt-5-nano)"*. It changes as you type. |
| **Start translating** | Finds the videos in the folder (subfolders included) and translates every one that has no `.por.srt` yet. The button is disabled while it works. |
| **Result box** | When it finishes, shows how many videos were translated, skipped and failed, and lists the translated ones. Errors show up here too (in red). |
| **Log** | Live log of what is happening: each video, each batch, the percentage, the estimated time remaining, and any error. |

The result is a `Movie.por.srt` file next to each `Movie.mkv` (`por` is the language code
of Portuguese). Jellyfin, Plex, Emby and the ZimaOS player pick it up automatically after a
library refresh, already labelled as Portuguese.

Things to know:

* **Only one job at a time.** You can close the page; the job keeps running in the
  container. When you open the page again you see the result of the last job (the log
  is cleared when a new job starts). The same log is available in the ZimaOS logs of
  the app, or with `docker logs -f subtra`.
* **Translating new videos later:** open the page and press the button again. It only
  works on what is new, and it is fast because of the cache:
  * Videos that already have a `.por.srt` next to them are skipped.
  * Every processed video is remembered in `/DATA/AppData/subtra/cache.json`
    (by path, size and date), including videos **without English subtitles**, so
    they are not analysed again and again.
  * A video that fails (for example, out of disk) is **not** remembered and is
    retried the next time.
  * If you restart the app in the middle of a video, it **resumes** that video
    where it stopped.
* **To redo a video:** delete its `.por.srt` **and** delete the cache file (or its
  entry). To redo everything: delete `/DATA/AppData/subtra/cache.json` and the `.por.srt`
  files you want regenerated.
* **The key** you type is sent only to OpenAI. It is not saved, not written in the log
  and not shown again; the page has to be filled in again each time you open it.
  The login is plain HTTP Basic authentication over HTTP, so it keeps curious people on
  your network out but is **not safe on the internet**: do not expose port 8080 to the
  internet (put a reverse proxy with HTTPS in front of it if you ever need to). If you
  start the app without `SUBTRA_USER`/`SUBTRA_PASSWORD`, the page has no login and a
  warning is written in the log. To change the password, edit the compose file and
  recreate the app.

---

## Offline or OpenAI: which one?

| | Offline (no key) | OpenAI (key typed) |
|---|---|---|
| Needs internet / account | No (only to download the image) | Yes, an OpenAI API key |
| Cost | Free | A few cents per movie (see below) |
| Quality | Literal, line by line, no context. Good for plain dialogue; weaker for jokes, slang and technical terms | Much better: it receives the video's topic and a glossary, and the surrounding lines |
| Speed | 1 to 30 minutes per movie depending on the engine, on a low-power CPU (see below) | About a minute per movie: 4 batches are sent in parallel |
| Privacy | Subtitle text never leaves your machine | Subtitle text is sent to OpenAI |

### Offline

Used when the key field is empty. Every offline engine translates English to
**Brazilian** Portuguese and runs on a plain CPU (no GPU), with the models stored inside
the image, so after the image is downloaded you can even **unplug the internet**. Only one
engine is loaded in memory at a time; the first translation after choosing a different
engine is a little slower because the model is loading. Pick the engine in the
**Offline engine** list of the page:

| Engine | Model | Size | Speed* | Notes |
|---|---|---|---|---|
| **Opus-MT small** | Helsinki-NLP `opus-mt-en-ROMANCE` (Marian, Apache-2.0) | about 75 MB | about **1 min** per 1,000 lines | The lightest and fastest. Plain, literal translations. |
| **Argos Translate** (default) | Argos `en->pb` (OpenNMT, via CTranslate2) | about 100 MB | about **3 min** | Good all-round choice, a little more natural than the small Opus. |
| **Opus-MT big** | Helsinki-NLP `opus-mt-tc-big-en-pt` (Marian, CC-BY-4.0) | about 230 MB | about **3 min** | Best quality of the small translators in my small test, sometimes uses European words ("salte"). |
| **Tiny LLM** | Google Gemma 3 1B instruct, 4-bit GGUF (llama.cpp) | about 0.8 GB | about **30 min** | Experimental. Handles slang more freely ("Break a leg" came out as "Arrasa"), but it also makes plain mistakes ("a piece of cake" became "um bicho de sete cabeças", the opposite). Slowest by far. |

\* Measured on an old 2-core / 4-thread Intel i5-5257U laptop CPU with 7 GB of RAM, a
bit stronger than the small i3 of a ZimaBoard. All of them translate **line by line,
without the video topic or glossary** that OpenAI gets, so quality is below OpenAI. These
numbers come from one short test; try the engines on your own videos.

Why these ones: they are the ones that run well on a CPU in a few hundred MB. I left out
**NLLB-200** (600M, about 1 GB): it is non-commercial (CC-BY-NC), 3 to 4 times slower than
Opus-MT in the benchmarks I found and not clearly better for English to Portuguese. The
tiny LLM option exists because LLMs can use a prompt, but at 1 billion parameters on a CPU
it is the weakest option; a 3-4 billion model would be better but too heavy for a small server.

### With OpenAI

1. Get an API key at <https://platform.openai.com/api-keys> (the account needs billing
   credit).
2. Paste it in the **OpenAI API key** field on the page. The label changes to
   *Will use OpenAI (gpt-5-nano)*. Press **Start translating**.

Notes:

* **Model.** The web page always uses the cheap `gpt-5-nano`. To use another model,
  set the `OPENAI_MODEL` environment variable of the app (for example `gpt-6-luna`)
  by adding it to the compose file:

  ```yaml
      environment:
        - OPENAI_MODEL=gpt-6-luna
  ```

  The models your key can use are listed by
  `curl -s https://api.openai.com/v1/models -H "Authorization: Bearer $OPENAI_API_KEY"`.
* **Cost.** Roughly 1,000 subtitle lines (a movie or a long episode) is about
  40,000 input and 25,000 output tokens, which is a few cents with the cheap
  models (about 2-3 cents with `gpt-6-luna` at $0.10 / $0.50 per million tokens;
  check OpenAI's pricing page, prices change). Use a key with a spending limit.
* **A video translated offline is not redone with OpenAI** (it already has a `.por.srt`).
  Delete the `.por.srt` and the cache file to redo it.

---

## Running without the ZimaOS UI (Docker command line)

Over SSH on the ZimaOS machine (or on any computer with Docker).

The web page (same as the ZimaOS app):

```bash
docker run -d --name subtra -p 8080:8080 \
  -v /DATA/Media:/media \
  -v /DATA/AppData/subtra:/data \
  ghcr.io/beothorn/subtitletranslator:latest
```

Without the web page, scan a folder once and exit. Offline:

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

(then recreate the app; in ZimaOS you can also reinstall the custom app, your cache and
subtitles are kept because they live in the folders you mounted).

### All options

| Option | Meaning |
|---|---|
| `--serve` | Run the web page (the default of the Docker image) |
| `--port N` | Port of the web page (default 8080) |
| `--root DIR` | With `--serve`: only folders inside `DIR` can be analysed (default `/media`) |
| `--scan DIR` | Translate every video under `DIR` that has no `.srt` next to it |
| `--cache FILE` | Cache file for `--scan` / `--serve` (default `DIR/.subtra_cache.json`) |
| `--backend offline\|openai` | Engine. Default `offline` |
| `--model NAME` | OpenAI model (default `gpt-5-nano`, or `OPENAI_MODEL`) |
| `--api-key KEY` | OpenAI key (or `OPENAI_API_KEY`). Prefer the environment variable |
| `--engine NAME` | Offline engine: `argos` (default), `opus-small`, `opus-big` or `llm` |
| `--offline-url URL` | Address of the offline server (or `OFFLINE_URL`) |
| `--jobs N` | Batches translated at the same time (default 4) |
| `--batch-size N` | Subtitle lines per batch (default 50) |
| `--debug` | Verbose logs |

### Troubleshooting

* **"denied" / "unauthorized" when downloading the image.** The image package on
  GitHub is private. The owner must open the package page on GitHub
  (*Packages -> subtitletranslator -> Package settings -> Change visibility ->
  Public*), or you must log in once with `docker login ghcr.io`.
* **The browser keeps asking for the login / says 401.** The user and password are the
  ones in `SUBTRA_USER` / `SUBTRA_PASSWORD` of the compose file (recreate the app after
  changing them).
* **The page does not open.** Check that the app is running and that port 8080 is
  free on the machine (change the left side of `"8080:8080"` to use another port).
* **"Folder not found" / "The folder must be inside /media".** Type a path as the
  container sees it, starting with `/media`, not the path on the ZimaOS disk.
* **Nothing is translated (`translated: 0`).** All videos already have a `.por.srt` or
  are in the cache. See "Translating new videos later".
* **`no english subtitles found` in the logs.** The video has no subtitle track
  tagged as English (`eng`), or the subtitles are pictures (PGS/DVD). Such files
  are remembered and not retried.
* **A video has a `.por.srt` but you want it redone.** Delete the `.por.srt` and the
  cache file (see above).
* **The folder is empty in the app.** Check the left side of the `/media` line in the
  compose file: it must be a folder that exists on the ZimaOS machine.
* **`offline translation server not reachable`.** Only happens if you override
  `--offline-url`; inside the image the server is started automatically.
* **OpenAI errors** (shown in the result box and log). `401` = wrong key; `429` = rate limit or no credit (lower
  `--jobs`); timeouts are retried automatically.
* **Out of disk.** The image needs about 4 GB, and each video needs a little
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

The web page also runs from source (the offline engine needs the translation server of
the Docker image, so without it type an OpenAI key in the page):

```bash
cargo run --release -- --serve --root /path/to/videos --port 8080
```

Tests: `cargo test` (needs the OpenSSL development headers; the Docker build does not).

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
