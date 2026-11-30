# B2 本機串流驗收

在儲存庫根目錄執行：

```sh
cargo test --locked --all-targets --manifest-path app/src-tauri/qa/b2-loopback/Cargo.toml
```

這是獨立驗收目標，復用產品的音訊處理、錄音工作階段及浮窗預覽，不改日用版或安裝依賴。
每輪僅連到指定連接埠的 IPv4 loopback，傳送 16 kHz、單聲道、16 位元小端序 PCM。
服務就緒前最多暫存一秒，超量則作廢該輪。停止前先送完音訊；只有相同輪次的正式稿再加上明確完成事件，才會交付文字。取消、斷線或逾時不將暫定稿提升為正式稿。

收到應用層的 `Completed` 後，文字交付不等待 WebSocket 關閉，對端 Close 也不能取代 `Completed`。測試的傳輸擁有者在交付後呼叫 `finish_close()`，從 `Completed` 起共用 450 ms 的絕對期限：送出正常 Close，等候對端 Close，並回報是否已送出、收到的狀態碼（若有），或逾時、斷線、協定錯誤、取消。提前收到 Close 會限時回覆並中止該輪，不交付定稿。關閉證據不重送文字、不回放音訊；需要再錄時須以新工作階段重新連線。只驗本機測試對端，不代表 Claude 接通或證明真實服務的關閉行為。依據 [RFC 6455 §5.5.1](https://www.rfc-editor.org/rfc/rfc6455.html#section-5.5.1)。

測試啟動本機 WebSocket 對端，送出合成 PCM 和事先指定的文字事件，檢查資料順序、暫定稿、取消及定稿。這不是語音辨識，不開麥克風、不存音訊、不寫入使用者的應用程式，也未連到 Claude。通過不代表服務授權、中文字準確度、跨應用插字或安裝驗收通過。

以另一個程序操作本機候選（不註冊全域快捷鍵、不讀取日用設定）：

```sh
cargo run --locked --manifest-path app/src-tauri/qa/b2-loopback/Cargo.toml --example controls -- LOOPBACK_PORT
```

先提供本機 QA WebSocket 對端，將連接埠數字換入命令。每行送一個指令：`down`／`up` 使用產品的按住／快按規則；`pulse` 將 999 幀 48 kHz 雙聲道合成音訊交給原生 Rust 轉換器；先送 20 ms PCM，停錄時沖出不足一包的尾音再送停止事件；`poll` 非阻塞查詢，`next` 等待一個回應；`cancel` 作廢該輪，`quit` 關閉。每行回傳包括狀態、與浮窗相同的 `voice-preview` 資料，以及僅一次的定稿 `delivery`。目標只限標準輸出，不會觸碰桌面及剪貼簿；這些文字是對端給的測試資料，不是 Claude 辨識。直接跑 `cargo test --locked --all-targets --manifest-path app/src-tauri/qa/b2-loopback/Cargo.toml` 可自行帶起對端驗證。Windows 應用程式測試 `confirmed_round_writes_only_the_disposable_process` 另外在背景建立專用隱藏文字欄、以實際 Win32 寫入後讀回，不影響使用中的應用程式。
