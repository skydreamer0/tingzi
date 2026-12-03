# Claude 語音接入：架構、停用範圍與可行方案

> 本文件前半部（第一节到第六节）是 2026-12-03 對 `601c09c`  upstream 狀態的技術評估，內容照原樣保留，重點是**為什麼不該在正式版開放**。**第七节記錄這個分支偏離了那個結論**：本分支 `local/claude-voice-enabled-20261203` 已把接入重新開啟，只供這台電腦自己建置使用。第七节的邊界條件優先於前面任何一句建議。

## 結論摘要

1. B2 的完整架構（認證、串流、~~即時稿、定稿）~~**~~在程式碼裡毫髮無損~~**~~，停用只是把 `registered()` 改成回傳 `None`。~~
2. **Claude Code 的 `/voice` 到今天仍然沒有對外接口**，且它綁定「claude.ai 帳戶登入」這個特定型態，不代表訂閱附帶一個可借用的 API。
3. **不購買額外 API 的前提下，沒有受支援的做法。** 這不是實作難度問題，是授權問題。
4. 若要合規接入，必須換一個**真正對外開放語音 API** 的供應商，並改寫 transport 層（不是 provider 登錄層）。
5. 「自己用」與「產品分發」的法律界線不同，但兩者都不能繞過「不得以非 API Key 方式自動化存取」與「不得分享帳戶憑證」這兩條。

---

## 一、原始架構（`39beeb1` 可用的 B2 版）

### 1.1 分層

```text
全域快捷鍵 / 浮窗按鈕 / 系統匣
  → main::record_key / toggle
    → claude_live::start_round
      → claude::prepare（資格檢查）
         ├─ registered() 回 None → 顯示原因，不開麥、不連線
         └─ 通過 → 取得當前錄音編號與原欄位
              → 專用執行緒 Admitted::run → Coordinator::begin_native / tick
                → CPAL（WASAPI / CoreAudio）
                → 有界 Feed/Drain → 16 kHz 單聲道 PCM16LE
                → Adapter ↔ Provider Transport（一輪一連線）
                  暫定稿 / 已確認分段 → Controls / Preview → Tauri voice-preview
                停錄 → 釋放輸入裝置 → 沖尾 → end_audio → Final → Completed
                → ConfirmedText::deliver（再核對錄音編號、焦點、原欄位）
```

### 1.2 認證（`recognise/auth.rs`）

憑證來源有兩個，**依序**嘗試：

| 順序 | 來源                                     | 說明                                           |
| -- | -------------------------------------- | -------------------------------------------- |
| 1  | `CLAUDE_CODE_OAUTH_TOKEN` 環境變數         | 由 `claude setup-token` 產生，有效期一年，文件敘述為「屬於該訂閱」 |
| 2  | Claude Code 設定目錄下的 `.credentials.json` | 只讀 `claudeAiOauth` 這個物件，不碰其他 connector 的登入   |

設計上的關鍵約束：

- **每輪重新讀取**，不快取、不寫入、不刷新。刷新由擁有登入的 Claude Code 負責。
- 有效期以 1970 年起的毫秒計，**到達或超過就算過期，沒有提前量**。
- `Bearer` 型別不能 `Display`／`Clone`／序列化，只能被寫進 header 的程式取用；釋放時覆寫記憶體。
- 錯誤分成五類且不含帳號資料：`Unreadable`、`SignedOut`、`Malformed`、`Expired`、`Rejected`。前後端都只顯示對應的固定句子。
- 日誌、問題回報、設定檔**都不寫入** token，逐字稿也不寫。

### 1.3 連線（`recognise/claude_transport.rs`）

端點與參數（Claudio `e89fde0` 對照 Claude Code 2.1.332）：

```text
wss://api.anthropic.com/api/ws/speech_to_text/voice_stream
  ?encoding=linear16
  &sample_rate=16000
  &channels=1
  &endpointing_ms=300
  &utterance_end_ms=1000
  &language={en|zh-TW}
  &use_conversation_engine=true
Authorization: Bearer <oauth token>
User-Agent: tingzi/<版本> (<os>)
x-config-keyterms: <清洗後的英文詞彙，上限 1024 bytes／50 項>
```

工程細節：

- **一輪一連線**。握手在單一背景名額完成 DNS、認證與 TLS，成功後把可移交的傳輸交給該輪。
- 期限共用同一個**絕對時間**，涵蓋 DNS、握手與後續寫入。取消時不等待執行緒 join，未移交的連線一定釋放。
- 握手階段用剩餘期限當 socket 讀取逾時；升級完成後改回 100 ms 短讀取逾時，好讓 I/O 執行緒常醒來檢查取消與計時器。
- 應用層保活：`{"type":"KeepAlive"}`，每 8 秒一次（本機證據，非服務文件）。通用 WebSocket Ping 不等於它。
- 結束命令：`{"type":"CloseStream"}`。
- 詞彙清洗照 Claude Code 的規則：逗號變空白、非 printable ASCII 全刪、連續空白收斂。**純中文詞彙因此會被刪光，不送 header。**
- 邊界：單則訊息上限 128 KB；原生佇列約 250 ms；Ready 前 PCM 上限 4 秒（128,000 bytes）。

### 1.4 即時稿與定稿（`claude_wire.rs` + `adapter.rs` + `session.rs`）

服務回傳三類事件：

| 服務 `type`            | 轉成                                                   | 語意                         |
| -------------------- | ---------------------------------------------------- | -------------------------- |
| `TranscriptInterim`  | `Event::Interim(text)`                               | 可變尾段全量快照                   |
| `TranscriptText`     | `Event::Interim` 或 `Event::Segment { sequence, .. }` | 該段定稿；`sequence` 由 1 起算，不可變 |
| `TranscriptEndpoint` | 段落端點                                                 | 封存當前暫定前段                   |

定稿規則（這是整個 B2 最講究的部分）：

- 尾段送完才可 `end_audio`。
- **只有同輪 `Final` 加明確 `Completed` 能交付一次**。空白定稿不交付。
- 逾時、錯輪、EOF、WebSocket Close 都**不能**替代定稿。
- 可挽回的內容走獨立的 `Recovered`，只顯示、不貼入、不複製、不存成確認定稿。
- 正常關閉交握在交付後獨立完成，不拖住結果。
- 交付前再核對一次錄音編號、焦點與原欄位。

### 1.5 真實服務證據（已記錄，非本輪重測）

- 握手：`zh-TW` 與 `en` 都成功，0.85–1.33 秒；假權杖回 HTTP 401 並走拒絕路徑。
- 音訊：`51efdbe` 上，一段經授權的非敏感合成音檔送到服務，收到 25 次暫定更新，停錄後 547 ms 收到同輪定稿（1/1）。
- **未涵蓋**：實體麥克風、macOS、跨 App、斷線分支、準確率與延遲分布。

---

## 二、新版保留了什麼、停用了什麼

### 2.1 停用方式（`5e6caa8`）

一次、精準、可逆的改動：

```rust
// 之前
fn registered(choices: &ClaudeDictation) -> Option<&'static dyn Approved> {
    choices.use_claude_login.then_some(&VOICE_STREAM)
}

// 之後
fn registered() -> Option<&'static dyn Approved> {
    None
}
pub(crate) fn product_available() -> bool { registered().is_some() }
```

同時把 `VOICE_STREAM`、`user_agent()`、`handshake()` 標成 `#[cfg(test)]` 或移除，`claudio_check.rs` 從 148 行縮到只剩用法說明，設定頁把 Claude 卡片改成「未開放」。

**重點：停用的是「誰有資格開這一輪」，不是「怎麼開」。**

### 2.2 保留清單（`601c09c` 與 `39beeb1` 差異為零）

| 模組                                                                                         | 保留內容                              |
| ------------------------------------------------------------------------------------------ | --------------------------------- |
| `recognise/auth.rs`                                                                        | 全部：雙來源、每輪重讀、有效期、五類錯誤、`Bearer` 保護  |
| `recognise/claude_transport.rs`                                                            | 全部：URL 組裝、期限、保活、背壓、關閉             |
| `recognise/claude_wire.rs`                                                                 | 全部：解碼與邊界檢查                        |
| `recognise/adapter.rs`                                                                     | 全部：事件轉換                           |
| `recognise/session.rs`／`coordinator.rs`／`native_coordinator.rs`／`opening.rs`／`controls.rs` | 全部：回合狀態機、Gate、PCM 上限              |
| `audio/b2/native.rs`／`source.rs`                                                           | 全部：CPAL 擁有者、原生佇列                  |
| `recognise/presentation.rs`                                                                | 全部（另有本輪 #89 修正）                   |
| `claudio_trigger.rs`／`claudio_hotkey.rs`                                                   | 保留但只在引擎為 Claude 且選了觸發鍵時作用，因此實際不啟用 |

### 2.3 現在的行為

| 入口                              | 現在的行為                                |
| ------------------------------- | ------------------------------------ |
| 設定頁 Claude 卡片                   | 顯示「未開放」與條款說明，不可選                     |
| `--claude-draft-editor`         | 印出 `PRODUCT_UNAVAILABLE` 並 `exit(2)` |
| `--claudio-check`               | 只剩用法說明                               |
| 舊的 `use_claude_login = true` 設定 | 無效。`registered()` 不看它                |
| B2 Lab（`#101`）                  | 獨立工具，共用部分定稿規則，不是產品路徑                 |

---

## 三、Claude Code 最新語音功能有沒有受支援的整合介面

**沒有。** 以下是 2026-12-03 逐條複查的結果。

### 3.1 官方文件明列的可用條件（比之前更嚴）

[語音聽寫文件](https://code.claude.com/docs/en/voice-dictation) 現在寫得很清楚：

- 只在使用者以 **claude.ai 帳戶**登入時可用。
- 若設定了 `ANTHROPIC_API_KEY`、`ANTHROPIC_AUTH_TOKEN`、`apiKeyHelper`，或改用 Bedrock／Google Cloud Agent Platform／Microsoft Foundry，`/voice` **直接不可用**。
- 對應錯誤字串：`/voice needs a Claude subscription`、`/voice isn't available with <provider>`。
- 音訊「streams your recorded audio to Anthropic's servers for transcription. Audio is not processed locally.」
- 轉寫**不消耗** message 或 token，不計入 `/usage`。

這個設計本身就說明：`/voice` 是**綁定登入型態的客戶端功能**，不是「訂閱附帶一個可呼叫的 API」。

### 3.2 可程式化的部分只有本機設定

- 使用者設定裡的 `voice.enabled`、`voice.mode`、`voice.autoSubmit`。
- `~/.claude/keybindings.json` 的 `voice:pushToTalk` 鍵位。
- 這些都只影響**本機那個 Claude Code 實例**，不能讓外部程式取得辨識結果，也沒有任何回傳管道。

### 3.3 沒有 SDK、沒有端點、沒有授權途徑

文件全文沒有 SDK、API、回傳格式或第三方呼叫方式。出現的 WebSocket 字樣只在疑難排解的錯誤訊息裡（`Voice stream error: WebSocket upgrade rejected...`）。

### 3.4 語言表不含中文

21 種：`cs da de el en es fr hi id it ja ko nl no pl pt ru sv tr uk`。沒有 `zh` 或任何中文變體。設成不支援的語言會**警告並回退英文**。

B2 送 `zh-TW` 時握手被接受，只能證明「這個 query 參數不被拒絕」，**不能證明中文辨識可用**。這點在規格文件裡已有記錄，本輪複查結果一致。

### 3.5 條款把兩條路都封住

[認證與憑證使用](https://code.claude.com/docs/en/legal-and-compliance#authentication-and-credential-use)：

> "Anthropic does not permit third-party developers to offer Claude.ai login into their own applications, or to route requests through Free, Pro, Max, or Ultra plan credentials on behalf of their users."

同一段也禁止收集、儲存或中介 Claude.ai 憑證與工作階段權杖。

[消費者條款](https://www.anthropic.com/legal/consumer-terms) 第 3 條第 7 項：

> "Except when you are accessing our Services via an Anthropic API Key or where we otherwise explicitly permit it, to access the Services through automated or non-human means, whether through a bot, script, or otherwise."

第 2 條禁止分享「Account login information, Anthropic API key, or Account credentials」。

B2 的行為——讀本機 `.credentials.json`，自己組 WebSocket 打上去——**同時踩到「非人類方式存取」與「使用他人帳戶憑證」**，即使使用者本人同意。

---

## 四、能不能用既有訂閱、不另購 API 完成整合

**不能。**

拆解「不購買額外 API」這個條件，會發現四條路全部堵死：

| 做法                                          | 結果                | 阻擋原因                              |
| ------------------------------------------- | ----------------- | --------------------------------- |
| 讀本機 Claude Code 登入，直接打 `/voice` 的 WebSocket | B2 已經實作過，作者本人用成功過 | 條款禁止；且不支援中文                       |
| 包一層 Claude Code 當子程序，從 stdout 取逐字稿          | 取不到               | `/voice` 只把文字插進輸入框，沒有可讀的事件流       |
| 用 macOS 無障礙 API 讀 Claude Code 視窗上的文字        | 技術可行但             | 屬「繞過保護措施」；延遲高、要搶焦點、無法取得「哪一段屬於哪一輪」 |
| 用訂閱的 token 打 API 做「音訊轉文字」                   | 無法                | API 沒有語音端點，模型也不吃音訊                |

最後一條特別值得強調：即使條款鬆綁，**Anthropic 的模型與 API 到現在都沒有語音輸入能力**。[API 概覽](https://docs.claude.com/en/api/overview) 的端點只有 Messages、Batches、Token Counting、Models、Files、Skills，以及 Beta 的 Agents、Sessions、Environments。多模態只有圖片。`/voice` 是 Anthropic 後端的獨立語音服務，**沒有以任何形式對外開放**。

所以這不是「還沒找到方法」，而是**服務方還沒有提供這個產品**。

---

## 五、其他符合官方規範的接入方法

### 5.1 合規路徑（需要改 transport，不是改 provider 登錄）

| 方案                                          | 是否對外開放語音 API       | 費用             | 中文支援             | 改動量                          | 評價                 |
| ------------------------------------------- | ------------------ | -------------- | ---------------- | ---------------------------- | ------------------ |
| **OpenAI `gpt-4o-transcribe`／Realtime API** | 是，有公開文件與 WebSocket | 按音訊分鐘計費        | 支援 `zh`          | 中：新增 provider + 串流 transport | 最接近 B2 架構的替代       |
| **Azure OpenAI 同款模型**                       | 是                  | 同上，另計 Azure 費用 | 支援               | 中                            | 適合企業、可走既有 Azure 合約 |
| **Google Cloud Speech-to-Text V2（串流）**      | 是，有 gRPC 串流        | 按分鐘計費          | 支援 `cmn-Hant-TW` | 中大：gRPC 而非 WebSocket         | 中文（台灣）支援完整         |
| **Deepgram／AssemblyAI**                     | 是                  | 按分鐘            | 多含中文             | 中                            | 串流延遲低，中文品質需實測      |
| **Azure Speech（語音服務）**                      | 是                  | 按分鐘            | 支援               | 中                            | 有連續辨識與中間結果         |
| **本機 Whisper（現有）**                          | 不適用                | 免費             | 支援               | **零**                        | **目前預設，建議繼續用**     |
| **使用者自備 API Key（BYOK）**                     | 視供應商               | 使用者自己付         | 視供應商             | 中                            | 聽字只做介面，費用與責任在使用者   |

**共同前提：這些都要使用者另外付費，不符合「不購買額外 API」的條件。** 若放寬這個條件，OpenAI 或 Google 的串流 API 是最直接的路。

### 5.2 不建議但技術可行的做法（列出以說明為何不做）

| 做法                        | 為何不做                  |
| ------------------------- | --------------------- |
| 恢復 B2，讀本機憑證               | 違反條款第 3 條第 7 項與憑證使用政策 |
| 讓使用者自己貼 OAuth token 進設定   | 等同代用訂閱憑證，且 token 會落盤  |
| 用瀏覽器自動化操作 claude.ai 的語音介面 | 屬自動化存取，且極不穩定          |
| 讀取 Claude Code 視窗文字       | 繞過保護措施、要搶焦點、無法配對輪次    |

### 5.3 若要推動上游開放

比較有機會的方向不是求「借訂閱」，而是求「獨立的語音 API」：

1. 在 [claude-cookbooks](https://github.com/anthropics/claude-cookbooks/issues/653) 這類既有討論裡追蹤官方動向。
2. 以「我們願意為語音 API 付費」為前提提需求，而不是「讓我們用訂閱」。
3. 若 Anthropic 推出語音 API，B2 的 `auth.rs` 要換成 API Key 來源，`claude_transport.rs` 的 URL 與參數要換，`claude_wire.rs` 的解碼要換；**`session.rs`／`coordinator.rs`／`adapter.rs`／`presentation.rs` 幾乎不用改**。這也是保留實作的價值。

---

## 六、建議

1. **產品維持關閉。** 本輪複查沒有發現任何可以改變結論的新證據，反而更明確。
2. **不要恢復 `registered()`。** 那是條款紅線，不是技術債。
3. **保留全部 Rust 實作。** 它是「未來服務方開放時」的接入點，成本已經付過，刪掉才是浪費。
4. **設定頁的說明可以更精確。** 現在的文案說「條款不允許其他程式代用」，這是對的；可以再補一句「Anthropic 目前沒有提供語音 API」，讓使用者知道不是聽字不做。
5. **若要合規語音辨識**，方向是「支援使用者自備其他供應商的 Key」，而不是 Claude。這件事該另開 issue，不在 #98 範圍內。

---

## 七、這個分支偏離了第六節（`local/claude-voice-enabled-20261203`）

第六節的結論對**分發出去的正式版**仍然成立。這一節只記錄本機自用分支做了什麼、代價是什麼、以及不讓它外洩的限制。基底是 `64fedda`（12-04 從 `601c09c` 往前疊了一層 TSF 待命提示與啟動身分驗證；兩者的 Claude 閘門狀態相同）。

### 7.1 改了什麼

| 檔案 | 改動 |
| --- | --- |
| `recognise/claude.rs` | `registered(choices)` 回復成同意閘門（看 `use_claude_login`）；`VOICE_STREAM`、`user_agent()`、`impl Approved` 解除 `#[cfg(test)]`；補回 `HANDSHAKE_HOLD` 與 `handshake()`；`product_available()` 寫死 `true`，並註明這是本分支刻意為之 |
| `claudio_check.rs` | 整套換回 `91ef66f` 的版本，`login`／`connect`／`keys` 三個實機診斷回來；`typing` 檢查本來就沒被動過 |
| `native_draft.rs` | 測試斷言 `PRODUCT_UNAVAILABLE` → `NEEDS_OPT_IN` |
| `report.rs` | 診斷報告測試斷言「此版本未開放」→「未開啟非官方整合」 |
| `app/ui/settings.html` | 拿掉 Claude 引擎按鈕寫死的 `disabled` |
| `.github/workflows/windows.yml`／`macos.yml` | `check_claude_release.py` 那一步標成 `if: false`，附「PERSONAL BRANCH ONLY，勿合併」註解；腳本本體不動 |
| `claude_live.rs` | 定稿時若從頭到尾沒定位到欄位、也確實沒寫進任何字，改走和其他引擎一樣的複製＋貼上（`confirmed.deliver(Insert, …)`）。原本是這樣一律停在預覽、浮窗因此不會自動收起來；曾經拒絕或超時的欄位仍然不重送。另外補一行 `Claude 送出：插入 …，{訊息}` 日誌——Claude 輪次原本在日誌裡只有開始／停止錄音 |
| 錄音動畫（2026-12-04） | Claude 輪次原本不發 `level` 事件，而浮窗的聲波只由 `--level` 驅動（`app/style.css` 的 `[data-state="recording"] .key-bar`），所以按下去之後 bars 是不動的——這就是「不確定有沒有錄音」的原因。現在 `audio/b2/source.rs` 的 `Drain` 記下本輪最強的一格，`recognise/coordinator.rs` 以 `take_level()` 交出，`recognise/claude.rs` 每 40 ms 發一個 `Update::Level`，`claude_live.rs` 再轉成 `main.rs::publish_level` 的 `level` 事件。同一時間按下即呼叫 `Preview::begin(id)`（`recognise/presentation.rs` 本來就要求錄音擁有者做這件事），訊息改成「錄音中，等 Claude 連線」讓頁面開始計秒 |
| 收尾等待（2026-12-04） | `recognise/claude_wire.rs`：送出 `CloseStream` 後若 1.2 秒沒有新文字，就以安定的尾稿結算，不再一路等到 5 秒的 `FINAL_DEADLINE`。仍在連續修稿時照舊等到 5 秒，完全沒收到文字仍是 `NO_DATA` 1.5 秒。結算出來的依然是回復稿（`Update::Recovered` → 寫進預覽，不自動插入），本分支沒有把未確認的文字當成服務確認過的定稿 |
| 計時日誌（2026-12-04） | `claude_live.rs` 補 `Claude 可以說話：連線 {ms}` 與 `Claude 定稿抵達：{ms}`，連同 `Claude 送出：插入 …` 一起進診斷報告。網路端的停頓要憑這些數字判斷，不要憑感覺調參數 |
| 版號 | `Cargo.toml`、`Cargo.lock`、`tauri.conf.json`、`windows/package_release.py` 寫成 `0.11.0-claude`，讓啟動日誌與設定頁看得出跑的是自用版。`parts()` 不認得預發布字串，因此檢查更新永遠不會再提示正式版（連降回 `v0.10.0` 的機率一起消掉）；`windows/upgrade.cpp` 仍指 `v0.11.0`，因為這條分支是蓋檔案而非跑安裝程式 |

**沒動的部分**：`panel.rs`、`claudio_hotkey.rs`、`main.rs`、`settings.js` 全以 `product_available()`／`claude_product_available` 為準，閘門一開就自動恢復；`PRODUCT_UNAVAILABLE` 常數與 `report.rs` 那個 match 分支留著（本分支已不會抵達），是為了讓這條分支之後還能和 main 對接。同意開關 `use_claude_login` 維持預設關閉。

### 7.2 建置與隔離執行

```bat
cd app/src-tauri
claude-personal.cmd
```

等於 `cargo build --release --locked -j 3`。`-j 3` 是必須的：這台機器以 cargo 預設並行建置會讓 rustc 隨機崩潰（`0xc0000005`，每次倒在不同 crate，2026-12-03 在本分支重現時倒在 `syn`）。腳本結尾會印出用隔離資料目錄啟動的方法（`TINGZI_RECORD_KEY`、`LOCALAPPDATA`、`WEBVIEW2_USER_DATA_FOLDER`），讓它與已安裝版並存而不共用設定與日誌。憑證走 `USERPROFILE\.claude\.credentials.json`（或 `CLAUDE_CONFIG_DIR`），覆寫 `LOCALAPPDATA` 不影响讀取。

### 7.3 界線

1. 不合併進 main、不推版本標籤、不發布、不把建置產物交給其他人——第六節的條款問題來自「分發」，自用建置不在那個範圍。
2. 不改 `CHANGELOG.md`、不改 README、不寫發行說明：本分支的變更不是發行內容，寫進去會讓它看起來像正式版功能。
3. 不把 `use_claude_login` 預設開啟、不自動下載、不自動切換引擎。
4. 權杖照舊只進 request header，不進設定檔、日誌、診斷輸出或 Issue。

### 7.4 尚未驗證

`cargo test`（400 項）與建置由本機代替 CI（這個分支不該依賴 Actions 的 Claude 斷言）。12-04 第一次實機試說：辨識有出貨、文字正確，但**跨程式插入沒發生**（就是上面那條 fallback 要處理的）、**放開之後要等一陣子才有反應**、**按下去看不到有沒有在錄音**。後兩項是這一節最後三列改動的目標，都還沒在實機上驗過：CI 只能證明協定與測試，無法證明浮窗真的動了。

驗的時候看診斷報告的三行數字，不要再憑感覺：`Claude 可以說話：連線 {ms}`（12-01 實測 839～1,330 ms）、`Claude 定稿抵達：{ms}`（放開到結算，尾稿安定時應該在 1.2 秒上下）、`Claude 送出：插入 …`。若 `定稿抵達` 還是幾秒，代表服務在 CloseStream 之後仍連續送修訂，那就得改回較長的靜音窗口或調 `endpointing_ms`，有數字才知道是哪一種。真實麥克風的一輪成功插入、快捷鍵、zh-TW 辨識品質、斷線分支與 macOS 都還沒驗。`64fedda` 帶進來的 TSF 待命提示需要新的 DLL 才會動，只蓋 `TingziFloat.exe` 時那條提示保持不出現（`Local\TingziProfileV1-*` 事件找不到即回 `false`），不影響錄音、貼入與注音。

---

## 附錄：本輪用到的官方依據

| 來源                                                                                       | 用途                                            |
| ---------------------------------------------------------------------------------------- | --------------------------------------------- |
| <https://code.claude.com/docs/en/voice-dictation>                                        | `/voice` 的可用條件、21 種語言、無第三方接口、音訊上傳             |
| <https://code.claude.com/docs/en/legal-and-compliance#authentication-and-credential-use> | 明文禁止第三方代用 Claude.ai 登入與 Free／Pro／Max／Ultra 憑證 |
| <https://www.anthropic.com/legal/consumer-terms>                                         | 第 2 條憑證不得分享；第 3 條第 7 項禁止非 API Key 的自動化存取      |
| <https://docs.claude.com/en/api/overview>                                                | 端點清單，無任何音訊／語音項                                |
| <https://docs.claude.com/en/docs/about-claude/pricing>                                   | 計價項目無語音，模型皆為文字／圖片                             |
