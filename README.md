<p align="center">
  <img src="assets/hero.webp" alt="Money Printer: long videos in, shorts out, ten a day on autopilot" width="100%" />
</p>

<h1 align="center">Money Printer</h1>

<p align="center">
  <b>Turns long YouTube videos into subtitled shorts and posts them to YouTube, Instagram and Facebook.</b><br />
  At least 10 a day on each platform. Written in Rust, runs by itself on GitHub.
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Rust-2024-B7410E?style=for-the-badge&logo=rust&logoColor=white" alt="Rust" />
  <img src="https://img.shields.io/badge/FFmpeg-007808?style=for-the-badge&logo=ffmpeg&logoColor=white" alt="FFmpeg" />
  <img src="https://img.shields.io/badge/YouTube_Shorts-FF0000?style=for-the-badge&logo=youtube&logoColor=white" alt="YouTube Shorts" />
  <img src="https://img.shields.io/badge/Instagram_Reels-E4405F?style=for-the-badge&logo=instagram&logoColor=white" alt="Instagram Reels" />
  <img src="https://img.shields.io/badge/Facebook_Reels-1877F2?style=for-the-badge&logo=facebook&logoColor=white" alt="Facebook Reels" />
</p>

<p align="center">
  <a href="#samples">Samples</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#the-subtitles">Subtitles</a> ·
  <a href="#the-17-channels">Channels</a> ·
  <a href="#set-it-up-on-github">Set it up</a> ·
  <a href="#run-it-on-your-own-computer">On your computer</a> ·
  <a href="#the-code">Code</a>
</p>

## Samples

Made by the bot on its own: it chose the moments, drew the design and wrote the subtitles.
The previews have no sound; **click a short to download it whole, with sound.**

<p align="center">
  <a href="assets/samples/liftoff.mp4?raw=true"><img src="assets/samples/liftoff.webp" alt="A short of the Artemis I launch" width="23%" /></a>
  <a href="assets/samples/black-holes.mp4?raw=true"><img src="assets/samples/black-holes.webp" alt="A short about black holes" width="23%" /></a>
  <a href="assets/samples/rocket-size.mp4?raw=true"><img src="assets/samples/rocket-size.webp" alt="A short that compares the Moon rocket with elephants" width="23%" /></a>
  <a href="assets/samples/splashdown.mp4?raw=true"><img src="assets/samples/splashdown.webp" alt="A short of the return of the Orion capsule" width="23%" /></a>
</p>

<sub>Liftoff, black holes, 450 elephants and splashdown. Footage: NASA, which does not endorse this project. Credits for single pictures are shown in the videos.</sub>

## How it works

<img src="assets/how-it-works.svg" alt="One long video becomes four shorts: 10 a day go to YouTube, 12 to Instagram and 12 to Facebook" width="100%" />

1. **Finds new videos.** It looks at the 17 channels below once an hour and leaves out shorts and live
   streams. Only the latest video of each channel is used, no matter how old it is, and never twice: a
   channel whose latest video was used waits until it uploads a new one.
2. **Picks the best moments.** Whisper writes down every word with its time. An AI gives points to
   about 10 moments: does the first sentence stop people, are there real feelings, a clash, a
   surprise? Sudden shouts and laughter, and what other viewers replayed most, count extra. The 4 best
   become shorts of 20 to 60 seconds, start and end with a sentence, and the strongest is posted first.
3. **Draws the short** in 1080×1920: the video in the middle, a blurred and darkened copy of it behind,
   and moving subtitles below. Hindi is written in Roman letters.
4. **Makes the thumbnail:** Gemini looks at nine sharp pictures of the short and takes the strongest one.
   Its most important part is in the middle square, because Instagram shows only that in the feed.
5. **Writes the texts:** a title, a description, a caption that opens with a hook and ends with a
   question, and five hashtags, three of them about the short itself. The creator is always named.
6. **Posts when people watch:** in the morning, the evening and the night, never in the afternoon.
   YouTube and Instagram get most in the evening, Facebook in the morning. What was missed is made up
   for later the same day, on YouTube only within two hours: it limits the uploads of 24 hours.

| | YouTube | Instagram | Facebook |
| :--- | :---: | :---: | :---: |
| **Shorts a day** | 10 | 12 | 12 |
| **Morning** (Indian time) | 8:00, 9:30 | 8:00, 9:00, 10:30 | 7:00 to 11:00: 7 |
| **Evening and night** | 17:00 to 22:00: 8 | 17:00 to 22:00: 9 | 17:00 to 22:00: 5 |

The channels take turns, so two shorts of the same one follow each other only when no other channel has
any left. The shorts of all channels are kept ready, so a day without downloads does not stop the
posting. When all latest videos are used up, there are only as many shorts as the new videos give. When something is wrong (an expired key, YouTube refusing downloads, fewer than 10
shorts yesterday), the run on GitHub turns red once a day and GitHub sends you an email.

## The subtitles

<img src="assets/subtitles.webp" alt="Four looks of the subtitles: one colored word, a whole colored line, a slanted line, an outlined line" width="100%" />

Every phrase pops in, settles and keeps growing slowly, and each word appears when it is spoken. The
looks change from phrase to phrase: one colored word, a whole colored line, a slanted line, or only an
outline. Size and colors are in [`channels.toml`](channels.toml) under `[look]`.

## The 17 channels

| # | Creator | Channel ID | YouTube Handle | Category |
| :---: | :--- | :--- | :--- | :--- |
| 1 | **MrBeast** | `UCX6OQ3DkcsbYNE6H8uQQuVA` | [`@MrBeast`](https://www.youtube.com/channel/UCX6OQ3DkcsbYNE6H8uQQuVA) | Entertainment / Challenges |
| 2 | **Outdoor Boys** | `UCfpCQ89W9wjkHc8J_6eTbBg` | [`@OutdoorBoys`](https://www.youtube.com/channel/UCfpCQ89W9wjkHc8J_6eTbBg) | Bushcraft / Survival |
| 3 | **Nick DiGiovanni** | `UCMyOj6fhvKFMjxUCp3b_3gA` | [`@NickDiGiovanni`](https://www.youtube.com/channel/UCMyOj6fhvKFMjxUCp3b_3gA) | Culinary / Fast-Paced Cooking |
| 4 | **IShowSpeed** | `UCWsDFcIhY2DBi3GB5uykGXA` | [`@IShowSpeed`](https://www.youtube.com/channel/UCWsDFcIhY2DBi3GB5uykGXA) | Gaming / High Energy Comedy |
| 5 | **BeastBoyShub** | `UCI86prlqXhbkREDMTaORvLQ` | [`@BeastBoyShub`](https://www.youtube.com/channel/UCI86prlqXhbkREDMTaORvLQ) | Gaming / Commentary |
| 6 | **GothamChess** | `UCQHX6ViZmPsWiYSFAyS0a3Q` | [`@GothamChess`](https://www.youtube.com/channel/UCQHX6ViZmPsWiYSFAyS0a3Q) | Chess Highlights / Fast Commentary |
| 7 | **Dream** | `UCTkXRDQl0luXxVQrRQvWS6w` | [`@Dream`](https://www.youtube.com/channel/UCTkXRDQl0luXxVQrRQvWS6w) | Minecraft / Storytelling |
| 8 | **Not Your Type** | `UCKnNrlSJF_hWoBSz1lY_D7g` | [`@notyourtype`](https://www.youtube.com/channel/UCKnNrlSJF_hWoBSz1lY_D7g) | Animated Stories / Humor |
| 9 | **HardToonz** | `UCIPqzmQYnE2HyZyLkoCJ3Iw` | [`@HardToonz`](https://www.youtube.com/channel/UCIPqzmQYnE2HyZyLkoCJ3Iw) | Animation / Parody |
| 10 | **Samay Raina** | `UCAov2BBv1ZJav0c_yHEciAw` | [`@SamayRainaOfficial`](https://www.youtube.com/channel/UCAov2BBv1ZJav0c_yHEciAw) | Standup Comedy / Reality |
| 11 | **CarryMinati** | `UCj22tfcQrWG7EMEKS0qLeEg` | [`@CarryMinati`](https://www.youtube.com/channel/UCj22tfcQrWG7EMEKS0qLeEg) | Satire / Parody / Podcasts |
| 12 | **Warangal Diaries** | `UCWSyWK6oS5VL3RrJZuWsdSA` | [`@WarangalDiaries`](https://www.youtube.com/channel/UCWSyWK6oS5VL3RrJZuWsdSA) | Regional Comedy / Skits |
| 13 | **Shakeel Bhai** | `UCAkMKodEd1z5lDo-e0MY5WA` | [`@shakeelbhaiofficial`](https://www.youtube.com/channel/UCAkMKodEd1z5lDo-e0MY5WA) | Street Food / Cooking Comedy |
| 14 | **Grox** | `UCK5vUVoJsEVc7JeXQ8XiX7w` | [`@groxmc`](https://www.youtube.com/channel/UCK5vUVoJsEVc7JeXQ8XiX7w) | Minecraft Challenges |
| 15 | **Wemmbu** | `UCkzzNLnuM-VsATWC53ehwOQ` | [`@wemmbumc`](https://www.youtube.com/channel/UCkzzNLnuM-VsATWC53ehwOQ) | Minecraft Battles |
| 16 | **FlameFrags** | `UCvYPobTo42NM36X7VC4dLhA` | [`@flamefragsmc`](https://www.youtube.com/channel/UCvYPobTo42NM36X7VC4dLhA) | Minecraft Tournaments |
| 17 | **Donut** | `UCL6JmiMXKoXS6bpP1D3bk8g` | [`@donut`](https://www.youtube.com/channel/UCL6JmiMXKoXS6bpP1D3bk8g) | Automotive / Restoration / Racing |

Add or switch off channels in [`channels.toml`](channels.toml). All other settings are there too:
shorts per day, times, length, colors.

> [!IMPORTANT]
> Only post what you may post. Most creators do not allow others to upload their videos, and a few
> copyright strikes close a channel. `RIGHTS_ACKNOWLEDGED=true` says that you have the right to do it.

## Set it up on GitHub

The workflow [`autopilot.yml`](.github/workflows/autopilot.yml) runs about twice an hour. It needs these
[repository secrets](https://github.com/Naserkhan07/money-printer/settings/secrets/actions):

| Secret | What it is |
| :--- | :--- |
| `YOUTUBE_TOKEN_JSON` | Content of `youtube_token.json` (see below) |
| `INSTAGRAM_ACCESS_TOKEN` | Lasting key of the Facebook page that is connected to Instagram |
| `FACEBOOK_ACCESS_TOKEN` | The same key |
| `GROQ_API_KEY` | From the [Groq console](https://console.groq.com/): subtitles and texts |
| `GEMINI_API_KEY` | Optional, from [Google AI Studio](https://aistudio.google.com/app/api-keys): choosing the best moments and the thumbnails |
| `YTDLP_COOKIES` | Content of a `cookies.txt` of a signed-in YouTube account. YouTube often refuses GitHub's computers without it. The bot keeps it fresh itself, see below |

Under *Settings → Actions → General → Workflow permissions*, choose *Read and write permissions*.

GitHub's own timer starts only a few runs a day, so every run starts the next one after a break. For
the break, create an environment called `pause` under *Settings → Environments* and give it a *wait
timer* of 25 minutes. Without it the bot does not start itself.

> [!TIP]
> **Try it without posting:** *Actions → Money Printer → Run workflow*, and tick *Practice*. That also
> tests all keys. The shorts can then be downloaded from the page of the run. While YouTube refuses the
> downloads, give the address of any video file to test everything else.

### The YouTube login keeps itself fresh

Every three hours the bot opens YouTube with the login in a browser **on GitHub** and keeps the
cookies that YouTube renews. Your computer can stay off. The renewed login is stored locked: only the
secret `YTDLP_COOKIES` opens it.

YouTube can still end a login, for example when it finds the sign-in suspicious. Then a new one is
needed. A Windows computer with Chrome or Edge and the [GitHub CLI](https://cli.github.com)
(`gh auth login`) can send it:

```
cargo run --release -- cookies setup
```

A browser window of its own opens. Sign in to YouTube there with a **spare** Google account and close
the window. No password is seen or saved by the program; it only sends the cookies of youtube.com
into the secret. From then on the computer looks once an hour, whenever it is on, whether the bot
needs a new login, and sends one. `cookies stop` ends that, `cookies now` sends a login at once. When
the browser window itself has been signed out, run `cookies setup` again.

The signed-in browser is in the folder `.money-printer` of your user folder. Treat it like a password.

<details>
<summary><b>Renewing <code>YTDLP_COOKIES</code> by hand, so that they last</b></summary>

<br />

YouTube can lock an account that downloads a lot, so use a spare Google account and never the one of
your channel. YouTube also replaces the login while its page stays open, which makes an exported one
useless. This way it lasts:

1. Open a private browser window and sign in to YouTube with the spare account.
2. In the same tab, open `https://www.youtube.com/robots.txt`. Keep no other private tab open.
3. Export the cookies of `youtube.com` as `cookies.txt` with a browser extension
   ([yt-dlp names some](https://github.com/yt-dlp/yt-dlp/wiki/FAQ#how-do-i-pass-cookies-to-yt-dlp)),
   and close the private window at once.
4. Paste the content into the secret. The next run notices the new login and downloads again at once.

</details>

## Run it on your own computer

YouTube refuses a home connection much less often than GitHub. Install
[Rust](https://rustup.rs), [FFmpeg](https://ffmpeg.org/download.html), [Node.js](https://nodejs.org)
and yt-dlp (`pip install -U "yt-dlp[default]"`), copy `.env.example` to `.env` and fill it in. Then:

| Command | What it does |
| :--- | :--- |
| `start.bat` or `cargo run --release -- start` | Keeps going, with a dashboard at <http://localhost:5050> |
| `cargo run --release -- check` | Tests all programs, keys and channels; posts nothing |
| `cargo run --release -- run --practice` | Makes shorts into `work/practice/clips`; posts nothing |
| `cargo run --release -- run` | One round of posting and making |
| `cargo run --release -- status` | What was posted, and what is ready |
| `cargo run --release -- login youtube` | Signs in to YouTube with `client_secret.json` and makes `youtube_token.json` |
| `cargo run --release -- login meta` | Makes a lasting key for Instagram and Facebook |

To make shorts of a certain video, add its address to `links.txt`, or put a video file into `queue/`.

> [!WARNING]
> **Never let GitHub and your computer run at the same time.** Each keeps its own notes, so everything
> would be posted twice. To switch GitHub off: *Actions → Money Printer → ⋯ → Disable workflow*.

## The code

| File | Job |
| :--- | :--- |
| `engine.rs` | One round of work: what to post, which video is next, what to do when something fails |
| `schedule.rs` | How many shorts are due by which time |
| `state.rs` | The bot's memory, `state/state.json` |
| `youtube.rs` | Reading channels, and downloading with yt-dlp |
| `studio.rs` | From a video to finished shorts |
| `media.rs`, `subtitles.rs`, `captions.rs`, `hindi.rs` | The design, the moving subtitles, the words with their times, Hindi in Roman letters |
| `moments.rs` | Finding the moments that work as shorts |
| `thumbnail.rs` | The thumbnail of a short |
| `ai.rs`, `text.rs` | Whisper, the AI, titles, descriptions, captions |
| `platforms/` | Posting to YouTube, Instagram and Facebook |
| `dashboard.rs`, `report.rs`, `login.rs` | The dashboard, the overview, getting keys |
| `cookies.rs`, `vault.rs` | Keeping the YouTube login fresh, and storing it locked |

`cargo test` runs all tests. They post nothing and need no internet.

## License

MIT, see [LICENSE](LICENSE). The subtitle font is League Spartan under the
[Open Font License](assets/fonts/OFL.txt).
