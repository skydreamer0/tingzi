<div align="center">

[繁體中文](README.md) · **English**

<img src="assets/brand/tingzi.svg" width="96" height="96" alt="The Tingzi ear-key icon">

# Tingzi｜聽字

**Speak it, then fix the wrong characters with Zhuyin.**

Traditional Chinese voice and Zhuyin (Bopomofo) input for Windows.

[![Latest release](https://img.shields.io/github/v/release/skydreamer0/tingzi?label=release)](https://github.com/skydreamer0/tingzi/releases/latest)
[![Platform](https://img.shields.io/badge/platform-Windows%2010%20%2F%2011%20x64-0078D4)](#download-and-install)
[![License](https://img.shields.io/github/license/skydreamer0/tingzi)](LICENSE)
[![Windows build](https://github.com/skydreamer0/tingzi/actions/workflows/windows.yml/badge.svg)](https://github.com/skydreamer0/tingzi/actions/workflows/windows.yml)
[![macOS build](https://github.com/skydreamer0/tingzi/actions/workflows/macos.yml/badge.svg)](https://github.com/skydreamer0/tingzi/actions/workflows/macos.yml)

[Download](https://github.com/skydreamer0/tingzi/releases/latest) ·
[Windows manual (Chinese)](windows/README.md) ·
[macOS (in progress)](macos/README.md) ·
[Report a problem](https://github.com/skydreamer0/tingzi/issues) ·
[Contributing](CONTRIBUTING.md)

</div>

![Three steps: press the recording shortcut and speak, the text appears at the cursor, fix homophones with Zhuyin](docs/images/how-it-works.svg)

Put the cursor in Notepad, a browser or any text field, press the recording shortcut and speak. When you finish, the text is inserted at the cursor. Speech recognition often picks the wrong character among Chinese homophones. When it does, switch to Tingzi's built-in Zhuyin input method and retype that character in place. You don't need another tool or a separate input method.

The app itself, its settings and the detailed manuals are in Traditional Chinese. Labels quoted below are given in Chinese with an English gloss.

## Why Tingzi

- **Voice and Zhuyin in one tool**: dictate long passages, fix homophones with Zhuyin. Once you correct a word, later dictations spell it the same way.
- **You decide where your audio goes**: recognize entirely on your own computer (local Whisper, including Breeze ASR 25, which is tuned for Taiwanese Mandarin), or use an online service you pick.
- **Built for Traditional Chinese**: Chinese punctuation is added and fillers such as 嗯 and 呃 are removed automatically. Zhuyin supports the Standard (Dachen) and Eten layouts, and long phrases are converted using context.
- **Open source**: the code is released under the MIT License. The built-in Zhuyin dictionary comes from McBopomofo's public word list.

## Download and install

| Platform | Status | How to get it |
| --- | --- | --- |
| Windows 10/11 (x64) | Preview | Download `Tingzi-Setup-<version>-x64.exe` from [Releases](https://github.com/skydreamer0/tingzi/releases/latest) (a ZIP up to 0.7.7) |
| macOS 11 or later | In progress, not yet tested on a real Mac | Voice input only, no Zhuyin; from 0.10.0 onward, download `Tingzi-<version>-macos.dmg` from [Releases](https://github.com/skydreamer0/tingzi/releases/latest) and drag it to Applications; see the [macOS notes](macos/README.md) |

**Installing on Windows**

1. Download `Tingzi-Setup-<version>-x64.exe` from [Releases](https://github.com/skydreamer0/tingzi/releases/latest).
2. Double-click it and follow the steps; choose Yes when Windows asks whether to allow changes.
3. On first launch, Tingzi guides you through choosing a microphone and a recognition method. It then waits in the system tray. Press Windows+Space to switch to 聽字・注音與語音輸入法.

While setup runs, it shows when it is unpacking files, copying files and registering the input method, or adding Tingzi to your keyboards. Setup adds Tingzi to your keyboards (adding Chinese (Taiwan) if it is missing) and downloads the Microsoft Edge WebView2 Runtime if it is missing. You don't need .NET. Running a newer installer on a computer that has Tingzi upgrades it; to uninstall, open Windows Settings → Apps → Installed apps and choose Uninstall. Versions up to 0.7.7 came as a ZIP with `InstallTingzi.cmd`. See the [Windows manual](windows/README.md) for other details.

> [!NOTE]
> This is a preview. The installer is not code-signed, so Windows may show "Windows protected your PC"; choose More info, then Run anyway. Each release includes a `.sha256` file you can use to check the download.
>
> The macOS app is signed locally only. It has no Developer ID and is not notarized by Apple, so macOS blocks it the first time; open System Settings > Privacy & Security and choose Open Anyway (on macOS 14 or earlier, right-click it in Finder and choose Open).

## Quick start

1. Click in the body of a Notepad document so the cursor is where you want the text.
2. Press **Ctrl+Alt+R** to start speaking and press it again to stop. You can also choose 開始／停止錄音 (Start/stop recording) from the system tray.
3. The text is inserted at the cursor and also copied to the clipboard.
4. If a homophone came out wrong, press **Windows+Space** and switch to 聽字・注音與語音輸入法 (Tingzi Zhuyin and Voice Input). Delete the wrong character, type its Zhuyin in place, press **↓** to choose a character, then press **Enter**.

If you'd rather hold a key while you talk and send on release, choose 按住說話，放開送出 (hold to talk, release to send) under 語音 → 錄音 (Voice → Recording). The recording shortcut can be changed on the same page. To record with Ctrl+Alt+E, turn off 用語音改寫選取的文字 (rewrite selected text by voice) first.

## Features

### First-run setup and updates

- **First-run setup**: the first time you open Tingzi, the settings window walks you through choosing and testing a microphone, choosing a recognition method, and dictating one sentence in Notepad and fixing one character with Zhuyin. You can skip any step and start again later from the 關於 (About) page.
- **Automatic updates (Windows)**: Tingzi checks for a new version at most once a day. When it finds one, it downloads and verifies the installer in the background and asks before installing; your settings and data are kept. You can turn this off on the 關於 (About) page and check manually instead. The page shows 尚無更新檢查結果 (no result yet) until a check succeeds.

### Voice input

![The recording overlay: the small mark when idle, listening, under the pointer, recognising and after copying, plus errors and retries, live captions, and the editor](docs/images/voice-bar.en.png)

- **The recording overlay**: the overlay is a small Tingzi mark, grey and half transparent at rest. Click it to start recording, and click the same spot again to stop and send. While listening, the mark turns red and its four upright strokes follow the input level; while recognising it is indigo, with a glow passing along its strokes. Rest the pointer on the mark during a dictation to see the time and 取消 (cancel), which sends nothing; words already typed into the field while you spoke stay there. Once text is typed in, the mark simply goes back to grey. If the text was only copied, the overlay shows 已複製 (copied) for about 1.5 seconds; turn off 完成後顯示結果 (show the result when done) under Voice → Recording overlay to skip it. With animation effects turned off in Windows, the mark only changes colour and stroke length, without animation.
- **Errors and retries**: the mark turns amber, with a few words about the reason and a 重試 (retry) button under it. Rest the pointer on the words for the full message. The hint hides after about four seconds, unless the pointer is over the overlay. The editable panel opens only for text that was not inserted, such as after a field change or when only a preview was kept.
- **Live captions**: set 錄音時的樣式 (recording style) under Voice → Recording overlay to 即時字幕 (live captions). The overlay stays a small mark until the first words appear, then opens beside it until the dictation ends. Captions currently need Codex online recognition with 邊講邊出字 (type as you speak) turned on; local Whisper and your own online service return text only after you stop. Captions do not open on their own when 顯示時機 (when to show) is set to 完全隱藏 (always hidden).
- **Type as you speak (experimental, off by default)**: with Codex online recognition, each time you pause, the sentence you just finished is recognized and typed into the original field, without waiting for you to stop recording.
- **When the overlay shows**: by default it appears during dictation and briefly when switching to Tingzi on Windows. Under Voice → Recording overlay, you can instead choose 完全隱藏 (always hidden), 全域顯示 (keep the small mark on screen), or 跟隨聽字輸入法 (show it only while Tingzi Zhuyin is in use; Windows). You can still open the overlay explicitly from the tray. The microphone test only shows the local input level; it does not transcribe or upload audio.
- **No pasting into the wrong field**: Tingzi checks that the original field still has focus before pasting. If you switch fields or the app cannot identify the field, you can retrieve the text from the overlay. If a write cannot be confirmed, Tingzi keeps the result in preview so you can check the field before pasting.
- **Spoken-language cleanup**: removes leading fillers such as 嗯 and 呃 and stuttered repeats, and adds Chinese punctuation, without rewriting the sentence.
- **Custom words and replacement rules**: names and terms you add are spelled correctly first. For words that are always misheard, or English capitalization, add rules of the form "what was heard → what to write".
- **Learns from your fixes**: correct a dictated word once with Zhuyin, and later dictations with the same sound will use that word.
- **AI refinement (optional, off by default)**: sends the recognized text to an OpenAI-compatible service you configure, to tidy self-corrections, filler words and punctuation. The overlay says whether each dictation was refined, history keeps the text from before refinement, and if the service fails, the original text is inserted.
- **Rewrite selected text by voice (optional, off by default)**: once an AI refinement service is set up and 用語音改寫選取的文字 is turned on, select some text, press **Ctrl+Alt+E** and say how to change it, such as "make it more polite". Press the keys again to replace the selection with the rewritten text.
- **Word groups and refinement presets**: sort your custom words into groups in 管理自訂詞 (Manage custom words), and save AI refinement as several named presets. Both can be chosen per program in 依程式設定 (Per-app settings).
- **Recording shortcut**: **Ctrl+Alt+R** by default. Change it on the settings page by pressing the combination you want; F1 to F24 can be used on their own. On Windows you can also turn on 單點右 Alt 錄音 (Tap right Alt to record) on the Voice page: tap right Alt to start and again to stop (US keyboard layout required).
- **History**: the last 50 results are kept only on your computer and can be recovered from the overlay. **Alt+Shift+Z** pastes the previous one again.
- **Per-app settings**: choose Traditional or Simplified output, cleanup, refinement, and what happens after recognition, for each program. On Windows you can also lock Tingzi Zhuyin to English in a specific program.

### Zhuyin input method

- **Built-in Zhuyin engine**: no other input method is needed. Supports the Standard (Dachen) and Eten layouts.
- **Whole-phrase conversion**: characters are chosen by how common each word is and which words usually follow each other, so 程式編輯 (program editing) doesn't become 城市編輯 (city editing).
- **Fix one character mid-phrase**: while composing, move with ← → to the character you want to change. Characters the engine is unsure of get an amber underline, and Shift+Tab jumps straight to them (coming in the next version). Tab forces a word break; while choosing, Tab shows near-sounding characters and suggestions for neighboring keys on the Daqian or ETen layout.
- **Punctuation, symbols and templates**: Full-width symbol keys add symbols to the composition. Press Enter to commit them. On the Standard (Dachen) layout, press `=` for ＝ or Shift+`=` for ＋. Press Down after a symbol to see similar symbols. When the list is closed, press Space to replace the symbol with the second entry. Press Up after a symbol or press backtick (`` ` ``) to open the symbol table. Use Tab or Shift+Tab to move through its 25 categories, including punctuation, currency, and emoji. With local learning enabled, the 常用 (Common) category lists your recent symbol-table picks first. Save frequently used addresses or replies as templates.
- **Full-width and half-width**: Half-width is the default. Press Shift+Space or click 半 on the status bar to widen the first eligible ASCII letter, digit, punctuation mark or space in the next successful commit. Preedit and Chinese-only commits do not spend it. Cancel or leave the field to return to half-width. After you switch Chinese/English or full-width/half-width, a small hint such as 中 · 半 appears briefly next to the caret. In settings you can change it to a status bar that stays at the lower right of the screen (click its 中／英, 全／半 and 繁／簡 buttons to switch) or hide it. 繁／簡 is the same choice as 輸出文字 (output script) in settings: it chooses Traditional or Simplified for both Zhuyin and voice, and does not affect the width. The input indicator on the taskbar also shows 中 or 英, drawn as a solid block when full-width is on.
- **First-key recall**: type only the first Zhuyin symbol of each character and press Space to bring back a sentence you've typed before (requires local learning).

The full key table and settings reference are in the [Windows manual](windows/README.md) (Chinese).

### Other

- **Traditional or Simplified output**: both voice results and Zhuyin text follow the setting. The overlay and the tray menu can also convert the clipboard between the two. On Windows, turn on 語音繁簡快切 (Quick script switch for voice) on the General page and press Ctrl+Shift+F12 to switch voice output in the current program between Traditional and Simplified until you leave that program.
- **Follows the system look**: dark and light modes, and the Windows accent color.
- **Settings apply immediately**: five pages (語音 Voice, 一般 General, 注音 Zhuyin, 隱私 Privacy, 關於 About), with no Save button.

## Recognition and privacy

Choose a recognition method on the 語音 (Voice) settings page. The active label shows the selected method. Where your audio goes depends on the method:

| Method | Where the audio goes | What you need |
| --- | --- | --- |
| Local Whisper | Stays on your computer | Download a model and whisper.cpp from the settings page with one click; the source, size and license are listed before downloading, and models you no longer need can be deleted; you do not need to install the Visual C++ runtime separately. With an NVIDIA GPU you can also download an acceleration package |
| Your own online service | The OpenAI-compatible transcription service you enter (for example OpenAI or Groq), along with your custom words | Your own API key, billed by that service. If the URL is `localhost`, the audio stays on your computer |
| Claude (unavailable) | Tingzi does not read Claude sign-in or send it audio | Cannot be used at present: Anthropic does not offer speech recognition to third-party apps |
| Codex online recognition (unofficial) | ChatGPT | A working Codex sign-in on this computer |

> [!WARNING]
> Codex online recognition uses [codex-asr](https://crates.io/crates/codex-asr), an unofficial third-party component that reuses the ChatGPT sign-in of Codex on this computer to transcribe your audio. It is not provided or supported by OpenAI and may stop working at any time if OpenAI changes the service. If you need it to work reliably, use local Whisper or your own online service instead.
>
> Claude is listed in settings but cannot be selected, and Tingzi does not connect to it. If you upgrade from a test build with Claude selected, transcription falls back to the online Codex service and recording audio may be sent to ChatGPT. To keep recording audio on your computer, select Local Whisper in Settings before recording.

With AI refinement on, Tingzi sends the recognized **text** (not the audio), with your custom words and any notes you wrote. With it off, nothing is sent. Rewriting selected text by voice also sends the selection and your spoken instruction to the same service. API keys are stored in Windows Credential Manager, not in the settings file. History, learned words and local learning data stay on your computer and can be cleared on the 隱私 (Privacy) page.

While automatic updates are on (關於 About page), Tingzi asks GitHub at most once a day whether a new version exists, sending only the current version number. With them off, it doesn't connect on its own.

Tingzi keeps an activity record, `tingzi-log.txt`, in your personal folder, to help with problem reports. It notes when and how a recording started (shortcut, window button or menu), which program the text was for, which method was used, how long it took, and what failed or crashed. The Zhuyin input method keeps its own record, `tingzi-ime-log.txt`, noting which programs it ran in, keys it could not take and compositions a program cut short; it never notes which keys you pressed or what you typed. It holds nothing you said or typed, no audio and no keys, and stays on your computer; past 256 KB it starts a new file and keeps only one older one. Press 回報問題… (Report a problem) on the 關於 (About) page or in the tray menu to see what a report would include and edit it. Only 到 GitHub 回報 (Report on GitHub) opens the issue page in your browser, and you decide whether to submit it.

## Documentation

The documents below are in Traditional Chinese.

| I want to… | Read |
| --- | --- |
| Install, upgrade, uninstall, or look up keys | [Windows manual](windows/README.md) |
| Build or try the macOS version in progress | [macOS notes](macos/README.md) |
| Build, test, or find my way around the source | [Developer guide](docs/development/README.md) |
| See what's planned | [General user experience spec](docs/specs/general-user-experience.md) |
| Browse everything | [Documentation index](docs/README.md) |

## Contributing

Bug reports and changes are welcome. The easiest way to report a problem is 回報問題… (Report a problem) on the 關於 (About) settings page: Tingzi gathers the version, system, settings and recent activity record, and you add the steps you took and what you expected and saw. Use made-up examples instead of real recordings or private word lists. See the [contributing guide](CONTRIBUTING.md) for the process. Please don't report security issues in public; follow the [security policy](SECURITY.md) instead.

Tingzi has two parts. `windows/` is the Windows text service (the Zhuyin input method), written in C++. `app/` is the voice window and settings, written in Rust with Tauri 2. With Rust and the Visual Studio C++ tools installed on Windows, you can start by running the voice window's tests:

```powershell
cd app/src-tauri
cargo test
```

Full build and packaging steps are in the [developer guide](docs/development/README.md).

## Acknowledgments

- [McBopomofo](https://github.com/openvanilla/McBopomofo): the built-in Zhuyin word data (MIT License)
- [whisper.cpp](https://github.com/ggml-org/whisper.cpp) and the [Whisper](https://github.com/openai/whisper) models: local speech recognition
- [Breeze ASR 25](https://huggingface.co/MediaTek-Research/Breeze-ASR-25) by MediaTek Research: a recognition model for Taiwanese Mandarin and mixed Chinese–English speech
- [codex-asr](https://crates.io/crates/codex-asr): Codex online recognition
- [Tauri](https://tauri.app/): the voice window and settings
- [Chinese Wikipedia](https://zh.wikipedia.org/): the word-pair statistics used for whole-phrase conversion (`pairs.txt`) were counted from its articles

## License

Tingzi's code is released under the [MIT License](LICENSE). The following are under their own licenses:

- The Zhuyin word data comes from McBopomofo, under the MIT License.
- The word-pair statistics in `windows/standalone-data/pairs.txt` were counted from Chinese Wikipedia and are licensed under [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/); see `pairs-NOTICE.txt` in the same folder.
- Other third-party components are listed in `THIRD-PARTY-NOTICES.txt` in the package.

Apart from the McBopomofo word data above, Tingzi contains no other input method's code or dictionaries. Tingzi is an independent project and is not affiliated with OpenAI, Microsoft or Apple.
