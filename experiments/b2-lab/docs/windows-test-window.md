# Windows 串流測試窗

這是合併至聽字前的測試程式，不安裝輸入法，也不覆蓋現用版本。

1. 開啟 `B2Lab.exe`，保留預設 **Mock** 與內建 3.6 秒合成樣本。
2. 按「開始測試」。視窗先顯示暫定稿，再顯示腳本給的整輪定稿。可以提早按「停止並定稿」。
3. 再測一次，中途按「取消」。定稿欄應保持空白。
4. 也可以選一個非敏感 WAV（PCM16、16 kHz、單聲道，最長 120 秒）。程式真的把該檔的 PCM 分包送到同一程序內的 loopback WebSocket；最後不足 20 ms 的封包以零補齊。Mock 無論收到哪些樣本，都會回相同腳本文字，不是辨識 WAV 內容。

「Local」與「Claude Cloud」只顯示未接通原因，未實作的模式沒有開始按鈕可按。此版不會使用麥克風、複製到剪貼簿或寫進其他程式。顯示的首稿與完成時間是本機腳本事件的耗時，不是 ASR 延遲。

供開發者：

```powershell
cargo build --release --locked --bin B2Lab
cargo test --locked
$p = Start-Process .\target\release\B2Lab.exe -ArgumentList '--ui-smoke' -PassThru -Wait -WindowStyle Hidden
if ($p.ExitCode -ne 0) { throw "B2Lab GUI smoke failed: $($p.ExitCode)" }
```

`--ui-smoke` 建立真正的 Win32 控制項，但不顯示視窗，透過同一個事件處理驗證暫定、提早停止、整輪定稿、取消及切換 Cloud 的狀態隔離。人工可操作性與真人語音另驗。CLI 與 GUI 共用 Lab 的本機客戶端及測試伺服器；客戶端直接編譯聽字的[定稿規則](../../../app/src-tauri/src/recognise/session.rs)。Lab 內的 `src/session.rs` 只負責測試 WAV、控制按鍵與本機流程，不併入正式產品。
