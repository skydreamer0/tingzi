#include "profile.h"
#include "upgrade_files.h"
#include <filesystem>
#include <fstream>
#include <algorithm>
#include <cstdio>
#include <string>
namespace fs=std::filesystem;
namespace {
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
        wchar_t cls[40];StringFromGUID2(serviceId,cls,40);
        auto path=std::wstring(L"SOFTWARE\\Classes\\CLSID\\")+cls+L"\\InprocServer32";
        if(!read(view,path,nullptr))return false;
        for(auto dir:{L"v0.6.0",L"v0.6.1",L"v0.6.2",L"v0.6.3",L"v0.6.4",L"v0.6.5",L"v0.6.6",L"v0.7.0",L"v0.7.1",L"v0.7.2",L"v0.7.3",L"v0.7.4",L"v0.7.5",L"v0.7.6",L"v0.7.7",L"v0.8.0",L"v0.9.0",L"v0.10.0"})if(!_wcsicmp(old.c_str(),(original.parent_path()/dir/original.filename()).c_str()))return true;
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
int run(){
    wchar_t pf[MAX_PATH],self[32768];DWORD bytes=sizeof(pf);
    if(RegGetValueW(HKEY_LOCAL_MACHINE,L"SOFTWARE\\Microsoft\\Windows\\CurrentVersion",L"ProgramFilesDir",
        RRF_RT_REG_SZ|RRF_SUBKEY_WOW6464KEY,nullptr,pf,&bytes))return 2;
    GetModuleFileNameW(nullptr,self,32768);
    const fs::path source=fs::path(self).parent_path(),root=fs::path(pf)/L"Tingzi",dest=root/L"v0.11.0";
    if(!safeDirectory(root))return 3;
    Binding x64,x86;
    auto a=L"TingziTextService64.dll",b=L"TingziTextService32.dll";
    if(!x64.open(KEY_WOW64_64KEY,root/a,dest/a)||!x86.open(KEY_WOW64_32KEY,root/b,dest/b))return 4;
    Binding icon64,icon32,name64,name32;
    wchar_t cls[40],profile[40];StringFromGUID2(serviceId,cls,40);StringFromGUID2(profileId,profile,40);
    auto key=std::wstring(L"SOFTWARE\\Microsoft\\CTF\\TIP\\")+cls+L"\\LanguageProfile\\0x00000404\\"+profile;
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
        if(!status) {
            Binding* keys[]={&x64,&x86,&icon64,&icon32,&name64,&name32};
            const std::array changes={x64.change(dest/a),x86.change(dest/b),
                icon64.change(dest/a),icon32.change(dest/a),name64.change(profileName),name32.change(profileName)};
            status=tingzi_upgrade::installStaged(files,changes,[&](size_t i,const fs::path& value){
                return keys[i]->set(value);
            });
        } else if(!files.rollback())status=11;
    } catch(const fs::filesystem_error&) { status=files.rollback()?10:11; }
    if(status==11)wprintf(L"Tingzi upgrade recovery folder under the target version: %ls\n",
        files.recoveryDirectory().filename().c_str());
    return status;
}
}
int wmain(int argc,wchar_t** argv){
    if(argc!=2 || wcscmp(argv[1],L"upgrade"))return 1;
    HANDLE mutex=CreateMutexW(nullptr,FALSE,L"Local\\TingziUpgrade");
    if(!mutex)return 9;
    DWORD wait=WaitForSingleObject(mutex,5000);int rc=9;
    if(wait==WAIT_OBJECT_0||wait==WAIT_ABANDONED){
        try{rc=run();}catch(const fs::filesystem_error&){rc=10;}
        ReleaseMutex(mutex);
    }
    CloseHandle(mutex);wprintf(L"Tingzi upgrade result: %d\n",rc);return rc;
}
