# 聽字 B2 Lab：本機語音串流實驗

Windows Phase 2: [Standalone test window](docs/windows-test-window.md). Mock only; Local ASR and Claude Cloud are not connected.

這是與聽字、Claude 均分開的 Rust 教學實驗。兩支程式以真正的 TCP/WebSocket 在 `127.0.0.1` 上互通。客戶端上傳合成 PCM；伺服器依封包與控制訊息回傳**預先寫好的文字**。沒有錄音、辨識模型、外部連線、Claude API 或真實登入資料。

## 執行方式

需 Rust 1.85 以上。首次下載 Cargo 依賴需要網路，Lab 執行本身不需要外網。可先 `cargo fetch --locked`，再離線編譯和測試。

```sh
cargo test --locked --offline
cargo build --locked --offline
```

在兩個終端各執行一行。Windows 也可直接用相同 Cargo 指令：

```sh
cargo run --locked --offline --bin server -- --port 8787 --scenario normal --once
cargo run --locked --offline --bin client -- --port 8787
```

加 `--cancel` 看取消流程；或重開一次性 server，用 client 的 `--auth missing|invalid|deny` 看分別對應到 401、401、403。伺服器可選 `--scenario timeout|disconnect|error`，用預設 client 觀察每種錯誤。指定 `--port 0` 會由系統選空埠，伺服器啟動時會印出 `LISTEN <port>`。伺服器不帶 `--once` 時按 Ctrl+C 停止。

## 從這個實驗看懂 Claudio

| 階段 | Lab | 與實際產品的差別 |
| --- | --- | --- |
| 認證 | WebSocket 握手帶登記好的假值。缺少或無效回 401；值有效但無權限回 403。 | 這只示範 HTTP bearer 語義，不是 OAuth 授權伺服器，也不證明真實服務的登入、額度或權限。 |
| 編碼與上行 | 16 kHz 單聲道 PCM16LE，每 20 ms（320 samples、640 bytes）一包。 | Lab 直接生成固定音訊；沒有麥克風或重取樣。 |
| 即時稿和分段稿 | mock 收到音訊後送出文字事件；客戶端可顯示但不交付。 | 真服務的分段規則、序號、語言與文字品質需個別驗證。 |
| 停止 | client 送 stop；只在同一工作階段收到 final **加** completed 時交付一次。 | 不以靜默、分段稿或斷線代替正式定稿。 |
| 取消和錯誤 | 取消、斷線、逾時、錯誤回報，無文字交付。 | 不在背景回送，也不靠重啟偽造完成。 |

Claudio 的雲端做法可參考 [Swift 音訊擷取](https://github.com/ayushkumar1808/claudio/blob/e89fde01647961ce5da0d08d5ac8a9618f8cc11b/dictate.swift#L577-L607) 和 [Helper 的辨識事件處理](https://github.com/ayushkumar1808/claudio/blob/e89fde01647961ce5da0d08d5ac8a9618f8cc11b/helper/claudio-voice.ts#L123-L195)。Lab 使用自訂的教學事件契約與獨立程式碼，沒有複製 Claudio 的程式碼、未公開協定、登入方式或端點。

## 回到聽字 B2

[產品候選 2678792](https://github.com/skydreamer0/tingzi/commit/267879251385aede125e6e0a19a3fb897d03ecdd) 將原生音訊與現有浮窗、工作階段、定稿及安全上字接到受控的 [Provider 入口](https://github.com/skydreamer0/tingzi/blob/267879251385aede125e6e0a19a3fb897d03ecdd/app/src-tauri/src/recognise/claude.rs#L54-L104)。Lab 的 CLI 與測試視窗直接編譯同一份 [定稿規則](../../app/src-tauri/src/recognise/session.rs)，不另做狀態機。兩邊都在尾包送完後，等同輪 Final 和 Completed 才能交付；空白定稿、單一段落、逾時或斷線都不代替整輪完成。

[Claude Code 語音文件](https://code.claude.com/docs/en/voice-dictation) 說明原生客戶端上傳音訊、顯示即時稿和在提示欄定稿的使用方式，並在排障中提到 WebSocket；未公開獨立 App 可用的 PCM／封包格式與同輪事件契約。[認證文件](https://code.claude.com/docs/en/legal-and-compliance#authentication-and-credential-use) 也區分原生 Claude 登入和第三方 App 的接入。Claudio 的程式可用來對照設計，但不構成聽字的接入契約；其 README [標示 MIT](https://github.com/ayushkumar1808/claudio/blob/e89fde01647961ce5da0d08d5ac8a9618f8cc11b/README.md#L97-L99)，本實驗未複製其程式。

- **現況：** 產品未註冊 Claude Provider。Claude 選項顯示未接通，還沒開麥克風、讀入音檔或建立連線。Lab 的 401／403 是本機測例，不是 Claude 回覆。B2 的繁中、混語、Keyterms 和辨識品質皆未驗。
- **接通條件：** 有適用聽字獨立操作及既有訂閱的認證和音訊介面，並能確認 Ready、音訊尾包、暫定稿、段落與同輪定稿完成的語意；再用固定非敏感音檔驗證。不要將 Lab 的假憑證、事件或文字搬入正式產品。
- **已驗：** Lab [9de2c1d 的 Windows／Linux CI](https://github.com/skydreamer0/tingzi/actions/runs/46436923359)，以及同版 Mac mini 34 項本機測試（23 單元、11 個雙程序 loopback）。不代表真實辨識、系統輸入或安裝。

- [伺服器設計](docs/server.md)
- [客戶端設計](docs/client.md)
- `tests/end_to_end.rs`：啟動兩個真實程式、各自使用暫時 loopback port，不靠直接呼叫模擬函式代替串流。
