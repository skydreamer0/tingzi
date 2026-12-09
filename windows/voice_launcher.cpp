#include <windows.h>
#include <bcrypt.h>
#include <shellapi.h>
#include <tlhelp32.h>
#include <algorithm>
#include <array>
#include <filesystem>
#include <string>
#include <vector>
#include "voice_install_identity.h"

namespace {
namespace fs=std::filesystem;
const wchar_t* service=L"SOFTWARE\\Classes\\CLSID\\{B6ECF4B2-9955-4C24-9BA8-3F7641F0792B}\\InprocServer32";
struct Handle {
    HANDLE h;
    explicit Handle(HANDLE value=nullptr):h(value){}
    ~Handle(){if(*this)CloseHandle(h);}
    explicit operator bool() const {return h && h!=INVALID_HANDLE_VALUE;}
    Handle(const Handle&)=delete;
};
bool equal(const fs::path& a,const fs::path& b){return _wcsicmp(a.c_str(),b.c_str())==0;}
fs::path reg(const wchar_t* key,const wchar_t* name,DWORD view) {
    std::wstring value(32768,L'\0');DWORD bytes=static_cast<DWORD>(value.size()*sizeof(wchar_t));
    if(RegGetValueW(HKEY_LOCAL_MACHINE,key,name,RRF_RT_REG_SZ|view,nullptr,value.data(),&bytes))return {};
    value.resize(wcslen(value.c_str()));return value;
}
bool plain(const fs::path& path,bool directory) {
    auto a=GetFileAttributesW(path.c_str());
    return a!=INVALID_FILE_ATTRIBUTES && (a&FILE_ATTRIBUTE_REPARSE_POINT)==0 &&
        bool(a&FILE_ATTRIBUTE_DIRECTORY)==directory;
}
std::wstring image(HANDLE process) {
    std::wstring result(32768,L'\0');DWORD size=static_cast<DWORD>(result.size());
    if(!QueryFullProcessImageNameW(process,0,result.data(),&size))return {};
    result.resize(size);return result;
}
std::wstring wide(std::string_view text){
    if(text.empty()||text.size()>32768)return{};
    auto size=static_cast<int>(text.size());
    const int n=MultiByteToWideChar(CP_UTF8,MB_ERR_INVALID_CHARS,text.data(),size,nullptr,0);
    if(n<=0)return{};
    std::wstring result(n,L'\0');
    if(MultiByteToWideChar(CP_UTF8,MB_ERR_INVALID_CHARS,text.data(),size,result.data(),n)!=n)return{};
    return result;
}
bool digestMatches(HANDLE file,const std::string& expected) {
    BCRYPT_ALG_HANDLE alg=nullptr; BCRYPT_HASH_HANDLE hash=nullptr;
    if(BCryptOpenAlgorithmProvider(&alg,BCRYPT_SHA256_ALGORITHM,nullptr,0)<0)return false;
    ULONG objectLength=0,size=0;
    bool good=BCryptGetProperty(alg,BCRYPT_OBJECT_LENGTH,reinterpret_cast<UCHAR*>(&objectLength),sizeof(objectLength),&size,0)>=0 &&
        objectLength>0 && objectLength<=65536;
    std::vector<UCHAR> object(good?objectLength:0);
    good=good && BCryptCreateHash(alg,&hash,object.data(),objectLength,nullptr,0,0)>=0;
    std::array<UCHAR,16384> buffer{};
    DWORD read=0;
    while(good) {
        if(!ReadFile(file,buffer.data(),static_cast<DWORD>(buffer.size()),&read,nullptr)){good=false;break;}
        if(!read)break;
        good=BCryptHashData(hash,buffer.data(),read,0)>=0;
    }
    std::array<UCHAR,32> bytes{};
    good=good && BCryptFinishHash(hash,bytes.data(),static_cast<ULONG>(bytes.size()),0)>=0;
    if(hash)BCryptDestroyHash(hash);
    BCryptCloseAlgorithmProvider(alg,0);
    const std::string_view values="0123456789abcdef";
    std::string result;result.reserve(64);
    for(auto b:bytes) {result.push_back(values[b>>4]);result.push_back(values[b&15]);}
    return good && result==expected;
}
bool launch(const fs::path& target,std::wstring_view arg,PROCESS_INFORMATION& child) {
    auto command=L"\""+target.wstring()+L"\"";
    if(!arg.empty())command+=L" "+std::wstring(arg);
    STARTUPINFOW si{};si.cb=sizeof(si);
    return CreateProcessW(target.c_str(),command.data(),nullptr,nullptr,FALSE,0,nullptr,target.parent_path().c_str(),&si,&child)!=FALSE;
}
bool validArgument(std::wstring_view arg){
    return arg.empty()||arg==L"--settings"||arg==L"--show"||arg==L"--reveal"||arg==L"--profile-ready";
}
bool existingInSession(DWORD pid,DWORD session,HANDLE process,const fs::path& target) {
    DWORD actualSession=0;
    return GetProcessId(process)==pid && ProcessIdToSessionId(pid,&actualSession) && actualSession==session &&
        WaitForSingleObject(process,0)==WAIT_TIMEOUT && equal(image(process),target);
}
bool attested(HANDLE process,DWORD pid,const fs::path& target,const tingzi_voice::Build& build) {
    if(WaitForSingleObject(process,0)!=WAIT_TIMEOUT || GetProcessId(process)!=pid || !equal(image(process),target))return false;
    const auto name=L"\\\\.\\pipe\\Tingzi.VoiceIdentity.v1."+std::to_wstring(pid);
    Handle pipe(CreateFileW(name.c_str(),GENERIC_READ,0,nullptr,OPEN_EXISTING,0,nullptr));
    ULONG server=0;
    if(!pipe || !GetNamedPipeServerProcessId(pipe.h,&server) || server!=pid)return false;
    std::string reply;
    const auto until=GetTickCount64()+125;
    do{
        char block[1024];DWORD available=0,bytes=0;
        if(!PeekNamedPipe(pipe.h,nullptr,0,nullptr,&available,nullptr))return false;
        if(available) {
            if(!ReadFile(pipe.h,block,(std::min)(available,static_cast<DWORD>(sizeof(block))),&bytes,nullptr) || !bytes)return false;
            reply.append(block,bytes);
        }
        if(reply.size()>32768||WaitForSingleObject(process,0)!=WAIT_TIMEOUT)return false;
        if(!reply.empty()&&reply.back()=='\n')break;
        Sleep(10);
    }while(GetTickCount64()<until);
    auto named=wide(tingzi_voice::identityPath(reply,pid,build));
    if(named.compare(0,4,L"\\\\?\\")==0)named.erase(0,4);
    return equal(named,target);
}
bool currentSession(DWORD pid,DWORD current) {
    DWORD actual=0;
    return ProcessIdToSessionId(pid,&actual) && actual==current;
}
// Installer-only action. The existing pipe stays read-only; Windows process
// rights and the verified process handle are required to stop the old image.
constexpr std::wstring_view StopInstalled=L"--stop-installed";
constexpr std::wstring_view VerifyStartup=L"--verify-setup-startup";
bool candidateAction(std::wstring_view arg){return validArgument(arg)||arg==StopInstalled||arg==VerifyStartup;}

bool userToken(HANDLE process,std::array<UCHAR,512>& user) {
    HANDLE value=nullptr;
    if(!OpenProcessToken(process,TOKEN_QUERY,&value))return false;
    Handle token(value);
    TOKEN_ELEVATION elevation{};DWORD size=0;
    return GetTokenInformation(token.h,TokenElevation,&elevation,sizeof(elevation),&size) &&
           !elevation.TokenIsElevated &&
           GetTokenInformation(token.h,TokenUser,user.data(),static_cast<DWORD>(user.size()),&size);
}
bool sameUnelevatedUser(HANDLE process) {
    alignas(TOKEN_USER) std::array<UCHAR,512> own{},other{};
    return userToken(GetCurrentProcess(),own) && userToken(process,other) &&
        EqualSid(reinterpret_cast<const TOKEN_USER*>(own.data())->User.Sid,
                 reinterpret_cast<const TOKEN_USER*>(other.data())->User.Sid);
}
int run(std::wstring_view arg) {
    const bool verifying=arg==VerifyStartup;
    if(verifying && !sameUnelevatedUser(GetCurrentProcess()))return 8;
    auto pf=reg(L"SOFTWARE\\Microsoft\\Windows\\CurrentVersion",L"ProgramFilesDir",RRF_SUBKEY_WOW6464KEY);
    if(!pf.is_absolute())return 2;
    const auto root=pf/L"Tingzi";
    if(!plain(root,true)||!equal(image(GetCurrentProcess()),root/L"TingziLauncher.exe"))return 2;
    const auto dll=reg(service,nullptr,RRF_SUBKEY_WOW6464KEY);
    const auto dir=dll.parent_path();
    if(!equal(dll,dir/L"TingziTextService64.dll")||!equal(dir.parent_path(),root)||!tingzi_voice::cohort(dir.filename().wstring())||
       !plain(dir,true)||!plain(dll,false)||!plain(dir/L"TingziFloat",true))return 2;
    const auto target=dir/L"TingziFloat"/L"TingziFloat.exe", record=dir/L"voice-build.txt";
    if(!plain(target,false)||!plain(record,false))return 3;
    Handle metadata(CreateFileW(record.c_str(),GENERIC_READ,FILE_SHARE_READ,nullptr,OPEN_EXISTING,FILE_ATTRIBUTE_NORMAL,nullptr));
    Handle executable(CreateFileW(target.c_str(),GENERIC_READ,FILE_SHARE_READ,nullptr,OPEN_EXISTING,FILE_FLAG_SEQUENTIAL_SCAN,nullptr));
    char input[120]; DWORD bytes=0;tingzi_voice::Build build;
    if(!metadata||!executable||!ReadFile(metadata.h,input,sizeof(input),&bytes,nullptr)||
       !tingzi_voice::build(std::string_view(input,bytes),build)||!digestMatches(executable.h,build.digest))return 3;
    Handle mutex(CreateMutexW(nullptr,FALSE,L"Local\\TingziVoiceLauncherV1"));
    if(!mutex)return 4;
    const DWORD wait=WaitForSingleObject(mutex.h,5000);
    if(wait!=WAIT_OBJECT_0&&wait!=WAIT_ABANDONED)return 4;
    struct Release{HANDLE h;~Release(){ReleaseMutex(h);}}release{mutex.h};
    DWORD session=0;
    if(!ProcessIdToSessionId(GetCurrentProcessId(),&session))return 4;
    // Do not send an existing instance a request unless its owning process and build are verified.
    Handle snapshot(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS,0));
    PROCESSENTRY32W item{};item.dwSize=sizeof(item);
    if(!snapshot||!Process32FirstW(snapshot.h,&item))return 4;
    bool stopped=false;
    const bool stopping=arg==StopInstalled;
    do {
        if(_wcsicmp(item.szExeFile,L"TingziFloat.exe")||!currentSession(item.th32ProcessID,session))continue;
        Handle running(OpenProcess(SYNCHRONIZE|PROCESS_QUERY_LIMITED_INFORMATION,FALSE,item.th32ProcessID));
        if(!running){if(stopping && GetLastError()!=ERROR_INVALID_PARAMETER)return 75;continue;}
        if(!existingInSession(item.th32ProcessID,session,running.h,target))continue;
        const auto until=GetTickCount64()+4500;
        do {
            if(attested(running.h,item.th32ProcessID,target,build)) {
                if(verifying)return sameUnelevatedUser(running.h)?0:8;
                if(stopping) {
                    Handle terminate(OpenProcess(PROCESS_TERMINATE|SYNCHRONIZE|PROCESS_QUERY_LIMITED_INFORMATION,
                                                 FALSE,item.th32ProcessID));
                    if(!terminate || !existingInSession(item.th32ProcessID,session,terminate.h,target) ||
                       !TerminateProcess(terminate.h,0) || WaitForSingleObject(terminate.h,3000)!=WAIT_OBJECT_0)return 75;
                    stopped=true;break;
                }
                if(arg.empty())return 0;
                PROCESS_INFORMATION dispatched{};
                if(!launch(target,arg,dispatched))return 5;
                Handle process(dispatched.hProcess),thread(dispatched.hThread);
                return 0;
            }
            if(WaitForSingleObject(running.h,50)!=WAIT_TIMEOUT)break;
        }while(GetTickCount64()<until);
        if(WaitForSingleObject(running.h,0)==WAIT_TIMEOUT)return 6;
    }while(Process32NextW(snapshot.h,&item));
    if(stopping)return stopped?71:0;
    PROCESS_INFORMATION child{};
    if(!launch(target,verifying?std::wstring_view(L"--reveal"):arg,child))return 5;
    Handle process(child.hProcess),thread(child.hThread);
    // A slow computer's first start of WebView2 can take well over the usual few seconds; the
    // installer's check waits longer so that it does not fall into "unknown" for a healthy start.
    const auto until=GetTickCount64()+(verifying?30000:7500);
    do{
        if(existingInSession(child.dwProcessId,session,process.h,target)&&attested(process.h,child.dwProcessId,target,build))
            return !verifying || sameUnelevatedUser(process.h) ? 0 : 8;
        // The new program ended before it identified itself: a known failure the installer may
        // undo. A program still running without an answer (6) is not proof either way.
        if(WaitForSingleObject(process.h,50)!=WAIT_TIMEOUT)return 7;
    }while(GetTickCount64()<until);
    return 6;
}
}
int WINAPI wWinMain(HINSTANCE,HINSTANCE,LPWSTR,int) {
    int count=0;
    auto args=CommandLineToArgvW(GetCommandLineW(),&count);
    if(!args)return 1;
    const std::wstring action=count==2?args[1]:L"";
    LocalFree(args);
    if(count>2||!candidateAction(action))return 1;
    const int code=run(action);
    if(code && (action==L"--settings"||action==L"--show"))
        MessageBoxW(nullptr,L"無法確認目前安裝版的語音程式已啟動。請保留安裝記錄。",L"聽字",MB_OK|MB_ICONWARNING|MB_SETFOREGROUND);
    return code;
}
