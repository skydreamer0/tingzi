#include "profile.h"
#include <shlobj.h>
#include <cstring>
#include <filesystem>
#include <iostream>
#include <map>

// Safety boundary: no host preference reads, named voice events or host key state.
// Only compile the hooks into this test executable, never into either shipped DLL.
static std::wstring isolatedHome;
static DWORD layoutValue=0;
static WORD modifier=0;
static unsigned layoutReads=0;
static unsigned processAttempts=0;
static HRESULT WINAPI isolatedFolder(REFKNOWNFOLDERID id,DWORD,HANDLE,PWSTR* out){
    *out=nullptr;
    if(id!=FOLDERID_LocalAppData || isolatedHome.empty())return E_ACCESSDENIED;
    const size_t bytes=(isolatedHome.size()+1)*sizeof(wchar_t);
    *out=static_cast<PWSTR>(CoTaskMemAlloc(bytes));
    if(!*out)return E_OUTOFMEMORY;
    memcpy(*out,isolatedHome.c_str(),bytes);return S_OK;
}
static LSTATUS WINAPI isolatedValue(HKEY,LPCWSTR,LPCWSTR name,DWORD,LPDWORD,void* data,LPDWORD size){
    if(wcscmp(name,L"KeyboardLayout") || !data || !size || *size<sizeof(layoutValue))return ERROR_FILE_NOT_FOUND;
    *static_cast<DWORD*>(data)=layoutValue;
    *size=sizeof(layoutValue);++layoutReads;return ERROR_SUCCESS;
}
static HANDLE WINAPI isolatedEvent(DWORD,BOOL,LPCWSTR){return nullptr;}
static HANDLE WINAPI isolatedMutex(DWORD,BOOL,LPCWSTR){SetLastError(ERROR_FILE_NOT_FOUND);return nullptr;}
static BOOL WINAPI isolateLaunch(LPCWSTR,LPWSTR,LPSECURITY_ATTRIBUTES,LPSECURITY_ATTRIBUTES,BOOL,DWORD,
                                 LPVOID,LPCWSTR,LPSTARTUPINFOW,LPPROCESS_INFORMATION){
    ++processAttempts;SetLastError(ERROR_ACCESS_DENIED);return FALSE;
}
static SHORT WINAPI isolatedKeyState(int key){return key==modifier?static_cast<SHORT>(0x8000):0;}
#define SHGetKnownFolderPath isolatedFolder
#define RegGetValueW isolatedValue
#define OpenEventW isolatedEvent
#define OpenMutexW isolatedMutex
#define CreateProcessW isolateLaunch
#define GetKeyState isolatedKeyState
#include "service.cpp"
#undef GetKeyState
#undef CreateProcessW
#undef OpenMutexW
#undef OpenEventW
#undef RegGetValueW
#undef SHGetKnownFolderPath
#include "standalone_test_thread.h"
#include "standalone_test_context.h"

static bool send(ITfKeyEventSink* sink,TestContext& c,WPARAM key,bool expectOffer=true,bool expectEat=true){
    BOOL offered=FALSE,eaten=FALSE;
    return sink->OnTestKeyDown(&c,key,0,&offered)==S_OK && !!offered==expectOffer &&
        sink->OnKeyDown(&c,key,0,&eaten)==S_OK && !!eaten==expectEat;
}

static bool sequence(ITfKeyEventSink* sink,TestContext& c,const std::string& value){
    static const std::map<std::string,WPARAM> commands={{"DOWN",VK_DOWN},{"SPACE",VK_SPACE},{"PAGE",VK_NEXT},
        {"BACK",VK_BACK},{"LEFT",VK_LEFT},{"END",VK_END},{"SHIFT_COMMA",VK_OEM_COMMA},{"SHIFT_TAB",VK_TAB}};
    std::istringstream words(value);
    for(std::string word;words>>word;){
        if(auto i=commands.find(word);i!=commands.end()){
            modifier=word.rfind("SHIFT_",0)==0?VK_SHIFT:0;
            const bool ok=send(sink,c,i->second);modifier=0;
            if(!ok)return false;
        }else for(unsigned char key:word){
            if(!((key>='A' && key<='Z') || (key>='0' && key<='9')) || !send(sink,c,key))return false;
        }
    }
    return true;
}

int wmain(int argc,wchar_t** argv){
    if(argc!=2)return 2;
    module=GetModuleHandleW(nullptr);
    isolatedHome=folder(module)+L"qa-user";
    if(!std::filesystem::create_directory(isolatedHome) ||
       !std::filesystem::create_directory(isolatedHome+L"\\Tingzi"))return 2;
    // The first dictionary load sees only this authored public fixture, not the user's phrases.
    { std::ofstream f(userPhraseFile(),std::ios::binary); f<<narrow(L"ㄒㄧㄣ-ㄌㄩˋ 心律 0\n"); if(!f)return 2; }
    std::ifstream file(std::filesystem::path(argv[1]),std::ios::binary);
    if(!file)return 2;
    size_t count=0;
    bool all=true;
    for(std::string row;std::getline(file,row);){
        if(!row.empty() && row.back()=='\r')row.pop_back();
        if(row.empty() || row.front()=='#')continue;
        std::istringstream cells(row);std::vector<std::string> values;
        for(std::string cell;std::getline(cells,cell,'\t');)values.push_back(cell);
        if(values.size()!=6 || (values[1]!="standard" && values[1]!="eten") ||
           (values[4]!="enter" && values[4]!="escape"))return 2;
        const Text preview=wide(values[3]),final=values[5]=="-"?L"":wide(values[5]);
        if(preview.empty() || (values[5]!="-" && final.empty()))return 2;
        layoutValue=values[1]=="eten"?1:0;
        const unsigned before=layoutReads;
        TestThread thread;TestContext c;
        ComPtr<ITfTextInputProcessorEx> service;
        ComPtr<IClassFactory> factory;
        // Exercise the real production factory and key sink, not a second IME implementation.
        if(FAILED(DllGetClassObject(serviceId,IID_PPV_ARGS(&factory))) ||
           FAILED(factory->CreateInstance(nullptr,IID_PPV_ARGS(&service))) ||
           FAILED(service->ActivateEx(&thread,42,TF_TMAE_SECUREMODE)) || !thread.sink)return 2;
        modifier=VK_CONTROL;
        bool ok=send(thread.sink.Get(),c,'A',false,false) && c.text.empty();
        modifier=0;
        c.rejectSync=true;
        // Refusal must give the first letter back without beginning a ghost composition.
        ok=ok && send(thread.sink.Get(),c,'S',true,false) && c.text.empty() && c.ended==0;
        c.rejectSync=false;
        ok=ok && sequence(thread.sink.Get(),c,values[2]) && layoutReads>before && c.text==preview && c.ended==0;
        ok=ok && send(thread.sink.Get(),c,values[4]=="enter"?VK_RETURN:VK_ESCAPE) && c.text==final && c.ended==1;
        ok=ok && send(thread.sink.Get(),c,VK_RETURN,false,false) && c.text==final && c.ended==1;
        service->Deactivate();c.flush();
        ok=ok && !thread.sink && thread.advised==1 && thread.unadvised==1 && processAttempts==0;
        std::cout<<(ok?"PASS ":"FAIL ")<<"TSF "<<(sizeof(void*)==8?"x64 ":"x86 ")<<values[0];
        if(!ok)std::cout<<" (fixture result: "<<narrow(c.text)<<", ended: "<<c.ended<<")";
        std::cout<<"\n";all=all && ok;++count;
    }
    return all && count>0?0:1;
}
