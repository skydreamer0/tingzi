#include "profile.h"
#include <cstdio>
#include <cwchar>

namespace {
const wchar_t clsidKey[]=L"SOFTWARE\\Classes\\CLSID\\{B6ECF4B2-9955-4C24-9BA8-3F7641F0792B}\\InprocServer32";
const wchar_t tipKey[]=L"SOFTWARE\\Microsoft\\CTF\\TIP\\{B6ECF4B2-9955-4C24-9BA8-3F7641F0792B}\\LanguageProfile\\0x00000404\\{CD4317C3-FFB3-4D28-BD1A-7BD8480EBB65}";
constexpr unsigned bits=sizeof(void*)*8;
bool isTingzi(const TF_INPUTPROCESSORPROFILE& p){
    return p.dwProfileType==TF_PROFILETYPE_INPUTPROCESSOR && p.langid==languageId
        && p.clsid==serviceId && p.guidProfile==profileId;
}
LSTATUS keyStatus(HKEY hive,const wchar_t* path,REGSAM view){
    HKEY key=nullptr;
    const auto result=RegOpenKeyExW(hive,path,0,KEY_QUERY_VALUE|view,&key);
    if(key) RegCloseKey(key);
    return result;
}
struct Snapshot {
    LSTATUS clsid64,clsid32,tip64,tip32,tipUser;
    bool bothClsid() const {return clsid64==ERROR_SUCCESS && clsid32==ERROR_SUCCESS;}
    bool completeMachineMarkers() const {return bothClsid() && tip64==ERROR_SUCCESS && tip32==ERROR_SUCCESS;}
    bool same(const Snapshot& s) const {
        return clsid64==s.clsid64 && clsid32==s.clsid32 && tip64==s.tip64
            && tip32==s.tip32 && tipUser==s.tipUser;
    }
};
Snapshot snapshot(){
    return {keyStatus(HKEY_LOCAL_MACHINE,clsidKey,KEY_WOW64_64KEY),
            keyStatus(HKEY_LOCAL_MACHINE,clsidKey,KEY_WOW64_32KEY),
            keyStatus(HKEY_LOCAL_MACHINE,tipKey,KEY_WOW64_64KEY),
            keyStatus(HKEY_LOCAL_MACHINE,tipKey,KEY_WOW64_32KEY),
            keyStatus(HKEY_CURRENT_USER,tipKey,0)};
}
void printSnapshot(const char* label,const Snapshot& s){
    printf("%s x%u clsid64=%ld clsid32=%ld tip64=%ld tip32=%ld tipUser=%ld\n",
           label,bits,s.clsid64,s.clsid32,s.tip64,s.tip32,s.tipUser);
}
void enumerate(ITfInputProcessorProfileMgr* manager,LANGID lang){
    ComPtr<IEnumTfInputProcessorProfiles> profiles;
    const auto open=manager->EnumProfiles(lang,&profiles);
    HRESULT done=E_UNEXPECTED;
    unsigned examined=0,matched=0;
    if(open==S_OK&&profiles){
        ULONG count=0;
        TF_INPUTPROCESSORPROFILE p{};
        while(examined<4096&&(done=profiles->Next(1,&p,&count))==S_OK&&count==1){
            ++examined;
            if(isTingzi(p)) ++matched;
        }
        if(examined==4096 || done==S_OK) done=E_UNEXPECTED;
    }
    printf("EnumProfiles(lang=0x%04X)=0x%08lX end=0x%08lX examined=%u matches=%u\n",
           unsigned(lang),(unsigned long)open,(unsigned long)done,examined,matched);
}
int observe(){
    const auto before=snapshot();
    printSnapshot("before",before);
    {
        ComPtr<ITfInputProcessorProfileMgr> mgr;
        auto hr=CoCreateInstance(CLSID_TF_InputProcessorProfiles,nullptr,CLSCTX_INPROC_SERVER,IID_PPV_ARGS(&mgr));
        printf("profile-manager=0x%08lX\n",(unsigned long)hr);
        if(FAILED(hr)) return 3;
        ComPtr<ITfCategoryMgr> categories;
        hr=CoCreateInstance(CLSID_TF_CategoryMgr,nullptr,CLSCTX_INPROC_SERVER,IID_PPV_ARGS(&categories));
        printf("category-manager=0x%08lX\n",(unsigned long)hr);
        TF_INPUTPROCESSORPROFILE p{};
        // Match the published setup status call; never instantiate its text service.
        hr=mgr->GetProfile(TF_PROFILETYPE_INPUTPROCESSOR,languageId,serviceId,profileId,nullptr,&p);
        printf("GetProfile(lang=0x%04X)=0x%08lX matches=%d flags=0x%lX\n",
               unsigned(languageId),(unsigned long)hr,hr==S_OK&&isTingzi(p),hr==S_OK?p.dwFlags:0ul);
        enumerate(mgr.Get(),languageId);
        enumerate(mgr.Get(),0);
        ComPtr<ITfInputProcessorProfiles> user;
        hr=mgr.As(&user);
        BOOL enabled=FALSE;
        if(SUCCEEDED(hr)) hr=user->IsEnabledLanguageProfile(serviceId,languageId,profileId,&enabled);
        printf("IsEnabledLanguageProfile=0x%08lX enabled=%d\n",(unsigned long)hr,hr==S_OK&&enabled);
        p={};
        hr=mgr->GetActiveProfile(GUID_TFCAT_TIP_KEYBOARD,&p);
        printf("GetActiveProfile(observer-session)=0x%08lX matches=%d observerThreadLang=0x%04X\n",
               (unsigned long)hr,hr==S_OK&&isTingzi(p),
               unsigned(LOWORD(reinterpret_cast<ULONG_PTR>(GetKeyboardLayout(0)))));
    }
    const auto after=snapshot();
    printSnapshot("after",after);
    printf("sameRegistryMarkers=%d (does not prove stability between samples)\n",before.same(after));
    return 0;
}
int selfTest(){
    TF_INPUTPROCESSORPROFILE p{};
    if(isTingzi(p))return 1;
    p.dwProfileType=TF_PROFILETYPE_INPUTPROCESSOR;p.langid=languageId;
    p.clsid=serviceId;p.guidProfile=profileId;
    if(!isTingzi(p))return 1;
    p.langid=0x0409;
    const Snapshot clsidOnly{0,0,2,2,2},partialTip{0,0,0,2,2},complete{0,0,0,0,2};
    if(isTingzi(p)||!clsidOnly.bothClsid()||clsidOnly.completeMachineMarkers()
        ||partialTip.completeMachineMarkers()||!complete.completeMachineMarkers())return 1;
    printf("PASS probe contract x%u (synthetic; no TSF or registry access)\n",bits);
    return 0;
}
}
int wmain(int argc,wchar_t** argv){
    if(argc==2&&wcscmp(argv[1],L"--self-test")==0)return selfTest();
    if(argc!=2||(wcscmp(argv[1],L"--once")&&wcscmp(argv[1],L"--wait-for-bindings")))return 2;
    if(wcscmp(argv[1],L"--wait-for-bindings")==0){
        const auto started=GetTickCount64();
        // Do not initialize COM until both CLSID and both language-profile
        // markers are visible. A CLSID can appear before RegisterProfile.
        auto last=snapshot();
        bool seenBothClsid=last.bothClsid(),seenTip64=last.tip64==ERROR_SUCCESS,seenTip32=last.tip32==ERROR_SUCCESS;
        printSnapshot("initial-watch",last);
        fflush(stdout);
        while(!last.completeMachineMarkers()){
            if(GetTickCount64()-started>=25000){
                printf("NOT_RUN x%u no sample with all four machine markers in 25s (sawBothClsid=%d sawTip64=%d sawTip32=%d)\n",
                       bits,seenBothClsid,seenTip64,seenTip32);
                return 4;
            }
            Sleep(5);
            const auto current=snapshot();
            seenBothClsid|=current.bothClsid();
            seenTip64|=current.tip64==ERROR_SUCCESS;
            seenTip32|=current.tip32==ERROR_SUCCESS;
            if(!current.same(last)){
                printf("markerTransitionAfterMs=%llu\n",(unsigned long long)(GetTickCount64()-started));
                printSnapshot("transition",current);
                fflush(stdout);
                last=current;
            }
        }
        printf("observedAllMachineMarkersAfterMs=%llu\n",(unsigned long long)(GetTickCount64()-started));
    }
    const auto com=CoInitializeEx(nullptr,COINIT_APARTMENTTHREADED);
    if(FAILED(com)){printf("COM initialization: 0x%08lX\n",(unsigned long)com);return 3;}
    const int result=observe();
    CoUninitialize();
    return result;
}
