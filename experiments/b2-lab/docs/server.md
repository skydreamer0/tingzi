# B2 Lab：本機語音串流伺服器

輸入合成 PCM，輸出固定的示範文字。文字依**收到第幾包**產生，不由樣本內容辨識；更換語言、換成靜音都不會改變結果。它能驗證協定順序與失敗時不誤交稿，不能驗證中文準確率、Claude 訂閱權益、聲學延遲或 4070 麥克風。

## 執行與規約

```sh
cargo run --locked --bin server -- --port 0 --scenario normal --once
```

第一行 `LISTEN <PORT>` 代表 socket 已經綁定，不是辨識已就緒。請以另一個終端的 Lab CLI 連入。位址只能是 IPv4 loopback，沒有對外監聽或連接外部服務的選項。省略 `--once` 可循序重複測試；加上它則只處理一次 TCP 連線，即使該次握手被拒絕。不要額外用探測連線消耗這個名額。

| 階段 | 實驗所見 | 可據以判斷 |
|---|---|---|
| HTTP 升級前 | `/lab/v1/stream`；無效或缺少測試憑證 → 401；`lab-deny` → 403；`lab-allow` → 允許握手 | 僅為本機資源伺服器的模擬決定。錯誤路徑另回 404；有瀏覽器 Origin 則拒絕。 |
| WebSocket 就緒 | 伺服器回 `ready`；之後接收二進位訊息 | 就緒只代表本輪可以送合成音訊。 |
| PCM | 一個二進位訊息 640 bytes；合約是 mono、16 kHz、有號 16-bit、little-endian | 320 個樣本／20 ms。伺服器只驗長度；裸 PCM 沒有檔頭，不能從 640 bytes 推論實際取樣率。 |
| 暫定、分段 | 正常模式第一包後回 `interim`，第二包後回 `segment` | 分段不代表整輪結束。 |
| 停止 | 送 JSON `{"type":"stop"}`；已收至少一包才送 `final`、`completed` 再關閉 | 只在確認兩個事件符合本輪後交稿；停止收音、靜默與 TCP 關閉皆不等於完成。 |
| 取消 | 送 `{"type":"cancel"}`；回 `cancelled` 再關閉，不送 final 或 completed | 已顯示的暫定稿不是正式文字。 |

Lab 事件皆帶 `session:"lab-session"`。此固定字串是規約測試資料；每個 WebSocket 僅服務一輪，結束即關閉，不支援續傳、重播或多工，不能把固定字串當作正式產品的全域工作階段 ID。

## 四個可重現的服務行為

- **normal：** 完整回稿固定為「測試一二三，B2 Lab。」。
- **timeout：** `ready` 之後不送辨識事件，收到 stop 也不宣告完成。客戶端可按期限退出；明確取消可得到 cancelled。
- **disconnect：** 第一個合法 PCM 訊息後丟棄連線，沒有正常的關閉交握、final 或 completed。
- **error：** 第一個合法 PCM 訊息後送 `error(code=lab_fault)`，隨後關閉。這是握手**之後**的服務錯誤，不是 HTTP 401／403。

其他邊界：無音訊即要求停止（正常模式）、非 640-byte 的音訊、新規約以外的控制指令會得到不同的錯誤代碼。使用標準 WebSocket 控制幀處理 ping／pong，不把它們當作稿件。訊息／單幀上限 4 KiB；單輪至多 6000 個音訊包（120 秒等量 PCM）；讀寫閒置期限 5 秒、單連線最長 135 秒。對握手、分片及慢速傳輸同樣設限。這是受控測試伺服器，不是多租戶或可部署的驗證服務。

## 從 Claudio 學到什麼，本實驗刻意改了什麼？

| Claudio 固定版的分工 | Lab 的對應與理由 |
|---|---|
| [Swift 音訊轉換](https://github.com/ayushkumar1808/claudio/blob/e89fde01647961ce5da0d08d5ac8a9618f8cc11b/dictate.swift#L130-L162)：裝置回呼的浮點音訊轉為取樣率、聲道與位元序一致的資料 | 使用固定格式合成音訊。實驗不增加 Swift、CPAL 或第二套麥克風，也不重驗產品已存在的硬體路徑。 |
| [宿主持有子程序、緩衝與事件管道](https://github.com/ayushkumar1808/claudio/blob/e89fde01647961ce5da0d08d5ac8a9618f8cc11b/dictate.swift#L165-L195)：主程式處理錄音及畫面，Helper 擁有服務連線 | 客戶端與伺服器是獨立 Rust 程序。WebSocket 二進位用於 PCM，文字 JSON 用於狀態，不混同 Claudio 的宿主／Helper 本機 IPC 與遠端協定。 |
| [停止與資源清理](https://github.com/ayushkumar1808/claudio/blob/e89fde01647961ce5da0d08d5ac8a9618f8cc11b/dictate.swift#L577-L613)：停止與回稿分開，主程式另做逾時收尾 | 客戶端須等 finish 證據才交稿；服務沉默時只會結束本地等待，不會將逾時升格為辨識定稿。 |
| [即時顯示](https://github.com/ayushkumar1808/claudio/blob/e89fde01647961ce5da0d08d5ac8a9618f8cc11b/dictate.swift#L614-L659)：已穩定文字與可修改尾段分開 | 用三種本機原創事件分類：interim 是暫態、segment 是段落、final 是這次錄音的整輪文字，最後還需 completed。CLI 不注入任何外部應用程式。 |

本機路徑與事件格式是獨立設計，不是第三方私有服務的複刻。沒有打包 Bun、Swift 或第三方 Helper，亦未使用任何私有服務常數、產品登入資料或轉寫日誌。

## 測試憑證不是 OAuth 帳號

[OAuth 2.0（RFC 6749, §1.2）](https://www.rfc-editor.org/rfc/rfc6749#section-1.2)概念上分開「資源擁有者授權」、「授權伺服器發出存取權杖」、「資源伺服器檢查權杖」。本實驗**沒有**前兩者：不啟動登入、不發真權杖、不換碼、不更新訂閱。只在第三個位置，用兩個所有人都知道的**測試字串**覆蓋允許與拒絕的分支。實際服務必須明示可用的認證、受眾、範圍、計費及語音契約；Lab 沒有測到這些。

傳輸使用 [RFC 6455 WebSocket](https://www.rfc-editor.org/rfc/rfc6455)；401／403 的教學差異參考 [RFC 6750 §3.1](https://www.rfc-editor.org/rfc/rfc6750#section-3.1)。RFC 6750 的真實 Bearer 使用有 TLS 等安全要求；這裡的明文 ws 僅限本機且資料公開無價值，絕不可代入可用憑證。不要把 Lab 的 401／403、固定文字或本機時間當成任何供應商實測。

## 接回聽字的範圍

可把「Ready 後發包」「分段不能觸發正式插入」「Final + Completed 才交一次」「取消／逾時／斷線不插字」當作 #99 Adapter 的契約驗收。實驗不應成為日用語音引擎，也不應把測試位址改成第三方網址上線。尚需在受支援的實際服務、相符的訂閱授權與 4070 產品環境下另做驗收。
