# 💸 Money Printer

<p align="center">
  <img src="assets/banner.svg" alt="Money Printer" width="100%" />
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Rust-2024-B7410E?style=for-the-badge&logo=rust&logoColor=white" alt="Rust" />
  <img src="https://img.shields.io/badge/FFmpeg-007808?style=for-the-badge&logo=ffmpeg&logoColor=white" alt="FFmpeg" />
  <img src="https://img.shields.io/badge/YouTube_Shorts-FF0000?style=for-the-badge&logo=youtube&logoColor=white" alt="YouTube Shorts" />
  <img src="https://img.shields.io/badge/Instagram_Reels-E4405F?style=for-the-badge&logo=instagram&logoColor=white" alt="Instagram Reels" />
  <img src="https://img.shields.io/badge/Facebook_Reels-1877F2?style=for-the-badge&logo=facebook&logoColor=white" alt="Facebook Reels" />
</p>

Every day this program takes new long videos from the 18 channels below, cuts the best moments out of
them, adds subtitles, and posts them: **at least 10 shorts a day on each of YouTube, Instagram and
Facebook**.

> Only post what you may post. Most creators do not allow others to upload their videos, and a few
> copyright strikes close a channel. `RIGHTS_ACKNOWLEDGED=true` says that you have the right to do it.

## What it does

<img src="assets/design.svg" alt="The design of a short" width="200" align="right" />

1. **Looks for new videos** once an hour. Shorts and live streams are left out. Brand-new videos go
   first; after that every channel gets its turn. No video is used twice.
2. **Listens** to the video (Whisper) and lets an AI choose the 4 best moments of up to 60 seconds.
3. **Draws the short** in 1080×1920: the video in the middle, a blurred and darkened copy of it
   behind, and big subtitles in which the spoken word lights up. Hindi is written in Roman letters.
4. **Writes** a title, a description, a caption and hashtags for each short, and names the creator.
5. **Posts** evenly between 8:00 and 21:30 Indian time: 10 a day on YouTube, 12 on Instagram, 12 on
   Facebook. What was missed is made up for later the same day.

About a day's worth of finished shorts is always kept ready, so a day without downloads does not
stop the posting. When something is wrong (an expired key, YouTube refusing downloads, fewer than 10
shorts yesterday), the run on GitHub turns red once a day and GitHub sends you an email.

## The 18 channels

| # | Creator | Channel ID | YouTube Handle | Category |
| :---: | :--- | :--- | :--- | :--- |
| 1 | **MrBeast** | `UCX6OQ3DkcsbYNE6H8uQQuVA` | `@MrBeast` | Entertainment / Challenges |
| 2 | **Outdoor Boys** | `UCfpCQ89W9wjkHc8J_6eTbBg` | `@OutdoorBoys` | Bushcraft / Survival |
| 3 | **Nick DiGiovanni** | `UCMyOj6fhvKFMjxUCp3b_3gA` | `@NickDiGiovanni` | Culinary / Fast-Paced Cooking |
| 4 | **IShowSpeed** | `UCWsDFcIhY2DBi3GB5uykGXA` | `@IShowSpeed` | Gaming / High Energy Comedy |
| 5 | **BeastBoyShub** | `UCI86prlqXhbkREDMTaORvLQ` | `@BeastBoyShub` | Gaming / Commentary |
| 6 | **GothamChess** | `UCQHX6ViZmPsWiYSFAyS0a3Q` | `@GothamChess` | Chess Highlights / Fast Commentary |
| 7 | **Dream** | `UCTkXRDQl0luXxVQrRQvWS6w` | `@Dream` | Minecraft / Storytelling |
| 8 | **Not Your Type** | `UCKnNrlSJF_hWoBSz1lY_D7g` | `@notyourtype` | Animated Stories / Humor |
| 9 | **HardToonz** | `UCIPqzmQYnE2HyZyLkoCJ3Iw` | `@HardToonz` | Animation / Parody |
| 10 | **Samay Raina** | `UCAov2BBv1ZJav0c_yHEciAw` | `@SamayRainaOfficial` | Standup Comedy / Reality |
| 11 | **CarryMinati** | `UCj22tfcQrWG7EMEKS0qLeEg` | `@CarryMinati` | Satire / Parody / Podcasts |
| 12 | **Warangal Diaries** | `UCWSyWK6oS5VL3RrJZuWsdSA` | `@WarangalDiaries` | Regional Comedy / Skits |
| 13 | **DiscoveryChannelInd** | `UCBLF5teKEUzTN5gZ2zgR0kQ` | `@discoverychannelind` | Wild Encounters / Expeditions |
| 14 | **Shakeel Bhai** | `UCAkMKodEd1z5lDo-e0MY5WA` | `@shakeelbhaiofficial` | Street Food / Cooking Comedy |
| 15 | **Grox** | `UCK5vUVoJsEVc7JeXQ8XiX7w` | `@groxmc` | Minecraft Challenges |
| 16 | **Wemmbu** | `UCkzzNLnuM-VsATWC53ehwOQ` | `@wemmbumc` | Minecraft Battles |
| 17 | **FlameFrags** | `UCvYPobTo42NM36X7VC4dLhA` | `@flamefragsmc` | Minecraft Tournaments |
| 18 | **Donut** | `UCL6JmiMXKoXS6bpP1D3bk8g` | `@donut` | Automotive / Restoration / Racing |

Add or switch off channels in [`channels.toml`](channels.toml). All other settings are there too:
shorts per day, times, length, colors.

## Running it on GitHub

The workflow [`autopilot.yml`](.github/workflows/autopilot.yml) runs twice an hour. It needs these
[repository secrets](https://github.com/Naserkhan07/money-printer/settings/secrets/actions):

| Secret | What it is |
| :--- | :--- |
| `YOUTUBE_TOKEN_JSON` | Content of `youtube_token.json` (see below) |
| `INSTAGRAM_ACCESS_TOKEN` | Lasting key of the Facebook page that is connected to Instagram |
| `FACEBOOK_ACCESS_TOKEN` | The same key |
| `GROQ_API_KEY` | From the [Groq console](https://console.groq.com/): subtitles and texts |
| `GEMINI_API_KEY` | Optional, from [Google AI Studio](https://aistudio.google.com/app/api-keys): choosing the best moments |
| `YTDLP_COOKIES` | Content of a `cookies.txt` of a signed-in YouTube account. YouTube often refuses GitHub's computers without it, and it has to be exported again when it is out of date |

Under *Settings → Actions → General → Workflow permissions*, choose *Read and write permissions*.

**Renewing `YTDLP_COOKIES`.** YouTube can lock an account that downloads a lot, so use a spare Google
account and never the one of your channel. YouTube also replaces the login while its page stays open,
which makes an exported one useless. This way it lasts:

1. Open a private browser window and sign in to YouTube with the spare account.
2. In the same tab, open `https://www.youtube.com/robots.txt`. Keep no other private tab open.
3. Export the cookies of `youtube.com` as `cookies.txt` with a browser extension
   ([yt-dlp names some](https://github.com/yt-dlp/yt-dlp/wiki/FAQ#how-do-i-pass-cookies-to-yt-dlp)),
   and close the private window at once.
4. Paste the content into the secret.

To try it without posting: *Actions → Money Printer → Run workflow*, and tick *Practice*. That also
tests all keys. The shorts can then be downloaded from the page of the run.
While YouTube refuses the downloads, give the address of any video file to test everything else.

## Running it on your own computer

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

**Never let GitHub and your computer run at the same time**: each keeps its own notes, so everything
would be posted twice. To switch GitHub off: *Actions → Money Printer → ⋯ → Disable workflow*.

To make shorts of a certain video, add its address to `links.txt`, or put a video file into `queue/`.

## How the code is laid out

| File | Job |
| :--- | :--- |
| `engine.rs` | One round of work: what to post, which video is next, what to do when something fails |
| `schedule.rs` | How many shorts are due by which time |
| `state.rs` | The bot's memory, `state/state.json` |
| `youtube.rs` | Reading channels, and downloading with yt-dlp |
| `studio.rs` | From a video to finished shorts |
| `media.rs`, `captions.rs`, `hindi.rs` | The design, the subtitles, Hindi in Roman letters |
| `ai.rs`, `text.rs` | Whisper, choosing moments, titles, descriptions, captions |
| `platforms/` | Posting to YouTube, Instagram and Facebook |
| `dashboard.rs`, `report.rs`, `login.rs` | The dashboard, the overview, getting keys |

`cargo test` runs all tests. They post nothing and need no internet.

## License

MIT, see [LICENSE](LICENSE).
