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

[聽字 #99 `dc53a3e`](https://github.com/skydreamer0/tingzi/pull/99) 已有音訊轉換、背壓、有界緩衝、WebSocket 迴路與同輪定稿保護。本實驗的 CLI 與測試視窗直接編譯同一份 `app/src-tauri/src/recognise/session.rs`，以產品規則判定 PCM 可否送出、何時可停止及是否能交付定稿；不複製狀態機。測試視窗不會把空白定稿或分段稿當成可複製的文字。可以移回去的是服務邊界的測試案例（辨別握手失敗、取消、逾時、斷線、同輪完成）；不建議把測試假憑證、教學事件或 CLI 接到產品。未來有正式且授權的供應商介面，應在 Adapter 層翻譯它的認證及事件，沿用聽字既有音訊和輸入鏈路。

- [伺服器設計](docs/server.md)
- [客戶端設計](docs/client.md)
- `tests/end_to_end.rs`：啟動兩個真實程式、各自使用暫時 loopback port，不靠直接呼叫模擬函式代替串流。
