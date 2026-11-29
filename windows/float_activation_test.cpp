// Exercise the real foreground callback without starting the installed app or touching its signals.
#include "profile.h"
#include <cassert>
#include <cwchar>
#include <cstdio>

static DWORD mutexError=ERROR_FILE_NOT_FOUND, host=GetCurrentProcessId();
static bool alive=false, elevated=false;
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
static BOOL launch(LPCWSTR app,LPWSTR command,LPSECURITY_ATTRIBUTES,LPSECURITY_ATTRIBUTES,BOOL,DWORD,
                   LPVOID,LPCWSTR,LPSTARTUPINFOW,LPPROCESS_INFORMATION out){
    assert(wcsstr(app,L"\\TingziFloat\\TingziFloat.exe"));
    assert(command && wcsstr(command,L"\" --reveal"));
    out->hThread=CreateEventW(nullptr,FALSE,FALSE,nullptr);
    out->hProcess=pending=CreateEventW(nullptr,TRUE,FALSE,nullptr);
    ++starts;return TRUE;
}
#define GetForegroundWindow() nullptr
#define GetWindowThreadProcessId mockForeground
#define GetTokenInformation tokenInfo
#define OpenMutexW mockRunning
#define OpenEventW eventFor
#define CreateProcessW launch
#include "service.cpp"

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
    puts("PASS: inactive, starting, running, focus loss, exit/reselect, elevated, background, inaccessible");
}
