# 0.11 候選：工件與驗收證據

> 已封存：0.11.0 發佈前的驗收證據，內容停在當時，不代表現行版本。

## B2 本輪交付

兩個平台皆以 [`0288113`](https://github.com/skydreamer0/tingzi/commit/02881138919a674dd29ddc4f57c711d008181b3f) 建置，內版 0.11.0。安裝摘要已列出三個實際捷徑。待命時浮窗隱藏，手冊已說明可用錄音快捷鍵，亦可從系統匣或選單列叫回浮窗。候選中的 Claude 仍顯示「未開放」。

| 平台 | 工件 | 內層檔案 SHA-256 |
| --- | --- | --- |
| Windows x64 | [Tingzi-Setup-0.11.0-x64.exe](https://github.com/skydreamer0/tingzi/actions/runs/46915951484/artifacts/15626290408) | `416fdb00271a62e466abdac806dd8a13c46aead416a253084d34c0e527131af3` |
| macOS arm64／x86_64 | [Tingzi-0.11.0-macos.dmg](https://github.com/skydreamer0/tingzi/actions/runs/46915951408/artifacts/15627495657) | `620bf94b4bb4c2c9008a3979807b4a7ef4cffc0be7f98b2efe37c68c0af7b672` |

兩份 Actions 工件均已下載，比對內層檔案的 SHA-256、隨附校驗檔及 checkout SHA。[Windows CI](https://github.com/skydreamer0/tingzi/actions/runs/46915951484) 通過全新安裝、同版重裝與移除，跨版 job 略過。[macOS CI](https://github.com/skydreamer0/tingzi/actions/runs/46915951408) 通過兩架構封裝、來源、掛載與複本簽章檢查。獨立審查核對歷史供應商開關、安裝摘要及浮窗說明，指出四處文件問題，修正後逐項複核。

### 哪些工作已經完成

| 項目 | 已取得的證據 | 尚缺條件 |
| --- | --- | --- |
| Claudio → Rust | 已對照固定版 Claudio 的雲端及本機 helper、收音、暫定與定稿、按鍵、欄位更新、桌面提示與封裝。修正後的表格區分歷史同意流程與現行入口。[逐項對照](../specs/streaming-asr.md#claudio-固定版移植對照) | 純中文詞彙提升、跨 App 輸入與兩平台原生操作仍需實測。 |
| 真實服務 | Windows `51efdbe` 以 10.426 秒合成 PCM 測一輪。Ready 875 ms，從啟動至首字 2,120 ms，25 次即時更新，停錄後 547 ms 出同輪定稿，零重送。[原始紀錄](https://github.com/skydreamer0/tingzi/issues/98#issuecomment-7317664679) | 第三方程式沿用訂閱的服務接入方式仍缺。服務方限制第三方程式代用使用者的訂閱憑證。[認證規範](https://code.claude.com/docs/en/legal-and-compliance#authentication-and-credential-use) |
| App 整合 | `91ef66f` 的選擇與同意會登錄供應商；其直接後繼 `5e6caa8` 關閉正式 App 的供應商註冊。現行入口在存取憑證與開麥前返回。[關閉入口的提交](https://github.com/skydreamer0/tingzi/commit/5e6caa85a50bc3837e018da5dcd944f15cf9a35c) | 取得適用授權後，由正式安裝包驗按鍵、實體收音、放開定稿、原欄位只插一次、取消、重連及裝置交還。 |
| Windows 跨版 | 官方 0.10.0 在已有 Microsoft 注音的繁中隔離桌面也會失敗。兩個架構註冊回傳成功，新的 x64 程序查詢聽字自己的 profile 得到 `0x80004005`，COM 仍可開啟。[原始安裝紀錄](https://github.com/skydreamer0/tingzi/issues/6#issuecomment-7268631879) | 在兩個架構分別註冊後觀測跨程序可見性，用已有可還原 0.10.0 的桌面驗升級、資料保留及回退。 |
| macOS 實機 | 既有 Mac mini 的 `239f0db` 紀錄涵蓋通用工件掛載與簽章檢查。當時僅有虛擬音源，Gatekeeper 拒絕 ad hoc 工件。 | 本輪沒有連線重測實體收音、快捷鍵與權限。正式發布另需 Developer ID 簽章及公證。 |

### 與 v0.10.0 的比較

同台 Windows x64、相同 MSVC 最佳化設定、公開字典及 v0.10.0 benchmark，每版暖機後交錯五輪，每輪 9,286 鍵。正式版 `916b298` 與候選 `239f0db` 的結果表一致，兩者每鍵中位數均為 0.014 ms，全程 CPU 時間中位數均為 593.75 ms。另交錯五輪量得程序峰值工作集中位數各為 40,427,520 與 40,493,056 bytes。此次比較僅涵蓋注音引擎。兩版缺少同條件的整個語音 App 延遲、CPU 與記憶體測量；不能用歷史單輪服務資料推算效能分位數。

## 先前候選的固定快照

本頁記錄 2026-12-02 的固定快照。**已交付候選，不是發行許可。** `0.11.0-rc.1` 是驗收名稱，App／安裝器內部版本是 `0.11.0`。[PR #111](https://github.com/skydreamer0/tingzi/pull/111) 的起始產品候選 head 是 `672d76735be09453f584ef622ff9bc91d54a2c34`，base 是 `12de83cbe074eb72609eadad0f02649aa7a0802a`。文件、測具的後續修訂不是既有工件的 build SHA。請以 `git log -1 --format=%H -- docs/development/release-evidence-0.11.md` 取得這份表的修訂，不將自指 SHA 寫進檔案。

## 工件身分

| 原始工件 | 實際來源與驗證方式 | SHA-256（檔案內容） |
| --- | --- | --- |
| 已交付 Windows EXE（12,146,214 bytes） | [PR build](https://github.com/skydreamer0/tingzi/actions/runs/46847123823/job/143342146964) 實際 checkout [合成 merge `c3eee54`](https://github.com/skydreamer0/tingzi/commit/c3eee5440a69b2449c7bf96cabea313118b6f4de)，不是直接 checkout head。兩者 source tree 同為 `5a9e85680298b5a7aed819597b69c3a8958ab9d5`。原名 `Tingzi-Setup-0.11.0-x64.exe`；重算交付附件，與 build log 及交付校驗檔一致。 | `ae53619fbab9f0910e5f29940da939cfb9b9c9eae09fcaff4be54db0c0d580b4` |
| 另一個 Windows EXE（12,146,033 bytes） | [手動工作流程 build](https://github.com/skydreamer0/tingzi/actions/runs/46847113969/job/143342122725) 直接 checkout `672d767`，同名 EXE；已下載重算 EXE 並與該 job 打包輸出比對。它不是前列已交付檔案。 | `ba7e7289e80d22328aa2bf967b087a3c172831b2c8d85e9349e0cfb6e0e137f1` |
| 已交付 Mac DMG（14,800,221 bytes） | 本機 `672d767`；交付包記錄為 arm64＋x86_64、內版 0.11.0、ad hoc。已重新對 DMG 原始 bytes 計算 hash 並比對包內校驗檔。這不是 GitHub 產出的 DMG。 | `378f455f2e37988f6533f7bba6b07ab4b6e6e6c1c3ccce94d2a4c61dfc5723a2` |
| [正式 0.10.0 安裝器](https://github.com/skydreamer0/tingzi/releases/tag/v0.10.0) | 跨版起點；[測試定義](https://github.com/skydreamer0/tingzi/blob/672d76735be09453f584ef622ff9bc91d54a2c34/.github/workflows/windows.yml) 釘選此值。 | `6ec6d9eee8933d9a1e90a27cdbcba82529b81b3165c6d1e7e55d68230b6a427d` |

外層 Actions ZIP 與 EXE／平台套件的 hash 不可以互換。已交付 Windows [artifact 15587853132](https://github.com/skydreamer0/tingzi/actions/runs/46847123823/artifacts/15587853132) 外層為 `ecbb4ae48fdc69806ea069ccc286c9ab3fce0fced89fffed3431c7fed9ee02c3`，內含的可攜 ZIP 為 `91cd98620719d872aba5148e8049c128df4122236c3715aa7bfc5de1cc16f97b`。直接 checkout 的 [artifact 15587839105](https://github.com/skydreamer0/tingzi/actions/runs/46847113969/artifacts/15587839105) 外層為 `36f8fdee3bcdfcb4bebb9e0dc7e42b93492048c49b87ea5a47e476fd87502a64`，內含可攜 ZIP 為 `93b5dee7c678dc630b8af98ef4dabeeeb02de2416edb0f6e77550d7e50089ead`。安裝後 DLL／EXE 又須按各自的 manifest 比對。

本機工件的原始交付收據為 `Tingzi-0.11.0-rc.1-672d767-驗收與差異.zip`（SHA-256 `0e07b384e1894229aaf9187a0d1cff44c7f94fe168783404b58df1579b6ff44e`）；其中 `candidate.txt`、`README.md` 與兩個 `.sha256` 可對照。收據舊文以「同 SHA」簡述 Windows PR run，實際 build commit 以上表為準。包內 `changes-from-fd63012.patch` 只比較舊 B2 head `fd63012` 到候選，不能代替審 PR 所用的 `main...candidate_head`；`previous-core-resource-comparison.txt` 也是前一輪核心量測，不是本版整機基準。

## 起始工件的驗收矩陣

| 項目 | 狀態 | 環境、證據與界線 |
| --- | --- | --- |
| Windows 建置與產品守門 | PASS | GitHub Windows Server 2025 x64；兩個 build 的 login、connect、keys、草稿編輯器均退出 2。[固定來源 build log](https://github.com/skydreamer0/tingzi/actions/runs/46847113969/job/143342122725)。未測真人音訊或外部服務；產品沒有註冊 Claude 供應商，獨立 Lab 不算產品入口。 |
| Windows 全新安裝、同版重裝、移除 | PASS | [合成 merge 工件](https://github.com/skydreamer0/tingzi/actions/runs/46847123823/job/143348165603) 與[直接 checkout 的工件](https://github.com/skydreamer0/tingzi/actions/runs/46847113969/job/143349944913) 各自通過，不混用工件。 |
| R04 等待 Codex 名額時取消 | PASS | 固定來源 build：`cancelled_segment_should_leave_before_the_previous_codex_upload_finishes` 通過。不代表原 HTTP 已撤回。 |
| R14 故障注入 | PASS | 同一 build 的 `upgrade_files_test.cpp` 記錄「7 file cases and 5 binding cases passed」。暫存檔是真的，登錄結果由測具回呼控制，未動真登錄。 |
| 舊版 0.10.0 首次安裝 | FAIL | [原始 job](https://github.com/skydreamer0/tingzi/actions/runs/46847113969/job/143349944819)：GetProfile 0x80004005、InstallTingzi.cmd 退出 6。build 26100、64-bit、互動工作階段、有同 session ctfmon；該帳號無 zh-TW／內建注音，僅為線索，不足以證實唯一原因。 |
| 0.10.0 → 候選 → 0.10.0 整條跨版驗收 | BLOCKED | 舊版未安裝成功。候選升級、退回、跨版設定／詞庫／學習／模型保存 **各為 NOT RUN**；不能用同版重裝或故障注入代替。 |
| Mac 本機封裝 | PASS（原建置收據） | 原交付記錄已建立、掛載並核對通用 ad hoc DMG／版本；本次獨立核對已交付檔的 hash。不是從 /Applications 或全新機完成首次啟動。 |
| GitHub macOS | FAIL（run）／CANCELLED（job） | [run 46847123813](https://github.com/skydreamer0/tingzi/actions/runs/46847123813) 的[唯一 build](https://github.com/skydreamer0/tingzi/actions/runs/46847123813/job/143342146845) 取消，無工件。不能把本機驗證當作該 run 通過。 |
| 真麥、跨 App 輸出與 Mac 分發信任 | NOT RUN，無放行證據 | Windows／macOS 真實收音與跨 App 焦點、Mac 真實貼入／撤權、Developer ID、公證與受信任首次啟動未驗；ad hoc 不等於 Developer ID。 |

補驗要使用已具繁中注音的可拋棄 Windows，及不共用日用程式／資料的 Mac。如後續重包、簽名或換 SHA，按新工件另列身分與受影響項目，不以舊的 PASS 替代。

## Windows 工件獨立複驗

4070（Windows build 26200）沒有安裝上述 EXE。直接下載兩個 Actions artifact，分別驗外層 ZIP、安裝器、可攜 ZIP；解讀可攜 ZIP 內部與旁附的 manifest（換行正規化後內容相同），再逐檔比對大小、SHA-256。兩份各 **677／677 通過**；另外一個 ZIP entry 是內嵌 manifest 本身。兩份外部 manifest 的 SHA-256 分別為 `417a7bd5c740b027225bd42e3be5d1b9d09ff2c2437e26c548a8aecc7a8c2e56`（PR merge）、`47ac887a5b42859a948e2d638c03d651e7b25203ad21721985a5102e99ebcd97`（直接 checkout）。同 source tree 的兩個包有 8 個二進位檔不同，含兩個 TSF DLL，不能跨包驗已裝檔案。兩個安裝器的 PE 憑證表位移與長度皆為 0，未帶內嵌 Authenticode 簽章；沒有將它們列為可信任簽章發行。

從各自已核對的可攜 ZIP 執行 TingziFloat 的四個拒絕入口；每個程序使用不同的空白使用者資料目錄，不帶憑證、不取音訊。兩個版本共 **8／8** 退出碼 2、出現 Claude 專屬拒絕文字，資料目錄未新增檔案。兩個 TingziFloat 的 SHA-256 分別為 `650bcac2a8dd8dc748eea7f9ab91ec399e7409ae66888a86d2a119c400eeb5ee`、`0c08152c473f2d0933b4245aa1e4acc3b22d5f0ecda528e91841603ad4614f15`；複驗紀錄 `gate.json` SHA-256 為 `14420d30cd9d125cd80bff1f1827b6ee361d81fa816425d692a05a810b8967ce`。

另用 MSVC 2019 x64（14.29，未定義 NDEBUG），從相同產品來源編譯 `windows/upgrade_files_test.cpp`，以新暫存路徑執行。實際輸出 `7 file cases and 5 binding cases passed`、退出 0，紀錄 `r14-c.log` SHA-256 為 `1af02e14fe1bb4b7e57dd8a30833e4af0f4a84ab5d64f37cf8113f200a48f708`。此測試不安裝程式、不改系統登錄。

## M3 收尾：固定整合檢查點

已驗工件的整合建置 SHA 為 `239f0db59e8b5fa72f1f775166c91c2688741aba`，source tree `e390109de534d313ad2f92039289587491dcce56`。相對起始產品來源 `672d767` 共 7 檔變更，只涉及 Windows 跨版測具、Mac 包裝／驗證、兩平台 workflow、發布說明模板；沒有變更 app 版本、產品程式、Windows 安裝器內含檔案範圍或 Claude 守門。Mac 已將實際 SHA 寫進受 ad hoc 簽章保護的 Info.plist，所以新 DMG 要以新檔案雜湊獨立驗收；不得把較早的 DMG 登為這個 SHA 的工件。

| 驗收項 | M3 狀態 | 環境與獨立證據 |
| --- | --- | --- |
| 工作流程與版本說明 | PASS（程式審查／本機結構檢查） | 兩份 YAML 解析成功；逐 job 確認 PR 頭／dispatch 事件 SHA、Windows 下載工件須與 checkout 相符、Mac 驗封裝使用相同預期 SHA；判定不能代替 GitHub runner 結果。Windows build 不再用執行後殘留的 Git 憑證取 tags。模板不再承諾未驗過之升級保留資料。 |
| A：跨版測具 | PASS（安全自檢）；真實跨版 BLOCKED | PowerShell 5.1.26100.9818 與 7.6.9（Windows build 26200）各七筆通過：語法、未明示隔離、Local AppData 不一致或錯誤 shell 的早退，六個檔案比對與學習列，以及竄改資料、刪除檔案、錯誤學習次數被拒絕。C 用暫存資料及替身學習程式驗證測具；另以 MSVC 從兩版 learning.h 編譯隔離 harness，用 Windows 真 SQLite 寫入並以舊→新→舊讀回，3／3 讀到固定選字、DB SHA 不變。兩者皆未安裝、未碰真登錄；前文真正 0.10.0 首次安裝的 FAIL 紀錄不變。 |
| B：Mac 包裝與來源 | PASS（審查＋舊工件負例＋本機整合工件複驗） | 掛載前將 `.sha256` 綁定到這一個 DMG；只讀掛載，檢查 arm64＋x86_64、內版與來源欄位、掛載與暫存複本的簽章。作者本機來源 `a33204c` 的 DMG SHA-256 `b3771c9884be465a82f6eccbcac4d35d209f842b6cfc5c083dcdfbb71315d862`，不是整合 SHA 的工件。C 在 macOS 26.4（25E246，arm64）用 239f0db 的腳本另掛載複驗，正確雜湊通過；預期 SHA 不符、錯誤校驗檔均拒絕。ad hoc 被 `spctl` 拒絕，現有音源僅 BlackHole，不做真人麥克風或貼入驗收。另獨立掛載 239f0db 的本機整合 DMG（14,800,310 bytes，SHA-256 `b0a2f89933e8280ebd45f049515690f52457739f7e9152bea1c3ddd76229b5c6`），兩架構簽章及來源通過，直接從掛載 App 執行四個 Claude 拒絕入口 4／4；`spctl` 仍是 exit 3 拒絕。 |
| 固定整合 SHA 的 Windows CI | PASS（建置及全新流程） | [run 46896659440](https://github.com/skydreamer0/tingzi/actions/runs/46896659440)，[build](https://github.com/skydreamer0/tingzi/actions/runs/46896659440/job/143514791259)。[全新安裝／同版重裝／移除](https://github.com/skydreamer0/tingzi/actions/runs/46896659440/job/143521964038) 全數通過且下載工件 checkout 核對成功。[安裝紀錄 artifact 15615496745](https://github.com/skydreamer0/tingzi/actions/runs/46896659440/artifacts/15615496745)；跨版 job 如預期未執行。 |
| 固定整合 SHA 的 macOS CI | PASS（建置及掛載檢查） | [run 46896659619](https://github.com/skydreamer0/tingzi/actions/runs/46896659619)，[build](https://github.com/skydreamer0/tingzi/actions/runs/46896659619/job/143514791240)。build log 核對簽入 `239f0db`、雙架構與掛載／複製簽章。不是實體麥克風或公證驗收。 |

C 原始安全自檢：`m3-rollback-pwsh-5.json`（SHA-256 `12de4bc371ea6b4e2a4cc4b5663ccc2c92d82a50ab88952a4f418a2dc58dc363`）、`m3-rollback-pwsh-7.json`（`80ffd4bfb429b9b20d3089203668afcd9180348ca237d955fb47f5fa67de6baa`），以及 `workflow-structure.json`（`13dc692cda489259d52d8646e627d05024e8c87630b98735edeb4157bba604d1`）。真 SQLite 隔離紀錄 `m3-sqlite.log`（`070ea583afdf1495159a6d5a339b81cb28c409db9fe4c978bf04c5af35ca36ba`），Mac 原工件的獨立複驗 `m3-mac-check.log`（`d52bce85ce7c5d3137633be9015de6ddc7531e9d186b7ea2081f7d2d8b9084a0`）、本機整合工件複驗 `m3-mac-fixed.log`（`bcd1892b70410fb863d0ffbeb322be7478b735d1a70005c94618688ba8dc58ad`）。不把安全自檢、工程師本機封裝、跨版真實安裝、真人使用與正式發行簽章混為同一結果。

後續測具整合修訂 `8075053f71993c79684b3b542832a3fefdad95c1`（作者原始驗證提交 `4c060d8`） 只縮限自動允許真正跨版安裝為 GitHub-hosted runner，其他環境必須明示已獲准的隔離桌面。C 用 PS 5.1 和 7 各驗 self-hosted 第一關拒絕、github-hosted 能進第一關但由故意錯置的 Local AppData／錯 shell 在安裝前停止（4／4）。此修訂不改任何產品工件，原工件仍用 `239f0db` 登記；未用錯置資料目錄模擬安裝。兩份原始紀錄 `m3-runner-guard-pwsh-5.json`（`600164547f098db3441b6fb694ed7601cd8246ce297494cf8f8020e5f9cb9514`）及 `m3-runner-guard-pwsh-7.json`（`0f594089fd6c1d4950b00ff365fd2a6a47d53596b362c06af648908d68d9f37f`）。

### 固定整合工件的 SHA-256

| 來源與適用範圍 | 內層工件 SHA-256 | 外層 Actions ZIP SHA-256 |
| --- | --- | --- |
| [Windows artifact 15615536659](https://github.com/skydreamer0/tingzi/actions/runs/46896659440/artifacts/15615536659)：`Tingzi-Setup-0.11.0-x64.exe`，12,146,247 bytes，無內嵌 Authenticode | `4ebb04065e113194c4c812d9a0868092c111988bfc8730f9adca6f365347912e` | `909ef38548a9eb5266119448a0591b7d33f3a1955ac4987a7fd6b3bc54994ef9` |
| [macOS artifact 15615740790](https://github.com/skydreamer0/tingzi/actions/runs/46896659619/artifacts/15615740790)：`Tingzi-0.11.0-macos.dmg`，14,611,206 bytes，ad hoc | `9e5de4975cd21a346606b3ec47417d48c139e47168b49c2f57d9eb0e625ad09a` | `38fff3481495c8ca2e5582561e0b747dc367c34844daa810b27c3348f867832b` |
| 本機 Mac DMG：同一整合 SHA，另一次封裝，14,800,310 bytes，ad hoc | `b0a2f89933e8280ebd45f049515690f52457739f7e9152bea1c3ddd76229b5c6` | 不適用 |

兩個 Actions ZIP 均已獨立下載，外層 hash 與 Actions 回報一致、內層實檔與各自 `.sha256` 一致，`checkout-sha.txt` 均為 `239f0db59e8b5fa72f1f775166c91c2688741aba`。Windows 另核對可攜 ZIP `6223324ce757e52bb306f1d7b57bc041c77c3219a7a12cdd28156ee5e02ec39e` 與 manifest `c11477199c70edf2e88cefa27f79decef680dadef06f8fe6a72996990b0f7779`（逐檔 677／677 size、SHA-256 符合）。CI 原始 Mac log 與 C 在 Mac mini 借同一份 hosted 工件再掛載檢查均通過：掛載／複製簽章、雙架構與 Info.plist 來源。紀錄 `m3-macos-hosted-native.log`（SHA-256 `e3c52cbfb1336abf1dfd986e82b50efa364ebe8e49f11d704dab6b7c8d6851bd`）。本機工件也另外掛載複驗，兩份 Mac DMG 都不是受信任發行。C 從 Actions 核對過的可攜 ZIP 另以空白隔離環境跑四個 Windows Claude 拒絕入口：4／4 exit 2、顯示拒絕訊息、無資料寫入，紀錄 `m3-windows-gate.json`（SHA-256 `6e5feb326c9e4ba6e46e7355d53f0eb47590c828d29d62afca5ebf2f1654ecce`）。

### 交叉審查與未跑項目的重驗入口

A 審 B 的實際 checkout、簽章及精確 DMG 校驗，無阻擋問題。B 審 A 後發現 self-hosted runner 的隔離判斷過寬，由 A 加固，C 在 PowerShell 5.1 與 7 獨立驗證修正。上表的 Windows clean lifecycle 仍屬 `239f0db` 的產品工件；後續只有測具／文件改變，不另打包或沿用不同工件的雜湊。

- **Windows 跨版 BLOCKED。** 使用已授權、已設好繁中注音、沒有聽字安裝或資料的可拋棄 x64 Windows 桌面。用同一份 `239f0db` 工件組，先比對 Windows 安裝器、官方 0.10.0 安裝器及候選 ZIP manifest。以系統的 64 位 Windows PowerShell 5.1，從已整合的測具修訂執行下列命令；`installer-logs/published-rollback.jsonl` 記錄執行階段。若 0.10.0 首次安裝仍失敗，後續標 NOT RUN，不使用候選修過的 Setup 替發行版通關，也不要在日用機執行。
  ```powershell
  .\windows\test_installer.ps1 -Installer "<候選 Setup.exe>" -PreviousInstaller "<官方 0.10.0 Setup.exe>" -PreviousSha256 "6ec6d9eee8933d9a1e90a27cdbcba82529b81b3165c6d1e7e55d68230b6a427d" -CandidateManifest "<同一工件組的 manifest.json>" -DisposableRollbackHost
  ```
- **Mac 實機 NOT RUN。** 本機整合版以合成 WAV 和離線 Whisper 進入程式的預覽路徑，日誌記錄 `inserted=false`、`copied=false`；不等於目視預覽或跨 App 驗收。實機重驗要用已授權的隔離桌面、實體麥克風、現有授權或明確允許的測試 App 權限；量測可說話後的首字，核對同一 App 一次貼入、切往另一 App 不誤貼、可見預覽及取消後沒有晚到文字。未做 Developer ID 或公證，不變更 Gatekeeper。封裝重跑：checkout `239f0db` 至乾淨工作目錄，固定 `TINGZI_EXPECTED_SHA="$(git rev-parse HEAD)"` 分別執行 `bash macos/build.sh` 與 `bash macos/check_dmg.sh .build/macos/Tingzi-0.11.0-macos.dmg`。
