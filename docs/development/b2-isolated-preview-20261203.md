# B2 離線測試候選與 4070 交接

- 原始 B2 功能比較：39beeb1540ca95669c51db7d4dc9dd548ae9ca7a；保留原始工件。
- 延續基線：098337d34bfea4d9baba1721f5016ab3ec9d3ade；不重挑提交、不倒帶舊服務接入。
- 共 60 筆（含 5 筆合併），下表計該 commit 與第一親代的實際檔數，合併與子提交不重算功能。

## 保留項與邊界

- 收音：舊回呼隔離、有界預錄、握手停錄、取消、WAV 路徑轉交、音訊暫存與子程序回收。未宣稱新的 RAM、CPU、IPC 或耗電量測。
- 浮窗及設定：窄版、互斥引擎 UI、極簡／字幕、非搶焦點、切換輸入法不喚醒、歷史重新讀取，以及設定寫入與 Windows 回讀分開。
- Windows 送字及輪次：原欄位確認、有界慢欄位等待、中英文模式還原、單次正式交付及定稿共用整理；引擎特有行為保留。便攜測試版不安裝／替換 TSF，不能拿來宣稱通過跨版 TSF。
- 相依與個資：鎖定 URL、cookie 等相依與既有離線安全保護；Claude 定稿預設不保存，紀錄需獨立同意。沒有重新量測或聲稱 CVE 清零。
- Claude 程式保留，正式 Gate 不變；B2 測試功能拒絕 Claude、Codex、自選 API、潤稿與自動下載，不讀日用帳密，不送音訊或文字到這些服務。合成音檔不代表雲端可用。

## 4070 接手入口

1. 在獨立 checkout 固定提交。執行 `powershell -NoProfile -File windows/build_b2_preview.ps1 -ExpectedCommit <完整 SHA>`；只使用既有 Rust/MSVC，不啟動程式、不安裝、不覆蓋舊工件。
2. 工件在 `.build/b2-preview/<完整 SHA>/Tingzi-B2-Preview.exe`，同目錄 `manifest.json` 有來源及 EXE SHA-256。關於、設定標題區分 B2 測試與短碼，`--b2-build-info` 可讀完整碼。
3. 若要測 Whisper，只把既有的測試模型與測試執行檔複製至 `%LOCALAPPDATA%/Tingzi-B2-Preview/<完整 SHA>/whisper`，使用 `whisper-v1.9.2/Release` 及 `downloads/ggml-base.bin` 結構。不複製日用設定、帳密、資料庫或歷史。
4. 日用浮窗維持開著，對測試 EXE 執行 `--settings` 兩次，核對兩次都進測試視窗、日用版未被喚起、四十位 SHA 正確。測試版不註冊全域錄音鍵，從測試版系統匣錄音；在乾淨記事本測 WAV、麥克風、取消、快速重開、失焦、單次定稿。
5. 驗收後確認日用設定、登入項及現有視窗未被覆寫。測試 EXE 不能放進安裝器，不能替代 Windows TSF、跨版覆裝及 Claude 服務的驗收。

兩版 mutex、九個 IPC 事件、資料、Windows 測試登錄與 WebView2 設定均分流。這不是 OS 沙盒；使用者主動測試貼入時，仍會操作指定的桌面欄位及剪貼簿。

## 60 筆提交（含已撤回與文件變更）

| # | Commit | 變更摘要／現態 | 首親代差異檔數 |
|---:|---|---|---:|
| 1 | [eb59ab4](https://github.com/skydreamer0/tingzi/commit/eb59ab477b3c9d9d1a1beaba314353c7b323903a) | 限制慢速／沒有變化的 Windows 欄位等待，避免同輪卡住。 | 2 |
| 2 | [0692c26](https://github.com/skydreamer0/tingzi/commit/0692c268615754fddb1548d5070775f40414bba2) | 即時送字完成時還原原本中／英輸入狀態。 | 2 |
| 3 | [cf638b9](https://github.com/skydreamer0/tingzi/commit/cf638b9a6f9ac5ee2041a15d2fbef9fc2ca5a5e7) | 每輪只查一次慢欄位；後由 7c61e20 撤回，未保留此策略。 | 2 |
| 4 | [1e813db](https://github.com/skydreamer0/tingzi/commit/1e813db55bb264290a6e17024a2426c0881567f7) | 首次讀取先判斷慢欄位；後由 4b3d71c 撤回。 | 1 |
| 5 | [4b3d71c](https://github.com/skydreamer0/tingzi/commit/4b3d71c7efd9058f63c330b81d118e71d53a5f56) | 撤回 1e813db，避免首次讀取預標記改變原行為。 | 1 |
| 6 | [7c61e20](https://github.com/skydreamer0/tingzi/commit/7c61e204cc014c2f059dbdb4df2cd285a5bd651a) | 撤回 cf638b9，不將整輪共用讀取誤算為改善。 | 2 |
| 7 | [0c47f0a](https://github.com/skydreamer0/tingzi/commit/0c47f0af7add488b40a2f4276d58d3d86be33378) | 保留逐更新量測，階段上限設為 30 ms；不是逐輪快取。 | 2 |
| 8 | [1c1a8ad](https://github.com/skydreamer0/tingzi/commit/1c1a8add17c0de800440d5eaf76142744082bf01) | 第二次啟動轉送 WAV 時只讓 WAV 接收端消耗路徑。 | 2 |
| 9 | [c9bf1b2](https://github.com/skydreamer0/tingzi/commit/c9bf1b2b44312a0cea346b16967b467757cab7a4) | 用輪次隔離阻止舊麥克風測試回呼結束新錄音。 | 3 |
| 10 | [1e99065](https://github.com/skydreamer0/tingzi/commit/1e990650f896d67c5820e88a27dbb875289f9665) | 合併跨平台小檔案有界讀取；不代表任何服務授權。 | 4 |
| 11 | [6c0b600](https://github.com/skydreamer0/tingzi/commit/6c0b6002a713c6b3d89f415f8c6b7a47d47f1046) | 縮小 QA／遮蔽邊界的 dead-code 豁免，非產品功能變更。 | 4 |
| 12 | [750e09d](https://github.com/skydreamer0/tingzi/commit/750e09df84b958f968e73cf33400be386b5b6182) | 合併本機收音設定與輪次修改，不新增第二套探測。 | 19 |
| 13 | [421d071](https://github.com/skydreamer0/tingzi/commit/421d071d02de286d0b68f3048d715a1d4360f703) | Claude 定稿歷史使用獨立同意，未同意不存。 | 12 |
| 14 | [d6ea574](https://github.com/skydreamer0/tingzi/commit/d6ea57487ec9a68559b26a513d209b05dd6f61f8) | 合併 #110 輸入模式還原與慢欄位保護；不是新送字引擎。 | 2 |
| 15 | [ee7c8eb](https://github.com/skydreamer0/tingzi/commit/ee7c8eb2618930f12096f4c57a2630cffe75cd14) | 合併 WAV handoff，並保留舊 Reveal IPC 相容性。 | 2 |
| 16 | [fceace7](https://github.com/skydreamer0/tingzi/commit/fceace73f610c46e816f9ad8d2346818b3a1ae7a) | 補文件：舊服務真測證據不是當前候選驗收。 | 1 |
| 17 | [1aa5f81](https://github.com/skydreamer0/tingzi/commit/1aa5f8160f94a60ac5c7e3c5230178513cdfd9f5) | 記錄歷史實驗版本與語言參數；不推論辨識品質。 | 1 |
| 18 | [95fecc1](https://github.com/skydreamer0/tingzi/commit/95fecc191a820bc305f76e730b9af1bb836df738) | 避免 Claude 定稿的學習限制污染其他引擎的同字定稿。 | 1 |
| 19 | [68c4d21](https://github.com/skydreamer0/tingzi/commit/68c4d2117a46614db003554ae355eddd446aa8ca) | 串流握手期間要求停錄時保留已錄音訊及收尾。 | 6 |
| 20 | [16514e8](https://github.com/skydreamer0/tingzi/commit/16514e8870c756c48b2d3cc9e9ce8b1dcd0c5846) | 歷史認證優先序調整；本候選未重新啟用或測試該接入。 | 1 |
| 21 | [97bdfe2](https://github.com/skydreamer0/tingzi/commit/97bdfe233c99522ceb18de5c26f92e3574e527eb) | MSRV 對齊鎖定的 Tauri 依賴（Rust 1.90）。 | 1 |
| 22 | [43a88b6](https://github.com/skydreamer0/tingzi/commit/43a88b64492484053c0afa009a8c0fcf7e2b16dc) | 合併有界預錄、握手停錄及認證基礎；正式閘門維持關閉。 | 8 |
| 23 | [12de83c](https://github.com/skydreamer0/tingzi/commit/12de83cbe074eb72609eadad0f02649aa7a0802a) | 設定寫檔與 Windows 套用回讀分開呈現。 | 8 |
| 24 | [fd63012](https://github.com/skydreamer0/tingzi/commit/fd63012370bab1cb8e37f3ab01c29d87e5660b42) | 合併桌面設定回讀與 MSRV 調整，避免雙份實作。 | 9 |
| 25 | [6061052](https://github.com/skydreamer0/tingzi/commit/60610527cc5b5e5acd1f3725e4a2c436d5dbf460) | 整合兩批資源與資料健全性修正；成效不能只用合併判定。 | 53 |
| 26 | [91ef66f](https://github.com/skydreamer0/tingzi/commit/91ef66f18e70d9e14e0f7f577d6a1e591caaae02) | 為 0.11 候選建立工件接收限制與紀錄。 | 11 |
| 27 | [5e6caa8](https://github.com/skydreamer0/tingzi/commit/5e6caa85a50bc3837e018da5dcd944f15cf9a35c) | 正式 Claude 供應商未註冊時停用；保留串流程式。 | 8 |
| 28 | [dbc9914](https://github.com/skydreamer0/tingzi/commit/dbc99142f4f9f9d396a599855b6af23c27275c8f) | Windows 回退不全時保留復原檔，避免有問題就刪備份。 | 5 |
| 29 | [d983fbb](https://github.com/skydreamer0/tingzi/commit/d983fbb4145d47979f2e68027b2d0598c98190bb) | 等候先前 Codex 上傳時可取消，仍由原上傳擁有資源。 | 1 |
| 30 | [946b87a](https://github.com/skydreamer0/tingzi/commit/946b87ab1a50c7b9a41d17e53bbcecd7bed84938) | 文件分開標示保留的串流與已開放功能。 | 2 |
| 31 | [cf4510d](https://github.com/skydreamer0/tingzi/commit/cf4510d7bd4f4147c45751c29410432aba4ca59d) | 出貨程式也阻擋未開放的 Claude 編輯器回呼。 | 3 |
| 32 | [7a0d10a](https://github.com/skydreamer0/tingzi/commit/7a0d10ac46693c68f51b2bc4088c5e3ad83bf38f) | Loopback QA 適配同採樣率 PCM 借用，避免強制複製。 | 3 |
| 33 | [672d767](https://github.com/skydreamer0/tingzi/commit/672d76735be09453f584ef622ff9bc91d54a2c34) | 有界設定讀取的超大檔測具改為跨平台可寫。 | 1 |
| 34 | [815f2f4](https://github.com/skydreamer0/tingzi/commit/815f2f43d450d3b2a608c1dd88f4f69f81bbfc4d) | Windows CI 綁實際 checkout SHA，不誤用合併引用。 | 2 |
| 35 | [fbdfc83](https://github.com/skydreamer0/tingzi/commit/fbdfc83fa59a7aac63d1e77fb080feac8d83e5eb) | macOS 工件檢查預期來源提交。 | 1 |
| 36 | [04b649d](https://github.com/skydreamer0/tingzi/commit/04b649d82a16e7bc152597bb94faebfdf0ecfc5d) | 發布說明不宣稱未執行的升級已成功。 | 2 |
| 37 | [e288180](https://github.com/skydreamer0/tingzi/commit/e288180535d2f081859c1786f9337e25331d4e71) | 檢查 Mac DMG 簽署資料中的來源提交，非公證。 | 3 |
| 38 | [239f0db](https://github.com/skydreamer0/tingzi/commit/239f0db59e8b5fa72f1f775166c91c2688741aba) | 加強 Windows 回退資料與安裝身分測具；測具不等於實測通過。 | 1 |
| 39 | [8075053](https://github.com/skydreamer0/tingzi/commit/8075053f71993c79684b3b542832a3fefdad95c1) | 真升降級測具預設只能在 GitHub-hosted runner 自動跑。 | 1 |
| 40 | [7900585](https://github.com/skydreamer0/tingzi/commit/7900585ea8d83a288a521d8d848ee71f10b46c51) | 記錄固定候選工件及發布缺口，沒有程式接入變更。 | 4 |
| 41 | [648be85](https://github.com/skydreamer0/tingzi/commit/648be8549205bbb30e6835b694e096e39798be79) | 移植比較補上 Claude 供應商未開放。 | 1 |
| 42 | [acfc763](https://github.com/skydreamer0/tingzi/commit/acfc7636654e372edf446567657f81c5bcc1b5e4) | Claude 同意提示採實際設定面板文字，無接入變更。 | 1 |
| 43 | [256a82a](https://github.com/skydreamer0/tingzi/commit/256a82ab304fc79e5154775bc8505902dee82d48) | 安裝前說明將建立的開始功能表入口。 | 2 |
| 44 | [0288113](https://github.com/skydreamer0/tingzi/commit/02881138919a674dd29ddc4f57c711d008181b3f) | 浮窗隱藏時說明從哪個快捷鍵或系統匣開始。 | 6 |
| 45 | [3a866a7](https://github.com/skydreamer0/tingzi/commit/3a866a7cb27cec323de36845ae6b6105347589d1) | 文件區分歷史同意證據和現版浮窗時序。 | 4 |
| 46 | [b634ba0](https://github.com/skydreamer0/tingzi/commit/b634ba0a7c5f70e474b0950c2018faedb60ef378) | 記錄 B2 安裝證據與可用性沿革，非新程式碼。 | 2 |
| 47 | [ca61ced](https://github.com/skydreamer0/tingzi/commit/ca61cede88cb4fef72ebfab47440287358826a3a) | 承接 4070 Windows 驗證後修正，按實際差異保留。 | 12 |
| 48 | [022519e](https://github.com/skydreamer0/tingzi/commit/022519e762377d9b82a10a2c42a1c94c97e3647c) | 統一定稿格式及終態呈現，保留引擎各自交付時序。 | 2 |
| 49 | [9bba609](https://github.com/skydreamer0/tingzi/commit/9bba60905a175a9c3933d03ee97714c3b94058ff) | 更新 URL 解析依賴並固定 lockfile。 | 1 |
| 50 | [41a92e7](https://github.com/skydreamer0/tingzi/commit/41a92e74b5f8ee4f718a18f423173905d5d3345a) | 更新 cookie 相依至修補版並固定 lockfile。 | 1 |
| 51 | [af8c6d0](https://github.com/skydreamer0/tingzi/commit/af8c6d03af8333a989d9d7ed216f26a07e706da4) | 設定窄版調整，常用詞庫工具入口前移。 | 4 |
| 52 | [835ef88](https://github.com/skydreamer0/tingzi/commit/835ef88f981a8b67ea629b2ffbc1c0f1eb3acb40) | 保護原輸入欄位，分辨實際插入、複製、預覽結果。 | 7 |
| 53 | [9f027ec](https://github.com/skydreamer0/tingzi/commit/9f027ec03f0e6de61c4c343729df58db63a91c91) | 引擎設定互斥，說明共享錄音操作。 | 2 |
| 54 | [29f0f02](https://github.com/skydreamer0/tingzi/commit/29f0f02ddd527bd7aee3c5ee23f0771ef2976333) | 只有可用供應商才提示操作捷徑。 | 1 |
| 55 | [2fc362f](https://github.com/skydreamer0/tingzi/commit/2fc362fa4729b3a1e555e93c81a53c5ec335158c) | 潤稿測試送出前說清楚分享的文字。 | 1 |
| 56 | [2b43abf](https://github.com/skydreamer0/tingzi/commit/2b43abfd43cb7175f369f6c51044f6cf49a296ce) | Win+Space／輸入法切換不把閒置浮窗拉出來，保留顯式召回。 | 2 |
| 57 | [08ea59a](https://github.com/skydreamer0/tingzi/commit/08ea59a76d2818819fe6b553459f1bdec9cc5e2d) | 從歷史重開後複製不應關掉操作窗。 | 2 |
| 58 | [a2e98d7](https://github.com/skydreamer0/tingzi/commit/a2e98d7339342ac9d3eee59fa842cd01f4df2e37) | Windows 恢復浮窗時不搶焦點。 | 2 |
| 59 | [8e16222](https://github.com/skydreamer0/tingzi/commit/8e162220328396f52701cfd77d7f7388cc79b3f8) | 文件同步本輪浮窗、設定及送字變更。 | 6 |
| 60 | [098337d](https://github.com/skydreamer0/tingzi/commit/098337d34bfea4d9baba1721f5016ab3ec9d3ade) | 顯式重開歷史重新讀取最近定稿，避免過期畫面。 | 2 |
