#include "profile.h"
#include "upgrade_files.h"
#include <filesystem>
#include <fstream>
#include <algorithm>
#include <cstdio>
#include <string>
#include <vector>
namespace fs=std::filesystem;
namespace {
// Version folders this upgrade can replace. Keep in step with the installer's lists.
constexpr const wchar_t* earlier[]={L"v0.6.0",L"v0.6.1",L"v0.6.2",L"v0.6.3",L"v0.6.4",L"v0.6.5",L"v0.6.6",L"v0.7.0",L"v0.7.1",L"v0.7.2",L"v0.7.3",L"v0.7.4",L"v0.7.5",L"v0.7.6",L"v0.7.7",L"v0.8.0",L"v0.9.0",L"v0.10.0",L"v0.11.0",L"v0.12.0",L"v0.12.1",L"v0.13.0"};
constexpr const wchar_t* version=L"v0.14.0";
std::wstring serviceKey(){
    wchar_t cls[40];StringFromGUID2(serviceId,cls,40);
    return std::wstring(L"SOFTWARE\\Classes\\CLSID\\")+cls+L"\\InprocServer32";
}
std::wstring profileKey(){
    wchar_t cls[40],profile[40];StringFromGUID2(serviceId,cls,40);StringFromGUID2(profileId,profile,40);
    return std::wstring(L"SOFTWARE\\Microsoft\\CTF\\TIP\\")+cls+L"\\LanguageProfile\\0x00000404\\"+profile;
}
struct Binding {
    HKEY key=nullptr;
    const wchar_t* name=nullptr;
    std::wstring old, path;
    unsigned bits=0;
    ~Binding(){if(key)RegCloseKey(key);}
    bool read(REGSAM view,const std::wstring& keyPath,const wchar_t* valueName){
        name=valueName;path=keyPath;bits=view==KEY_WOW64_64KEY?64:32;
        if(RegOpenKeyExW(HKEY_LOCAL_MACHINE,path.c_str(),0,view|KEY_QUERY_VALUE|KEY_SET_VALUE,&key))return false;
        wchar_t value[32768];DWORD n=sizeof(value);
        if(RegGetValueW(key,nullptr,name,RRF_RT_REG_SZ,nullptr,value,&n))return false;
        old=value;return true;
    }
    bool open(REGSAM view,const fs::path& original,const fs::path& next) {
        if(!read(view,serviceKey(),nullptr))return false;
        for(auto dir:earlier)if(!_wcsicmp(old.c_str(),(original.parent_path()/dir/original.filename()).c_str()))return true;
        return !_wcsicmp(old.c_str(),original.c_str()) || !_wcsicmp(old.c_str(),next.c_str());
    }
    tingzi_upgrade::RegistryChange change(const fs::path& next) const {
        return {bits,path,name?name:L"",old,next};
    }
    bool set(const fs::path& value){
        return RegSetValueExW(key,name,0,REG_SZ,(const BYTE*)value.c_str(),(DWORD)((value.native().size()+1)*sizeof(wchar_t)))==ERROR_SUCCESS;
    }
};
bool safeDirectory(const fs::path& path){
    DWORD attr=GetFileAttributesW(path.c_str());
    return attr!=INVALID_FILE_ATTRIBUTES && (attr&FILE_ATTRIBUTE_DIRECTORY) && !(attr&FILE_ATTRIBUTE_REPARSE_POINT);
}
bool programRoot(fs::path& root){
    wchar_t pf[MAX_PATH];DWORD bytes=sizeof(pf);
    if(RegGetValueW(HKEY_LOCAL_MACHINE,L"SOFTWARE\\Microsoft\\Windows\\CurrentVersion",L"ProgramFilesDir",
        RRF_RT_REG_SZ|RRF_SUBKEY_WOW6464KEY,nullptr,pf,&bytes))return false;
    root=fs::path(pf)/L"Tingzi";
    return true;
}
// Removes a folder tree without following links: a junction or link inside is left in place and
// keeps its parent folder too.
bool removeTree(const fs::path& path){
    const DWORD attr=GetFileAttributesW(path.c_str());
    if(attr==INVALID_FILE_ATTRIBUTES)return GetLastError()==ERROR_FILE_NOT_FOUND||GetLastError()==ERROR_PATH_NOT_FOUND;
    if(attr&FILE_ATTRIBUTE_REPARSE_POINT)return false;
    if(!(attr&FILE_ATTRIBUTE_DIRECTORY)){
        if(attr&FILE_ATTRIBUTE_READONLY)SetFileAttributesW(path.c_str(),attr&~FILE_ATTRIBUTE_READONLY);
        return DeleteFileW(path.c_str())!=0;
    }
    bool ok=true;std::error_code ec;
    std::vector<fs::path> children;
    for(fs::directory_iterator it(path,ec),end;!ec && it!=end;it.increment(ec))children.push_back(it->path());
    if(ec)return false;
    for(const auto& child:children)ok=removeTree(child)&&ok;
    return ok && RemoveDirectoryW(path.c_str());
}
fs::path registeredFolder(bool x64){
    wchar_t value[32768];DWORD n=sizeof(value);
    if(RegGetValueW(HKEY_LOCAL_MACHINE,serviceKey().c_str(),nullptr,
        RRF_RT_REG_SZ|(x64?RRF_SUBKEY_WOW6464KEY:RRF_SUBKEY_WOW6432KEY),nullptr,value,&n))return {};
    return fs::path(value).parent_path();
}
// After an upgrade that needs no confirmation, or once one is confirmed: earlier version folders
// and recovery folders that nothing can use any more would otherwise stay forever, one full copy
// per version. An earlier folder goes only when neither of its DLLs is still loaded by an open
// program (Windows refuses to delete a loaded DLL); otherwise it waits for a later upgrade.
void pruneStale(const fs::path& root,const fs::path& keep){
    const auto active64=registeredFolder(true),active32=registeredFolder(false);
    if(active64.empty()||active32.empty())return;
    auto registered=[&](const fs::path& folder){
        return !_wcsicmp(folder.c_str(),active64.c_str())||!_wcsicmp(folder.c_str(),active32.c_str());
    };
    for(const auto* dir:earlier){
        const auto folder=root/dir;
        if(!_wcsicmp(dir,version)||!safeDirectory(folder)||registered(folder))continue;
        bool released=true;
        for(const auto* dll:{L"TingziTextService64.dll",L"TingziTextService32.dll"}){
            const auto file=folder/dll;
            const DWORD attr=GetFileAttributesW(file.c_str());
            if(attr==INVALID_FILE_ATTRIBUTES)continue;
            if((attr&(FILE_ATTRIBUTE_REPARSE_POINT|FILE_ATTRIBUTE_DIRECTORY)) || !DeleteFileW(file.c_str()))released=false;
        }
        if(!released){wprintf(L"Tingzi earlier version still in use, kept: %ls\n",dir);continue;}
        wprintf(removeTree(folder)?L"Tingzi earlier version removed: %ls\n":L"Tingzi earlier version partly removed: %ls\n",dir);
    }
    // Recovery folders an unconfirmed earlier run kept. This version is now confirmed, so they
    // can no longer be used to go back.
    const auto current=root/version;
    if(!safeDirectory(current))return;
    std::error_code ec;
    std::vector<fs::path> stale;
    for(fs::directory_iterator it(current,ec),end;!ec && it!=end;it.increment(ec)){
        const auto name=it->path().filename().wstring();
        if(name.rfind(L".tingzi-upgrade-",0)==0 && safeDirectory(it->path()) &&
           (keep.empty()||_wcsicmp(it->path().c_str(),keep.c_str())))stale.push_back(it->path());
    }
    for(const auto& folder:stale)
        wprintf(removeTree(folder)?L"Tingzi earlier recovery folder removed: %ls\n":L"Tingzi earlier recovery folder partly removed: %ls\n",
                folder.filename().c_str());
}
int run(bool hold){
    wchar_t self[32768];
    fs::path root;
    if(!programRoot(root))return 2;
    GetModuleFileNameW(nullptr,self,32768);
    const fs::path source=fs::path(self).parent_path(),dest=root/version;
    if(!safeDirectory(root))return 3;
    Binding x64,x86;
    auto a=L"TingziTextService64.dll",b=L"TingziTextService32.dll";
    if(!x64.open(KEY_WOW64_64KEY,root/a,dest/a)||!x86.open(KEY_WOW64_32KEY,root/b,dest/b))return 4;
    Binding icon64,icon32,name64,name32;
    const auto key=profileKey();
    if(!icon64.read(KEY_WOW64_64KEY,key,L"IconFile") || !icon32.read(KEY_WOW64_32KEY,key,L"IconFile"))return 4;
    if(!name64.read(KEY_WOW64_64KEY,key,L"Description") || !name32.read(KEY_WOW64_32KEY,key,L"Description"))return 4;
    fs::create_directory(dest);if(!safeDirectory(dest))return 5;
    fs::create_directory(dest/L"TingziFloat");if(!safeDirectory(dest/L"TingziFloat"))return 5;
    GUID id{};wchar_t suffix[40]{};
    if(FAILED(CoCreateGuid(&id))||!StringFromGUID2(id,suffix,40))return 5;
    tingzi_upgrade::FileBatch files(dest/(std::wstring(L".tingzi-upgrade-")+suffix));
    if(!files.begin())return 5;
    int status=0;
    try {
        const wchar_t* names[]={L"README.md",L"THIRD-PARTY-NOTICES.txt",L"voice-build.txt",L"release-manifest.json",L"TingziVersion.exe",L"pairs.txt",L"pairs-NOTICE.txt",L"TingziFloat\\LICENSE",a,b,L"TingziKeyboard.exe",L"TingziLearning.exe",L"TingziSetup64.exe",L"TingziSetup32.exe",L"TingziFloat\\TingziFloat.exe",
            L"TingziFloat\\msvcp140.dll",L"TingziFloat\\vcruntime140.dll",L"TingziFloat\\vcruntime140_1.dll",L"TingziFloat\\vcomp140.dll"};
        for(const auto* name:names)if(!files.stage(source/name,dest/name)){status=6;break;}
        for(const auto* name:{L"TingziLauncher.exe",L"VoiceShortcuts.ps1",L"VerifyTingzi.ps1"}) {
            if(!status && !files.stage(source/name,root/name))status=6;
        }
        const fs::path active=fs::path(x64.old).parent_path();
        const fs::path previous=active;
        const wchar_t* local[]={L"Tingzi.cin",L"phrases.txt",L"TingziFloat\\voice-root.txt",L"McBopomofo-LICENSE.txt"};
        for(const auto* name:local){
            if(status)break;
            if(fs::exists(fs::symlink_status(dest/name)))continue;
            // An existing word list or voice root wins over the one shipped in the package.
            auto from=fs::is_regular_file(previous/name)?previous/name:source/name;
            if(fs::is_regular_file(from) && !files.stage(from,dest/name))status=6;
        }
        // An input host that still holds an earlier version's DLL starts the voice program next to
        // that DLL. Move those programs aside so it cannot bring an old voice program back; the
        // version folders stay for those hosts and for rollback.
        for(const auto* dir:earlier) {
            if(status)break;
            const auto program=root/dir/L"TingziFloat"/L"TingziFloat.exe";
            if(!safeDirectory(root/dir)||!safeDirectory(root/dir/L"TingziFloat")||
               !fs::is_regular_file(fs::symlink_status(program)))continue;
            if(!files.retire(program))status=6;
        }
        if(!status) {
            Binding* keys[]={&x64,&x86,&icon64,&icon32,&name64,&name32};
            const std::array changes={x64.change(dest/a),x86.change(dest/b),
                icon64.change(dest/a),icon32.change(dest/a),name64.change(profileName),name32.change(profileName)};
            status=tingzi_upgrade::installStaged(files,changes,[&](size_t i,const fs::path& value){
                return keys[i]->set(value);
            },hold);
        } else if(!files.rollback())status=11;
    } catch(const fs::filesystem_error&) { status=files.rollback()?10:11; }
    if(status==11)wprintf(L"Tingzi upgrade recovery folder under the target version: %ls\n",
        files.recoveryDirectory().filename().c_str());
    if(status==0 && hold)wprintf(L"Tingzi upgrade awaiting confirmation: %ls\n",
        files.recoveryDirectory().filename().c_str());
    if(status==0 && !hold)pruneStale(root,{});
    return status;
}
bool inside(const fs::path& path,const fs::path& base){
    const auto p=path.lexically_normal().wstring(),b=base.lexically_normal().wstring()+L"\\";
    return path.is_absolute() && p.size()>b.size() && !_wcsnicmp(p.c_str(),b.c_str(),b.size()) &&
        p.find(L"\\..\\")==std::wstring::npos;
}
// Only the values an upgrade writes, in the two keys it writes them to.
bool expectedBinding(const tingzi_upgrade::RegistryChange& b){
    const auto& name=b.name.native();
    if(b.bits!=32&&b.bits!=64)return false;
    if(!_wcsicmp(b.key.c_str(),serviceKey().c_str()))return name.empty();
    return !_wcsicmp(b.key.c_str(),profileKey().c_str()) && (name==L"IconFile"||name==L"Description");
}
REGSAM view(const tingzi_upgrade::RegistryChange& b){return b.bits==64?KEY_WOW64_64KEY:KEY_WOW64_32KEY;}
// Finishes an upgrade that was run with --hold: confirm releases what it kept, revert puts back
// the version that was active before it. Takes the folder name the upgrade printed.
bool elevated(){
    HANDLE token=nullptr;
    if(!OpenProcessToken(GetCurrentProcess(),TOKEN_QUERY,&token))return false;
    TOKEN_ELEVATION elevation{};DWORD size=0;
    const bool ok=GetTokenInformation(token,TokenElevation,&elevation,sizeof(elevation),&size) && elevation.TokenIsElevated;
    CloseHandle(token);return ok;
}
// The apps list still names the version this setup installed after a later, manual revert.
void restoreAppsEntry(const fs::path& previousCohort){
    const auto previous=previousCohort.filename().wstring();
    if(previous.size()<2 || previous[0]!=L'v')return;
    HKEY key=nullptr;
    if(RegOpenKeyExW(HKEY_LOCAL_MACHINE,L"SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{D8B8670C-C282-48DE-8673-AFC4631934BA}_is1",
                     0,KEY_WOW64_64KEY|KEY_QUERY_VALUE|KEY_SET_VALUE,&key))return;
    wchar_t shown[64];DWORD n=sizeof(shown);
    if(!RegGetValueW(key,nullptr,L"DisplayVersion",RRF_RT_REG_SZ,nullptr,shown,&n) && !wcscmp(shown,version+1)) {
        const auto value=previous.substr(1);
        if(!RegSetValueExW(key,L"DisplayVersion",0,REG_SZ,(const BYTE*)value.c_str(),(DWORD)((value.size()+1)*sizeof(wchar_t))))
            wprintf(L"Tingzi apps list entry shows %ls again\n",value.c_str());
    }
    RegCloseKey(key);
}
int finish(const std::wstring& name,bool revert){
    // Every step writes to HKLM and Program Files; without rights the first write would fail
    // and look like a revert that stopped midway (11).
    if(!elevated())return 13;
    fs::path root;
    if(!programRoot(root))return 2;
    const auto prefix=std::wstring(L".tingzi-upgrade-{");
    if(name.size()!=prefix.size()+37 || name.compare(0,prefix.size(),prefix) || name.back()!=L'}' ||
       name.find_first_of(L"\\/:")!=std::wstring::npos)return 1;
    const auto dir=root/version/name;
    if(!safeDirectory(root)||!safeDirectory(root/version)||!safeDirectory(dir))return 3;
    tingzi_upgrade::FileBatch files(dir);
    std::vector<tingzi_upgrade::RegistryChange> bindings;
    if(!files.resume(bindings) || !std::all_of(bindings.begin(),bindings.end(),expectedBinding) ||
       !files.paths([&](const fs::path& live,const fs::path& next,const fs::path& old){
           auto kept=[&](const fs::path& p){return p.empty() || !_wcsicmp(p.parent_path().c_str(),dir.c_str());};
           return inside(live,root) && kept(next) && kept(old) && !old.empty();
       }))return 3;
    if(!revert){
        files.cleanup();
        if(files.deferredRemovals())wprintf(L"Tingzi upgrade files removed at next restart: %zu\n",files.deferredRemovals());
        pruneStale(root,dir);
        return 0;
    }
    const int status=tingzi_upgrade::revertHeld(files,bindings,
        [](const tingzi_upgrade::RegistryChange& b,fs::path& current){
            wchar_t value[32768];DWORD n=sizeof(value);
            if(RegGetValueW(HKEY_LOCAL_MACHINE,b.key.c_str(),b.name.empty()?nullptr:b.name.c_str(),
                RRF_RT_REG_SZ|(b.bits==64?RRF_SUBKEY_WOW6464KEY:RRF_SUBKEY_WOW6432KEY),nullptr,value,&n))return false;
            current=value;return true;
        },
        [](const tingzi_upgrade::RegistryChange& b,const fs::path& value){
            HKEY key=nullptr;
            if(RegOpenKeyExW(HKEY_LOCAL_MACHINE,b.key.c_str(),0,view(b)|KEY_SET_VALUE,&key))return false;
            const bool ok=RegSetValueExW(key,b.name.empty()?nullptr:b.name.c_str(),0,REG_SZ,(const BYTE*)value.c_str(),
                (DWORD)((value.native().size()+1)*sizeof(wchar_t)))==ERROR_SUCCESS;
            RegCloseKey(key);return ok;
        });
    // An upgrade from another version leaves its own folders empty once undone. Remove them only
    // when empty, so that nothing an earlier run or a person put there is touched.
    if(status==8) {
        const bool otherVersion=!bindings.empty() && !_wcsicmp(bindings.front().key.c_str(),serviceKey().c_str()) &&
            _wcsicmp(fs::path(bindings.front().previous).parent_path().c_str(),(root/version).c_str());
        if(files.deferredRemovals())wprintf(L"Tingzi upgrade files removed at next restart: %zu\n",files.deferredRemovals());
        if(otherVersion) {
            restoreAppsEntry(fs::path(bindings.front().previous).parent_path());
            for(const auto& folder:{root/version/L"TingziFloat",root/version}) {
                std::error_code ec;
                if(fs::is_empty(folder,ec) && !ec && fs::remove(folder,ec))continue;
                // Still holds files in use. Windows removes a folder at restart only if it is
                // empty by then, so a version installed again before that is left alone.
                if(fs::exists(folder,ec))MoveFileExW(folder.c_str(),nullptr,MOVEFILE_DELAY_UNTIL_REBOOT);
            }
        }
    }
    return status;
}
}
// upgrade [--hold] | confirm <folder> | revert <folder>
int wmain(int argc,wchar_t** argv){
    const bool upgrading=(argc==2||argc==3) && !wcscmp(argv[1],L"upgrade") && (argc==2||!wcscmp(argv[2],L"--hold"));
    const bool finishing=argc==3 && (!wcscmp(argv[1],L"confirm")||!wcscmp(argv[1],L"revert"));
    if(!upgrading && !finishing)return 1;
    HANDLE mutex=CreateMutexW(nullptr,FALSE,L"Local\\TingziUpgrade");
    if(!mutex)return 9;
    DWORD wait=WaitForSingleObject(mutex,5000);int rc=9;
    if(wait==WAIT_OBJECT_0||wait==WAIT_ABANDONED){
        try{rc=upgrading?run(argc==3):finish(argv[2],!wcscmp(argv[1],L"revert"));}
        catch(const fs::filesystem_error&){rc=10;}
        ReleaseMutex(mutex);
    }
    CloseHandle(mutex);wprintf(L"Tingzi %ls result: %d\n",argv[1],rc);return rc;
}
