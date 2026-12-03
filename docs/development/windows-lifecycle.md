# Windows：輸入法、語音浮窗與安裝後啟動

本候選從 601c09c 收斂，不取代 39beeb1 原始 B2 或既有日用版本。保留注音、各辨識引擎、全域語音快捷鍵及 Claude 服務閘門。

## 顯示狀態

Windows TSF 的 profile activation sink 只提供重新核對的時機。待命「跟隨」另要求目前前景執行緒／視窗擁有可核對的 TSF 編輯焦點、活躍的聽字設定檔和一般可輸入的範圍；不能用某個應用曾載入 DLL 推論目前輸入法。新版 DLL 以有生命週期的本機唯讀狀態回報，不送視窗文字，不要求開始錄音。失焦、選到其他 IME、來源不明或安全欄位時，不顯示跟隨的待命圖示。完成後的預覽、錯誤和進行中錄音由既有流程管理，切換輸入法不即席取消。短暫提示、完全隱藏、全域顯示仍可用，舊設定不轉成常駐。

對照 [OnActivated](https://learn.microsoft.com/en-us/windows/win32/api/msctf/nf-msctf-itfinputprocessorprofileactivationsink-onactivated) 與 [TSF Thread Manager](https://learn.microsoft.com/en-us/windows/win32/tsf/thread-manager)。在不同視窗層級或無可查輸入範圍的瀏覽器欄位，跟隨採保守狀態，並不阻止手動開啟、語音快捷鍵或一般注音。

## 版本與啟動回覆

安裝入口採固定的版本解析器。正常啟動以 Windows 原本安裝契約的 64 位元登錄與核對過的組件清單為準，不能從某個已載入的上版 DLL 推測目前語音程式路徑。包裝清單區分候選／正式通道、完整來源 SHA 與執行檔 SHA-256。僅當原生本機訊號接收和介面初始化成功後回報就緒；回覆只包含協定版本、PID、完整來源 SHA、正規化執行檔路徑和安裝／預覽範圍。啟動器另用 [GetNamedPipeServerProcessId](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-getnamedpipeserverprocessid) 與 OS 程序路徑核對回覆，不能只信同名、相同版號或資料列。沒有新常駐服務或新的自動下載機制。

## 驗收限制與放行

- Windows x64/x86 編譯、冷暖切入、不同輸入法前後切換、瀏覽器一般欄位／iframe／密碼欄、出現及隱藏時不搶焦點、原注音及全域快捷鍵。
- 先前正在運轉、同版號不同 SHA、重新登入、舊版 DLL 還在已開的應用程式、新開應用程式載入新版 DLL、其他預覽執行檔不得被關閉。
- 匯入、檔案替換及登錄失敗延用原回復機制。檔案先更新成功、但原使用者的新版程序尚未確認啟動時，安裝器會明確回報未確認；這尚不是已驗證的自動回退。要放行前仍須驗證可保留回復資料直到新程序驗證完成，並分開驗成功、已知失敗、結果未知及正在錄音時的行為。
- 舊 DLL 不會從別的 Windows 應用程式中強制卸載。測試時需要區分「磁碟及登錄已更新」「新開應用程式已載入新版」和「原本已開的應用程式仍持有舊 DLL」。
- GitHub 建置與隔離測具不取代 4070 本機的冷暖切換、升級回退與登入驗收；沒有用正式日用版當測試環境，不以 Draft 的安裝工件為可升級交付。
