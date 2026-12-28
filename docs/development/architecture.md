# 語音浮窗架構

語音浮窗是 Tauri 2 程式：Rust 後端在 `app/src-tauri/`，網頁介面在 `app/ui/`，Windows 與 macOS 共用。注音輸入法是另外的 C++ 程式，見[開發者入口](README.md)的原始碼地圖。新增、改名或移除模組時，在同一個 PR 更新下表。

## 各檔案的職責

資源的持有、交接和退出責任，見[資源生命週期與開發路線](resource-lifecycle.md)。

| 位置 | 職責 |
| --- | --- |
| `app/src-tauri/src/hotkey.rs` | 錄音快捷鍵的規則：可用的鍵（字母、數字搭配輔助鍵，或 F1 到 F24）、顯示名稱、與草稿貼入和貼上上一則的衝突，以及被占用時建議的替代組合。舊版設定檔的 `Modifiers`、`RecordKey` 照常讀取；新組合存在 `Hotkey`，舊版讀不懂的組合在舊欄位寫成 Ctrl+Alt+R。 |
| `app/src-tauri/src/main.rs` | 錄音、辨識、取消的流程；全域快捷鍵、系統匣、與介面之間的事件。 |
| `app/src-tauri/src/audio.rs` | 用選定的麥克風錄音，切掉前後靜音，輸出 16 kHz 單聲道 WAV。整段、逐句與匯入 WAV 共用編碼流程。 |
| `app/src-tauri/src/recognise.rs` | 線上辨識（內建 `codex-asr`）與本機辨識（呼叫這台電腦上的 Whisper 程式）。 |
| `app/src-tauri/src/fetch.rs` | 從設定頁下載本機辨識的模型與 Whisper 程式：固定來源與 SHA-256、分段續傳、核對、試跑後才啟用。 |
| `app/src-tauri/src/deliver.rs` | 簡繁轉換、追蹤錄音開始時的視窗、複製與貼入的規則。 |
| `app/src-tauri/src/words.rs` | 自訂詞與文字範本的讀寫，以及用自訂詞校正同音字。 |
| `app/src-tauri/src/codex.rs` | 判斷鍵盤是否在 Codex 桌面版的訊息框，供 Ctrl＋Alt＋V 使用。 |
| `app/src-tauri/src/layout.rs` | 浮窗的形狀（待命與錄音時的小圖示、下方小框、橫條、編輯）與位置記憶。 |
| `app/src-tauri/src/learn.rs` | 從改字學詞：比對最近的辨識紀錄與注音新學到的詞，同音不同字就記成之後口述要套用的詞。 |
| `app/src-tauri/src/update.rs` | 自動更新：啟動後與之後每小時看一次是否已滿一天，滿了就向 GitHub Releases 查最新版（設定可關閉，關閉後只在使用者按「立即檢查」時連線）。有新版就在背景下載安裝程式、核對同一頁的 `.sha256`，不在錄音或辨識時以對話框詢問；同意後以 `/SILENT` 執行安裝程式。每次啟動最多問一次。macOS 還沒有安裝程式，改為提示到下載頁。 |
| `app/src-tauri/src/report.rs` | 回報問題：在個人資料夾寫 `tingzi-log.txt` 操作記錄（辨識方式、耗時、失敗原因、貼入結果、更新與下載失敗、程式錯誤的位置；超過 256 KB 換成 `.old` 再開新檔），不記辨識文字、錄音或金鑰。「回報問題…」組出版本、系統、設定摘要與最新 200 行記錄（和注音輸入法 `windows/journal.h` 寫的 `tingzi-ime-log.txt` 依時間合併），去掉使用者資料夾名稱、電子郵件與像金鑰的字串，讓使用者預覽、刪改後複製、存檔或開啟預填的 GitHub issue 表單（網址上限 7000 字元，超過時只放最新的記錄）。 |
| `app/src-tauri/src/refine.rs` | AI 潤稿：組成提示、把辨識出的文字送到使用者填的 OpenAI 格式服務、檢查回應；失敗時沿用原文。 |
| `app/src-tauri/src/panel.rs` | 設定視窗的讀取與儲存、麥克風測試、學習資料與自訂詞的管理。 |
| `app/src-tauri/src/settings.rs` | 偏好檔 `voice-settings.json`，格式與現有浮窗相同。 |
| `app/src-tauri/src/instance.rs` | 單一執行個體，以及第二次啟動或注音服務傳來的要求。 |
| `app/src-tauri/src/dialogs.rs`、`paths.rs` | 選檔與確認對話框；安裝資料夾與個人資料夾的位置。 |
| `app/src-tauri/src/apps.rs` | 依程式設定：依執行檔名套用不同的輸出規則，沒寫到的沿用主要設定。 |
| `app/src-tauri/src/replace.rs`、`tidy.rs` | 使用者的取代規則；整理口語（去掉猶豫音、修正標點與重複）。 |
| `app/src-tauri/src/history.rs` | 最近的辨識紀錄，只存在這台電腦。 |
| `app/src-tauri/src/secret.rs` | 自選線上服務與 AI 潤稿的金鑰，存在 Windows 認證管理員或 macOS 鑰匙圈。 |
| `app/src-tauri/src/api.rs` | 自選線上服務：以 OpenAI 格式的 `/audio/transcriptions` 送出錄音。 |
| `app/src-tauri/src/streaming_asr.rs`、`live.rs`、`streaming_preview.rs` | Codex 逐句辨識：排隊送出每一句並組成定稿、邊講邊打進原欄位、把暫定文字交給浮窗預覽。設計見[邊講邊出字規格](../specs/streaming-asr.md)。 |
| `app/src-tauri/src/record_gesture.rs` | 錄音鍵的手勢：短按一次開始、再按停止；按住則放開就停止。 |
| `app/src-tauri/src/runtime_identity.rs` | 向 Windows 啟動器證明目前執行的是哪一份程式；只提供資料，不接受命令。 |
| `app/src-tauri/src/audio/` | 錄音的細部：`denoise.rs` 降噪、`meter_lease.rs` 麥克風測試的釋放順序、`pcm.rs` 取樣率轉換、`segments.rs` 切句。`b2.rs` 與 `b2/` 屬於下方的保留實作。 |
| `app/src-tauri/src/recognise/whisper_job.rs` | 本機 Whisper 子程序與暫存錄音的生命週期。 |
| `app/src-tauri/src/paths/storage.rs` | 本機資料檔的讀寫；讀取失敗時不覆寫原檔。 |
| `claude_live.rs`、`claudio_check.rs`、`claudio_hotkey.rs`、`claudio_trigger.rs`、`live_diff.rs`、`native_draft.rs`，以及 `recognise/` 其餘檔案 | Claude 語音（B2）的保留實作，正式版未開放。分工見[B2 與既有語音核心](b2-core-alignment.md)，評估見[Claude 語音接入評估](../specs/claude-service-access.md)。 |
| `app/src-tauri/src/sys/` | 各模組用到的系統呼叫，Windows（`win.rs`、`win/`）與 macOS（`mac.rs`、`mac/`）提供同一組函式。 |
| `app/ui/` | 浮窗（`index.html`）與設定頁（`settings.html`），只顯示狀態與收集選擇。 |
| `app/tests/ui/` | 網頁介面的測試：`*.test.cjs` 驗頁面邏輯，`*-smoke.mjs` 在真正的瀏覽器裡操作頁面。放在 `app/ui/` 之外，因為 Tauri 會把 `app/ui/` 的每個檔案都嵌進程式。 |

## 辨識前的音訊處理

「語音」頁的「降噪」存在 `voice-settings.json` 的 `NoiseSuppression` 欄位。預設為 `false`，舊設定缺少此欄位時也視為關閉。整段、逐句及逐句補辨識共用開始錄音時的設定。匯入 WAV 時讀取當下的設定。

開啟時，音訊先轉成 16 kHz 單聲道，再由 `audio/denoise.rs` 取安靜的音框估計背景噪音，做頻譜減法，最後才自動增益及限幅。降噪保留取樣數量與時間對齊。語音偵測、裁切、音量回報及增益計算都使用原始訊號。關閉時沿用既有編碼流程。

## 貼入的規則

文字只貼到錄音開始時鍵盤所在的地方：

- 錄音開始時記下前景視窗、所屬程式與有游標的控制項。點浮窗自己的麥克風會把鍵盤移到浮窗，這時改用移開前的最後一個位置，貼入前再把鍵盤交還。
- 錄音到貼入之間只要切到別的視窗，就不貼入；文字留在浮窗的編輯區，並已複製到剪貼簿。
- 目標是標準 Windows 文字方塊（例如記事本）時直接寫入該控制項，不經剪貼簿；其餘程式用剪貼簿加 Ctrl＋V。
- 貼入前確認剪貼簿仍是剛寫入的文字；被其他程式改過就不貼。
- 已知限制：瀏覽器和 Electron 程式整個視窗只有一個控制項，同一視窗內換欄位無法偵測，文字會貼到目前游標所在的欄位。

## 開發與測試

```bash
cd app/src-tauri
```

```bash
cargo test
```

```bash
cargo build --release
```

- 設定環境變數 `TINGZI_RECORD_KEY` 為一個字母（例如 `T`）再啟動開發版，它會改用該字母當錄音鍵，並使用另一組執行個體名稱，可以和已安裝的版本同時執行。
- 程式執行中時，再執行一次並加上 `--show`、`--settings`、`--edit` 或 `--open-wav 音檔.wav`，要求會交給執行中的那一份。
- `Tingzi.exe --transcribe 音檔.wav` 不開視窗，直接用 Codex 線上辨識；在音檔前加上 `--local` 改用本機辨識，`--api` 改用設定裡的自選線上服務，`--codex` 明確指定 Codex。
- 正式候選的 `--claudio-check login`、`connect`、`keys` 一律以代碼 2 拒絕，不讀取登入、不開連線、也不裝 Claude 觸發鍵掛鉤。授權未確認，不開放正式接入。
- `Tingzi.exe --claudio-check typing [說明] [程式]` 是保留的本機隔離文字欄位測試，不錄音、不連網。只在明確要驗收時，讓指定的空白測試欄位成為前景；不要在日用檔案或聊天欄位執行。

## 已知限制

- 線上辨識使用這台電腦上 Codex 的登入狀態，並把錄音送到第三方服務；`codex-asr` 是非官方的用戶端。
- 麥克風以名稱辨認；0.6 以裝置代碼辨認，升級後若偏好檔裡的麥克風名稱對不上，請到設定重新選一次。
- 語音浮窗需要 Microsoft Edge WebView2 Runtime；Windows 11 內建，少數 Windows 10 需要另外安裝。
- 安裝包沒有簽章。
