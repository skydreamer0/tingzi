#include "shortcuts.h"
#include "profile.h"
#include <shlobj.h>
#include <shobjidl.h>
#include <winternl.h>
#include <filesystem>
#include <cstdint>
#include <cstddef>
#include <cstdio>
#include <cstring>
#include <memory>
#include <string>
#include <string_view>
#include <vector>

namespace fs=std::filesystem;
namespace {
struct Handle {
    HANDLE value=nullptr;
    explicit Handle(HANDLE handle=nullptr):value(handle) {}
    ~Handle(){if(*this)CloseHandle(value);}
    Handle(const Handle&)=delete;
    Handle& operator=(const Handle&)=delete;
    explicit operator bool() const {return value && value!=INVALID_HANDLE_VALUE;}
};

struct Link { const wchar_t* name; const wchar_t* args; bool retired=false; };
constexpr Link links[]={
    {L"聽字・注音與語音輸入法.lnk",L"--settings"},
    {L"聽字設定.lnk",L"--settings"},
    {L"語音浮窗.lnk",L"--show"},
    {L"注音打字板.lnk",L"",true}
};

bool pathEqual(const fs::path& a,const fs::path& b){
    return CompareStringOrdinal(a.c_str(),-1,b.c_str(),-1,TRUE)==CSTR_EQUAL;
}
bool versionFolder(std::wstring_view value) {
    if(value.empty() || value.front()!=L'v')return false;
    unsigned dots=0,run=0;
    for(wchar_t c:value.substr(1)){
        if(c>=L'0'&&c<=L'9'){if(++run>5)return false;}
        else if(c==L'.'&&run&&dots<2){++dots;run=0;}
        else return false;
    }
    return dots==2&&run;
}
bool validHandle(HANDLE handle,bool directory){
    BY_HANDLE_FILE_INFORMATION info{};
    return GetFileType(handle)==FILE_TYPE_DISK && GetFileInformationByHandle(handle,&info)
        && !(info.dwFileAttributes&FILE_ATTRIBUTE_REPARSE_POINT)
        && bool(info.dwFileAttributes&FILE_ATTRIBUTE_DIRECTORY)==directory
        && (directory||info.nNumberOfLinks==1);
}
bool ordinaryFile(const fs::path& path){
    Handle file(CreateFileW(path.c_str(),FILE_READ_ATTRIBUTES,FILE_SHARE_READ|FILE_SHARE_WRITE|FILE_SHARE_DELETE,
        nullptr,OPEN_EXISTING,FILE_FLAG_OPEN_REPARSE_POINT,nullptr));
    return file && validHandle(file.value,false);
}

// Resolve only one simple name relative to an already-open directory object. Refuse
// reparses at the native open, not just by checking a name and later reopening it.
HANDLE within(HANDLE parent,std::wstring_view leaf,ACCESS_MASK access,ULONG share,ULONG disposition,bool directory){
    using Open=NTSTATUS (NTAPI *)(PHANDLE,ACCESS_MASK,POBJECT_ATTRIBUTES,PIO_STATUS_BLOCK,PLARGE_INTEGER,ULONG,ULONG,ULONG,ULONG,PVOID,ULONG);
    using DosError=ULONG (NTAPI *)(NTSTATUS);
    const auto nt=GetModuleHandleW(L"ntdll.dll");
    const auto open=reinterpret_cast<Open>(GetProcAddress(nt,"NtCreateFile"));
    const auto toError=reinterpret_cast<DosError>(GetProcAddress(nt,"RtlNtStatusToDosError"));
    if(!open||!toError||!parent||leaf.empty()||leaf==L"."||leaf==L".."||leaf.size()>260||leaf.find_first_of(L"\\/:")!=std::wstring_view::npos){
        SetLastError(ERROR_INVALID_NAME);return INVALID_HANDLE_VALUE;
    }
    UNICODE_STRING name{};
    name.Buffer=const_cast<PWSTR>(leaf.data());
    name.Length=name.MaximumLength=static_cast<USHORT>(leaf.size()*sizeof(wchar_t));
    OBJECT_ATTRIBUTES attrs{};
    attrs.Length=sizeof(attrs);attrs.RootDirectory=parent;attrs.ObjectName=&name;
    // OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE; no absolute-name fallback.
    attrs.Attributes=0x40|0x1000;
    HANDLE result=nullptr; IO_STATUS_BLOCK io{};
    // FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_REPARSE_POINT | optional FILE_DIRECTORY_FILE.
    const ULONG options=0x20|0x200000|(directory?0x1:0x40);
    auto status=open(&result,access|SYNCHRONIZE,&attrs,&io,nullptr,FILE_ATTRIBUTE_NORMAL,share,disposition,options,nullptr,0);
    if(status<0){SetLastError(toError(status));return INVALID_HANDLE_VALUE;}
    return result;
}

// Hold every opened component without FILE_SHARE_DELETE so it cannot be renamed.
// Native relative opens anchor the next child even if directory metadata changes.
class LocalFolder {
    std::vector<HANDLE> owned;
public:
    LocalFolder()=default;
    LocalFolder(const LocalFolder&)=delete;
    ~LocalFolder(){for(auto it=owned.rbegin();it!=owned.rend();++it)CloseHandle(*it);}
    HANDLE parent() const {return owned.empty()?nullptr:owned.back();}
    bool open(const fs::path& path,bool createLeaf=false) {
        if(!path.is_absolute() || path.lexically_normal()!=path || GetDriveTypeW(path.root_path().c_str())!=DRIVE_FIXED)return false;
        const ULONG share=FILE_SHARE_READ|FILE_SHARE_WRITE;
        fs::path step=path.root_path();
        auto drive=CreateFileW(step.c_str(),FILE_READ_ATTRIBUTES|FILE_TRAVERSE,share,nullptr,
            OPEN_EXISTING,FILE_FLAG_OPEN_REPARSE_POINT|FILE_FLAG_BACKUP_SEMANTICS,nullptr);
        if(drive==INVALID_HANDLE_VALUE)return false;
        owned.push_back(drive);
        if(!validHandle(drive,true)){SetLastError(ERROR_CANT_ACCESS_FILE);return false;}
        for(const auto& piece:path.relative_path()){
            step/=piece;
            const bool leaf=step==path;
            const DWORD rights=FILE_READ_ATTRIBUTES|FILE_TRAVERSE|(leaf?FILE_LIST_DIRECTORY:0);
            // FILE_OPEN_IF may create only the final named component; all ancestors must exist.
            auto dir=within(parent(),piece.native(),rights,share,leaf&&createLeaf?3:1,true);
            if(dir==INVALID_HANDLE_VALUE)return false;
            owned.push_back(dir);
            if(!validHandle(dir,true)){SetLastError(ERROR_CANT_ACCESS_FILE);return false;}
        }
        return parent()!=nullptr;
    }
};

std::vector<BYTE> sid(HANDLE process) {
    HANDLE raw=nullptr;
    if(!OpenProcessToken(process,TOKEN_QUERY,&raw))return {};
    Handle token(raw);
    DWORD needed=0;
    GetTokenInformation(token.value,TokenUser,nullptr,0,&needed);
    if(!needed || needed>64*1024)return {};
    std::vector<BYTE> buffer(needed);
    if(!GetTokenInformation(token.value,TokenUser,buffer.data(),needed,&needed))return {};
    return buffer;
}
bool sameDesktopUser(){
    auto shell=GetShellWindow();
    DWORD pid=0,shellSession=0,ourSession=0;
    if(!shell || !GetWindowThreadProcessId(shell,&pid) || !ProcessIdToSessionId(pid,&shellSession)
        || !ProcessIdToSessionId(GetCurrentProcessId(),&ourSession) || shellSession!=ourSession)return false;
    Handle process(OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION,FALSE,pid));
    if(!process)return false;
    auto owner=sid(process.value), caller=sid(GetCurrentProcess());
    return !owner.empty()&&!caller.empty()
        && EqualSid(reinterpret_cast<TOKEN_USER*>(owner.data())->User.Sid,reinterpret_cast<TOKEN_USER*>(caller.data())->User.Sid);
}

fs::path programRoot(){
    wchar_t path[32768]{};DWORD bytes=sizeof(path);
    if(RegGetValueW(HKEY_LOCAL_MACHINE,L"SOFTWARE\\Microsoft\\Windows\\CurrentVersion",L"ProgramFilesDir",
        RRF_RT_REG_SZ|RRF_SUBKEY_WOW6464KEY,nullptr,path,&bytes))return {};
    return fs::path(path)/L"Tingzi";
}
fs::path registered(const fs::path& root){
    wchar_t cls[40]{};StringFromGUID2(serviceId,cls,40);
    std::wstring key=std::wstring(L"SOFTWARE\\Classes\\CLSID\\")+cls+L"\\InprocServer32";
    wchar_t value[32768]{};DWORD size=sizeof(value);
    if(RegGetValueW(HKEY_LOCAL_MACHINE,key.c_str(),nullptr,RRF_RT_REG_SZ|RRF_SUBKEY_WOW6464KEY,nullptr,value,&size))return {};
    fs::path dll(value), folder=dll.parent_path();
    if(!pathEqual(dll.filename(),L"TingziTextService64.dll") ||
        !pathEqual(folder.parent_path(),root) || !versionFolder(folder.filename().native()))return {};
    return folder;
}
enum class Binding {Absent, Expected, Other};
Binding classifyBinding(LSTATUS open,LSTATUS read,const fs::path& actual,const fs::path& expected) {
    if(open==ERROR_FILE_NOT_FOUND||open==ERROR_PATH_NOT_FOUND)return Binding::Absent;
    return open==ERROR_SUCCESS&&read==ERROR_SUCCESS&&pathEqual(actual,expected)?Binding::Expected:Binding::Other;
}
bool removablePair(Binding x64,Binding x86,bool alreadyGone=false) {
    return (x64==Binding::Absent&&x86==Binding::Absent)||
           (!alreadyGone&&x64==Binding::Expected&&x86==Binding::Expected);
}
Binding readBinding(REGSAM view,const fs::path& expected) {
    wchar_t guid[40]{};StringFromGUID2(serviceId,guid,40);
    const auto key=std::wstring(L"SOFTWARE\\Classes\\CLSID\\")+guid+L"\\InprocServer32";
    HKEY handle=nullptr;
    const auto opened=RegOpenKeyExW(HKEY_LOCAL_MACHINE,key.c_str(),0,KEY_QUERY_VALUE|view,&handle);
    wchar_t name[32768]{};DWORD n=sizeof(name);LSTATUS result=ERROR_INVALID_DATA;
    if(opened==ERROR_SUCCESS){result=RegGetValueW(handle,nullptr,nullptr,RRF_RT_REG_SZ,nullptr,name,&n);RegCloseKey(handle);}
    return classifyBinding(opened,result,name,expected);
}
bool knownShortcutVersion(const fs::path& folder,const fs::path& root,const fs::path& active){
    if(!pathEqual(folder.parent_path(),root))return false;
    if(!active.empty() && pathEqual(folder,active))return true;
    // Match the release directories the existing upgrade/uninstall code can identify.
    for (const auto* known : {L"v0.6.0",L"v0.6.1",L"v0.6.2",L"v0.6.3",L"v0.6.4",L"v0.6.5",L"v0.6.6",
        L"v0.7.0",L"v0.7.1",L"v0.7.2",L"v0.7.3",L"v0.7.4",L"v0.7.5",L"v0.7.6",L"v0.7.7",L"v0.8.0",L"v0.9.0",L"v0.10.0"})
        if(pathEqual(folder.filename(),known))return true;
    return false;
}
bool ownedTarget(const fs::path& target,const fs::path& root,const fs::path& active,const Link& link){
    if(!target.is_absolute()||target!=target.lexically_normal())return false;
    fs::path folder=target.parent_path();
    if(link.retired) {
        return pathEqual(target.filename(),L"TingziPad.exe")
            && (pathEqual(folder,root) || knownShortcutVersion(folder,root,active));
    }
    if(!pathEqual(target.filename(),L"TingziFloat.exe") || !pathEqual(folder.filename(),L"TingziFloat"))return false;
    folder=folder.parent_path();
    return pathEqual(folder,root) || knownShortcutVersion(folder,root,active);
}

ComPtr<IShellLinkW> shellLink() {
    ComPtr<IShellLinkW> link;
    if(FAILED(CoCreateInstance(CLSID_ShellLink,nullptr,CLSCTX_INPROC_SERVER,IID_PPV_ARGS(&link))))return {};
    return link;
}
bool readLink(HANDLE file,fs::path& target,std::wstring& args) {
    LARGE_INTEGER size{};
    // Only local, regular, bounded files. Load the exact open file into a memory stream.
    if(!validHandle(file,false) || !GetFileSizeEx(file,&size) || size.QuadPart<1 || size.QuadPart>64*1024)return false;
    std::vector<BYTE> bytes(static_cast<size_t>(size.QuadPart));
    DWORD got=0;
    if(!ReadFile(file,bytes.data(),static_cast<DWORD>(bytes.size()),&got,nullptr) || got!=bytes.size())return false;
    ComPtr<IStream> stream; auto link=shellLink(); ComPtr<IPersistStream> load;
    if(!link || FAILED(CreateStreamOnHGlobal(nullptr,TRUE,&stream)) ||
        FAILED(stream->Write(bytes.data(),got,nullptr)) || FAILED(stream->Seek({},STREAM_SEEK_SET,nullptr)) ||
        FAILED(link.As(&load)) || FAILED(load->Load(stream.Get())))return false;
    wchar_t path[32768]{},arguments[512]{};
    // SLGP_RAWPATH and no Resolve(): do not search, consult tracking, or launch the target.
    if(link->GetPath(path,32768,nullptr,SLGP_RAWPATH)!=S_OK || FAILED(link->GetArguments(arguments,512)))return false;
    target=path;args=arguments;
    return !target.empty()&&args.size()<511;
}
bool markDelete(HANDLE file) {
    FILE_DISPOSITION_INFO disposition{TRUE};
    return SetFileInformationByHandle(file,FileDispositionInfo,&disposition,sizeof(disposition))!=0;
}
// FILE_RENAME_INFORMATION: for a simple same-directory name the native contract
// uses a null RootDirectory. The already-open source anchors the parent. Never
// let a Win32 wrapper expand the name relative to the process working directory.
bool takeName(HANDLE file,std::wstring_view destination) {
    using SetInfo=NTSTATUS (NTAPI *)(HANDLE,PIO_STATUS_BLOCK,PVOID,ULONG,FILE_INFORMATION_CLASS);
    using DosError=ULONG (NTAPI *)(NTSTATUS);
    const auto nt=GetModuleHandleW(L"ntdll.dll");
    const auto set=reinterpret_cast<SetInfo>(GetProcAddress(nt,"NtSetInformationFile"));
    const auto dos=reinterpret_cast<DosError>(GetProcAddress(nt,"RtlNtStatusToDosError"));
    if(!set||!dos){SetLastError(ERROR_PROC_NOT_FOUND);return false;}
    if(destination.empty()||destination.size()>255||destination==L"."||destination==L".."||
        destination.find_first_of(L"\\/:")!=std::wstring_view::npos||destination.find(L'\0')!=std::wstring_view::npos){
        SetLastError(ERROR_INVALID_NAME);return false;
    }
    const ULONG bytes=static_cast<ULONG>(destination.size()*sizeof(wchar_t));
    // The documented native structure and this Win32 layout have the same prefix.
    alignas(FILE_RENAME_INFO) std::byte storage[sizeof(FILE_RENAME_INFO)+255*sizeof(wchar_t)]{};
    auto* info=reinterpret_cast<FILE_RENAME_INFO*>(storage);
    info->ReplaceIfExists=FALSE;info->RootDirectory=nullptr;info->FileNameLength=bytes;
    memcpy(info->FileName,destination.data(),bytes);
    IO_STATUS_BLOCK io{};
    constexpr auto renameClass=static_cast<FILE_INFORMATION_CLASS>(10); // FileRenameInformation
    const auto status=set(file,&io,info,sizeof(FILE_RENAME_INFO)+bytes,renameClass);
    if(status>=0)return true;
    SetLastError(dos(status));return false;
}
bool writeLink(HANDLE file,const fs::path& target,const Link& item){
    auto link=shellLink(); ComPtr<IPersistStream> save; ComPtr<IStream> stream;
    if(!link || FAILED(link->SetPath(target.c_str())) || FAILED(link->SetArguments(item.args)) ||
        FAILED(link->SetWorkingDirectory(target.parent_path().c_str())) ||
        FAILED(link.As(&save)) || FAILED(CreateStreamOnHGlobal(nullptr,TRUE,&stream)) ||
        FAILED(save->Save(stream.Get(),TRUE)))return false;
    STATSTG stats{};
    if(FAILED(stream->Stat(&stats,STATFLAG_NONAME)) || stats.cbSize.QuadPart<1 || stats.cbSize.QuadPart>64*1024 ||
        FAILED(stream->Seek({},STREAM_SEEK_SET,nullptr)))return false;
    const auto count=static_cast<DWORD>(stats.cbSize.QuadPart);
    std::vector<BYTE> bytes(count);
    ULONG got=0; DWORD written=0;
    return stream->Read(bytes.data(),count,&got)==S_OK && got==count
        && WriteFile(file,bytes.data(),count,&written,nullptr) && written==count && FlushFileBuffers(file);
}
// Uninstall preservation uses the same anchored file operations as shortcuts.
// Never overwrite a prior backup (including a different version's local words).
bool rewindFile(HANDLE file) {
    return SetFilePointerEx(file,{},nullptr,FILE_BEGIN)!=0;
}
bool compareBackup(HANDLE original,HANDLE saved,bool& equal) {
    equal=false;
    if(!rewindFile(original)||!rewindFile(saved))return false;
    BYTE a[64*1024],b[64*1024];
    for(;;) {
        DWORD na=0,nb=0;
        if(!ReadFile(original,a,sizeof(a),&na,nullptr)||!ReadFile(saved,b,sizeof(b),&nb,nullptr))return false;
        if(na!=nb || memcmp(a,b,na)!=0)return true;
        if(!na){equal=true;return true;}
    }
}
bool backupWordFile(HANDLE source,const fs::path& destination,std::wstring_view leaf) {
    Handle input(within(source,leaf,GENERIC_READ,FILE_SHARE_READ,1,false));
    if(!input)return GetLastError()==ERROR_FILE_NOT_FOUND;
    if(!validHandle(input.value,false))return false;
    LocalFolder out;
    if(!out.open(destination,true))return false;

    std::wstring name;
    constexpr unsigned maxCandidates=100;
    for(unsigned i=0;i<maxCandidates;++i) {
        name=leaf;
        if(i)name+=L".saved-"+std::to_wstring(i);
        Handle old(within(out.parent(),name,GENERIC_READ,FILE_SHARE_READ,1,false));
        if(old){
            bool equal=false;
            if(!validHandle(old.value,false)||!compareBackup(input.value,old.value,equal))return false;
            if(equal)return true;
            continue;
        }
        if(GetLastError()!=ERROR_FILE_NOT_FOUND)return false;
        GUID token{};
        if(FAILED(CoCreateGuid(&token)))return false;
        wchar_t unique[40]{};StringFromGUID2(token,unique,40);
        const auto draftName=std::wstring(L".tingzi-backup-")+unique+L".tmp";
        Handle draft(within(out.parent(),draftName,GENERIC_READ|GENERIC_WRITE|DELETE,0,2,false));
        if(!draft)return false;
        struct PendingCopy {HANDLE file;~PendingCopy(){if(file)markDelete(file);}} pending{draft.value};
        if(!rewindFile(input.value))return false;
        BYTE buffer[64*1024];
        for(;;) {
            DWORD n=0,written=0;
            if(!ReadFile(input.value,buffer,sizeof(buffer),&n,nullptr))return false;
            if(!n)break;
            if(!WriteFile(draft.value,buffer,n,&written,nullptr)||written!=n)return false;
        }
        bool equal=false;
        if(!FlushFileBuffers(draft.value)||!compareBackup(input.value,draft.value,equal)||!equal
            ||!takeName(draft.value,name))return false;
        pending.file=nullptr;
        return true;
    }
    return false;
}
bool preserveWordLists(const fs::path& root,const fs::path& version,const fs::path& local,bool active=true) {
    LocalFolder rootDir, versionDir, userDir, keptDir;
    if(!pathEqual(version.parent_path(),root)||!versionFolder(version.filename().native())
        ||!rootDir.open(root)||!versionDir.open(version)||!userDir.open(local/L"Tingzi",true))return false;
    const auto kept=local/L"Tingzi"/L"kept-after-uninstall";
    if(!keptDir.open(kept,true))return false;
    LocalFolder sideBySide;
    auto versionBackup=kept;
    if(!active){
        const auto history=kept/L"versions";
        if(!sideBySide.open(history,true))return false;
        versionBackup=history/version.filename();
    }
    for(const auto* file:{L"Tingzi.cin",L"phrases.txt"}){
        if((active&&!backupWordFile(rootDir.parent(),kept/L"legacy-root",file))
            || !backupWordFile(versionDir.parent(),versionBackup,file))return false;
    }
    Handle voice(within(versionDir.parent(),L"TingziFloat",FILE_LIST_DIRECTORY|FILE_READ_ATTRIBUTES,
        FILE_SHARE_READ|FILE_SHARE_WRITE,1,true));
    if(!voice)return GetLastError()==ERROR_FILE_NOT_FOUND;
    return validHandle(voice.value,true)&&backupWordFile(voice.value,versionBackup,L"voice-root.txt");
}
enum class Result { Done, KeptForeign, Failed, NeedsStage };
Result update(HANDLE menu,const fs::path& root,const fs::path& active,const fs::path& desired,const Link& item,bool remove){
    const std::wstring_view destination=item.name;
    const bool deleting=remove||item.retired;
    const auto openCurrent=[&]{return within(menu,destination,GENERIC_READ|DELETE,FILE_SHARE_READ,1,false);};
    const auto inspect=[&](HANDLE file)->Result{
        fs::path target;std::wstring args;
        if(!readLink(file,target,args)||args!=item.args||!ownedTarget(target,root,active,item))return Result::KeptForeign;
        if(deleting)return markDelete(file)?Result::Done:Result::Failed;
        return pathEqual(target,desired)?Result::Done:Result::NeedsStage;
    };
    {
        Handle current(openCurrent());
        if(current){const auto state=inspect(current.value);if(state!=Result::NeedsStage)return state;}
        else if(GetLastError()!=ERROR_FILE_NOT_FOUND)return Result::Failed;
        else if(deleting)return Result::Done;
    }
    GUID token{};
    if(FAILED(CoCreateGuid(&token)))return Result::Failed;
    wchar_t unique[40]{};StringFromGUID2(token,unique,40);
    const auto stem=std::wstring(L".tingzi-")+unique;
    Handle draft(within(menu,stem+L".tmp",GENERIC_READ|GENERIC_WRITE|DELETE,0,2,false));
    if(!draft)return Result::Failed;
    struct Discard {HANDLE file;~Discard(){if(file)markDelete(file);}} discard{draft.value};
    if(!writeLink(draft.value,desired,item))return Result::Failed;

    // Recheck ownership while holding the exact file. Never delete the old link
    // before we know the replacement appeared. On a name collision neither the
    // newly arrived file nor the previous link is replaced.
    Handle old(openCurrent());
    if(old){
        const auto state=inspect(old.value);
        if(state!=Result::NeedsStage)return state;
        if(!takeName(old.value,stem+L".previous"))return Result::Failed;
    }else if(GetLastError()!=ERROR_FILE_NOT_FOUND)return Result::Failed;
    if(!takeName(draft.value,destination)){
        const auto error=GetLastError();
        if(old && !takeName(old.value,destination))
            fputs("Tingzi Start menu: original link retained as .tingzi-*.previous; original name no longer available.\n",stderr);
        fprintf(stderr,"Tingzi Start menu: publishing link failed (Win32 %lu).\n",error);
        return Result::Failed;
    }
    discard.file=nullptr;
    return !old||markDelete(old.value)?Result::Done:Result::Failed;
}
int apply(const fs::path& programs,const fs::path& root,const fs::path& version,bool remove) {
    LocalFolder safePrograms, safeRoot, safeVersion, safeFloat, safeMenu;
    if(!safePrograms.open(programs) || !safeRoot.open(root))return 3;
    fs::path desired;
    if(!remove){
        const auto floatFolder=version/L"TingziFloat";
        desired=floatFolder/L"TingziFloat.exe";
        if(version.empty() || !safeVersion.open(version) || !safeFloat.open(floatFolder) || !ordinaryFile(desired))return 3;
    }
    const auto menu=programs/L"聽字・注音與語音輸入法";
    if(!safeMenu.open(menu,!remove)){
        return remove&&GetLastError()==ERROR_FILE_NOT_FOUND?0:3;
    }
    bool failed=false,foreign=false;
    for(const auto& link:links) {
        const auto result=update(safeMenu.parent(),root,version,desired,link,remove);
        failed|=result==Result::Failed;
        foreign|=result==Result::KeptForeign && !link.retired;
    }
    if(failed) return 3;
    return foreign&&!remove?5:0;
}
}

int voiceShortcuts(bool remove) try {
    if(!sameDesktopUser()) {
        fputs("Tingzi Start menu: skipped; installer and desktop user do not match, or there is no verified desktop.\n",stderr);
        return 4;
    }
    PWSTR path=nullptr;
    if(FAILED(SHGetKnownFolderPath(FOLDERID_Programs,0,nullptr,&path)))return 3;
    fs::path programs(path);CoTaskMemFree(path);
    const auto root=programRoot();
    if(root.empty())return 3;
    const auto com=CoInitializeEx(nullptr,COINIT_APARTMENTTHREADED);
    if(FAILED(com))return 3;
    struct Uninitialize {~Uninitialize(){CoUninitialize();}} uninit;
    auto version=registered(root);
    if(remove && version.empty()){
        // After machine removal the live binding no longer exists. A versioned
        // installed helper may still identify its own explicitly versioned links.
        wchar_t exe[32768]{};const auto len=GetModuleFileNameW(nullptr,exe,32768);
        const auto own=len&&len<32768?fs::path(exe).parent_path():fs::path{};
        LocalFolder safe;
        if(pathEqual(own.parent_path(),root)&&versionFolder(own.filename().native())&&safe.open(own))version=own;
    }
    const int code=apply(programs,root,version,remove);
    if(code==5) fputs("Tingzi Start menu: first-party shortcuts were written where possible; conflicting external links were kept.\n",stderr);
    else if(code) fputs("Tingzi Start menu: could not safely complete the requested shortcut changes.\n",stderr);
    else puts(remove?"Tingzi Start menu: removed owned shortcuts only.":"Tingzi Start menu: owned shortcuts are ready.");
    return code;
}catch(const std::exception&){return 3;}

int preserveUninstallData(const wchar_t* sideVersion) try {
    wchar_t exe[32768]{};const auto n=GetModuleFileNameW(nullptr,exe,32768);
    if(!n||n>=32768)return 3;
    PWSTR path=nullptr;
    if(FAILED(SHGetKnownFolderPath(FOLDERID_LocalAppData,0,nullptr,&path)))return 3;
    fs::path local(path);CoTaskMemFree(path);
    const auto root=programRoot(),own=fs::path(exe).parent_path();
    if(root.empty()||!pathEqual(own.parent_path(),root)||!versionFolder(own.filename().native()))return 3;
    if(sideVersion&&!versionFolder(sideVersion))return 3;
    return preserveWordLists(root,sideVersion?root/sideVersion:own,local,!sideVersion)?0:3;
}catch(const std::exception&){return 3;}

// A read-only launch gate. A missing default value, access denied, or a single
// stale registry view must not be confused with both bindings being removed.
int checkRemovalBindings(bool alreadyGone) try {
    wchar_t exe[32768]{};const auto n=GetModuleFileNameW(nullptr,exe,32768);
    if(!n||n>=32768)return 3;
    const auto root=programRoot(),dir=fs::path(exe).parent_path();
    if(root.empty()||!pathEqual(dir.parent_path(),root)||!versionFolder(dir.filename().native()))return 3;
    LocalFolder safeDir;
    if(!safeDir.open(dir))return 3;
    return removablePair(readBinding(KEY_WOW64_64KEY,dir/L"TingziTextService64.dll"),
                         readBinding(KEY_WOW64_32KEY,dir/L"TingziTextService32.dll"),alreadyGone)?0:3;
}catch(const std::exception&){return 3;}
