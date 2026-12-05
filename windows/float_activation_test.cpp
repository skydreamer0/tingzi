// Exercise the real foreground callback without starting the installed app or touching its signals.
#include "profile.h"
#include <cassert>
#include <cwchar>
#include <cstring>
#include <cstdio>

static DWORD mutexError=ERROR_FILE_NOT_FOUND, host=GetCurrentProcessId();
static bool alive=false, elevated=false, launcherPresent=true;
static unsigned starts=0, reveals=0;
static HANDLE pending=nullptr;
static DWORD mockForeground(HWND,DWORD* pid){*pid=host;return 1;}
static HANDLE mockRunning(DWORD,BOOL,const wchar_t*){
    if(alive)return CreateEventW(nullptr,FALSE,FALSE,nullptr);
    SetLastError(mutexError);return nullptr;
}
static HANDLE eventFor(DWORD,BOOL,const wchar_t* name){
    if(!wcscmp(name,L"Local\\TingziFloatReveal"))++reveals;
    return nullptr; // Never open a live input method event.
}
static BOOL tokenInfo(HANDLE,TOKEN_INFORMATION_CLASS cls,void* data,DWORD size,DWORD* used){
    if(size!=sizeof(DWORD) || (cls!=TokenElevation && cls!=TokenIsAppContainer))return FALSE;
    *static_cast<DWORD*>(data)=cls==TokenElevation && elevated; *used=size;return TRUE;
}
static LSTATUS registryValue(HKEY key,LPCWSTR path,LPCWSTR name,DWORD flags,LPDWORD type,PVOID value,LPDWORD bytes){
    if(key==HKEY_LOCAL_MACHINE && path && name && !wcscmp(name,L"ProgramFilesDir")){
        assert((flags&RRF_SUBKEY_WOW6464KEY)!=0);
        const wchar_t root[]=L"C:\\Program Files";
        if(!value||!bytes||*bytes<sizeof(root))return ERROR_MORE_DATA;
        memcpy(value,root,sizeof(root));*bytes=sizeof(root);
        return ERROR_SUCCESS;
    }
    return RegGetValueW(key,path,name,flags,type,value,bytes);
}
static DWORD launcherAttributes(LPCWSTR path){
    if(!wcscmp(path,L"C:\\Program Files\\Tingzi"))return FILE_ATTRIBUTE_DIRECTORY;
    if(!wcscmp(path,L"C:\\Program Files\\Tingzi\\TingziLauncher.exe"))
        return launcherPresent?FILE_ATTRIBUTE_NORMAL:INVALID_FILE_ATTRIBUTES;
    return GetFileAttributesW(path);
}
static BOOL launch(LPCWSTR app,LPWSTR command,LPSECURITY_ATTRIBUTES,LPSECURITY_ATTRIBUTES,BOOL,DWORD,
                   LPVOID,LPCWSTR,LPSTARTUPINFOW,LPPROCESS_INFORMATION out){
    assert(!wcscmp(app,L"C:\\Program Files\\Tingzi\\TingziLauncher.exe"));
    assert(command && wcsstr(command,L"\" --reveal"));
    out->hThread=CreateEventW(nullptr,FALSE,FALSE,nullptr);
    out->hProcess=pending=CreateEventW(nullptr,TRUE,FALSE,nullptr);
    ++starts;return TRUE;
}
// The fixture names contain this test's PID and fictitious HWNDs, not live IME events.
static HANDLE openFixture(const wchar_t* name){return OpenEventW(SYNCHRONIZE,FALSE,name);}
#define GetForegroundWindow() nullptr
#define GetWindowThreadProcessId mockForeground
#define GetTokenInformation tokenInfo
#define OpenMutexW mockRunning
#define OpenEventW eventFor
#define CreateProcessW launch
#define RegGetValueW registryValue
#define GetFileAttributesW launcherAttributes
#include "service.cpp"

static void testPresenceLifetime(){
    const auto window=reinterpret_cast<HWND>(static_cast<std::uintptr_t>(65537));
    const auto field=reinterpret_cast<HWND>(static_cast<std::uintptr_t>(65538));
    const auto otherField=reinterpret_cast<HWND>(static_cast<std::uintptr_t>(65539));
    const auto sameThread=GetCurrentThreadId(), sameProcess=GetCurrentProcessId();
    const FloatOwner a{window,field,sameProcess,sameThread}, b{window,otherField,sameProcess,sameThread};
    assert(a.name()!=b.name());
    assert(a.name().find(L"Local\\TingziProfileV1-")==0);
    auto observe=[](const FloatOwner& owner){return openFixture(owner.name().c_str());};
    FloatPresence first, late;
    first.publish(a);
    HANDLE watching=observe(a);
    assert(watching && WaitForSingleObject(watching,0)==WAIT_OBJECT_0);
    late.publish(a);late.clear(); // A different instance cannot take or clear the old observation.
    assert(WaitForSingleObject(watching,0)==WAIT_OBJECT_0);
    late.publish(b);
    HANDLE newer=observe(b);
    assert(newer && WaitForSingleObject(newer,0)==WAIT_OBJECT_0);
    first.clear(); // The old observer's already-open handle goes unsignalled too.
    assert(WaitForSingleObject(watching,0)==WAIT_TIMEOUT);
    assert(WaitForSingleObject(newer,0)==WAIT_OBJECT_0);
    CloseHandle(watching);CloseHandle(newer);
}

int wmain(){
    module=GetModuleHandleW(nullptr);
    Service service; auto focus=[&](BOOL on){service.OnSetFocus(on);};
    focus(FALSE); assert(!starts && !reveals);
    focus(TRUE);focus(TRUE); assert(starts==1 && !reveals); // Still starting, no duplicate.
    alive=true; focus(TRUE); assert(starts==1 && reveals==1);
    focus(FALSE); assert(starts==1 && reveals==1);
    alive=false; SetEvent(pending); focus(TRUE); assert(starts==2 && reveals==1); // Same host.
    alive=true;elevated=true;focus(TRUE); assert(starts==2 && reveals==1);
    elevated=false;host=0;focus(TRUE); assert(starts==2 && reveals==1);
    host=GetCurrentProcessId();alive=false;SetEvent(pending);mutexError=ERROR_ACCESS_DENIED;
    focus(TRUE);assert(starts==2 && reveals==1);
    mutexError=ERROR_FILE_NOT_FOUND;launcherPresent=false;focus(TRUE);assert(starts==2);
    testPresenceLifetime();
    puts("PASS: inactive, starting, running, focus loss, exit/reselect, elevated, background, inaccessible, scoped presence lifetime");
}
