#include "profile.h"
#include <shlobj.h>
#include <algorithm>
#include <filesystem>
#include <iostream>
// The source-included test uses only data beside its executable, never the user's
// learning database, word list or journal. The optional DLL mode is a separate test.
static HRESULT fixtureFolder(REFKNOWNFOLDERID id,DWORD,HANDLE,PWSTR* out){
    if(!out || id!=FOLDERID_LocalAppData)return E_INVALIDARG;
    *out=nullptr;
    wchar_t file[MAX_PATH]{};
    DWORD size=GetModuleFileNameW(nullptr,file,MAX_PATH);
    if(!size || size>=MAX_PATH)return E_FAIL;
    auto root=std::filesystem::path(file).parent_path().wstring();
    *out=static_cast<PWSTR>(CoTaskMemAlloc((root.size()+1)*sizeof(wchar_t)));
    if(!*out)return E_OUTOFMEMORY;
    std::copy(root.c_str(),root.c_str()+root.size()+1,*out);return S_OK;
}
#define SHGetKnownFolderPath fixtureFolder
static int vendorAttempts=0;
static constexpr CLSID vendorTestId={0x6ae9c62b,0x4354,0x4c22,{0xb1,0x4d,0x06,0x16,0xe4,0xaf,0xd0,0xbd}};
static HRESULT interceptedCreate(REFCLSID cls, IUnknown* outer, DWORD context, REFIID iid, void** out) {
    if(cls==vendorTestId){++vendorAttempts;*out=nullptr;return E_ACCESSDENIED;}
    return CoCreateInstance(cls,outer,context,iid,out);
}
// Intercept only the output-script preference in this source-included test; never write the real preference.
static DWORD fixtureSimplified=0;
static LSTATUS fixtureGetValue(HKEY key,LPCWSTR folder,LPCWSTR name,DWORD flags,LPDWORD type,PVOID out,LPDWORD bytes){
    if(name && (std::wstring(name)==L"SimplifiedOutput" || std::wstring(name)==L"FullWidth")){
        if(!out || !bytes || *bytes<sizeof(DWORD))return ERROR_INVALID_PARAMETER;
        if(type)*type=REG_DWORD;
        *static_cast<DWORD*>(out)=std::wstring(name)==L"FullWidth"?1:fixtureSimplified;*bytes=sizeof(DWORD);return ERROR_SUCCESS;
    }
    return RegGetValueW(key,folder,name,flags,type,out,bytes);
}
static LSTATUS fixtureSetKeyValue(HKEY,LPCWSTR,LPCWSTR name,DWORD type,LPCVOID data,DWORD bytes){
    if(!name || std::wstring(name)!=L"SimplifiedOutput" || type!=REG_DWORD || bytes!=sizeof(DWORD) || !data)
        return ERROR_ACCESS_DENIED;
    fixtureSimplified=*static_cast<const DWORD*>(data);return ERROR_SUCCESS;
}
#define RegGetValueW fixtureGetValue
#define RegSetKeyValueW fixtureSetKeyValue
static BYTE fixtureKeys[256]{};
static SHORT fixtureKeyState(int key){return key>=0 && key<256 && (fixtureKeys[key]&0x80)?SHORT(0x8000):0;}
#define GetKeyState fixtureKeyState
#define CoCreateInstance interceptedCreate
#include "service.cpp"
#undef CoCreateInstance
#undef SHGetKnownFolderPath
#undef RegGetValueW
#undef RegSetKeyValueW
#undef GetKeyState
#include "standalone_test_thread.h"
#include "standalone_test_context.h"
struct ThreadKeyboardState {
    BYTE original[256]{};
    BYTE neutral[256]{};
    bool captured=GetKeyboardState(original)!=FALSE;
    ~ThreadKeyboardState(){if(captured)SetKeyboardState(original);}
};
int wmain(int argc,wchar_t** argv){
    ThreadKeyboardState keyboard;
    if(!keyboard.captured)return 2;
    std::cout<<"Initial thread modifiers ctrl="<<unsigned(keyboard.original[VK_CONTROL])
             <<" shift="<<unsigned(keyboard.original[VK_SHIFT])<<" alt="<<unsigned(keyboard.original[VK_MENU])
             <<" lwin="<<unsigned(keyboard.original[VK_LWIN])<<" rwin="<<unsigned(keyboard.original[VK_RWIN])<<"\n";
    if(!SetKeyboardState(keyboard.neutral))return 2;
    module=GetModuleHandleW(nullptr);
    TestThread mgr;
    ITfTextInputProcessorEx* service=nullptr;
    HMODULE tested=nullptr;
    if(argc==2){
        tested=LoadLibraryW(argv[1]);
        if(!tested)return 2;
        auto get=reinterpret_cast<HRESULT(WINAPI*)(REFCLSID,REFIID,void**)>(GetProcAddress(tested,"DllGetClassObject"));
        ComPtr<IClassFactory> factory;
        if(!get || FAILED(get(serviceId,IID_PPV_ARGS(&factory))) || FAILED(factory->CreateInstance(nullptr,IID_PPV_ARGS(&service))))return 2;
    }else service=new Service;
    ComPtr<ITfCompositionSink> compositionSink;
    service->QueryInterface(IID_PPV_ARGS(&compositionSink));
    // Re-enter the sink at publication: no real key injection, window, or profile switch.
    // Install both observers before the new IME can receive its first keystroke.
    TestContext early;
    bool firstReady=false;
    mgr.whenPublished=[&](ITfKeyEventSink* sink){
        BOOL wants=FALSE,ate=FALSE,discarded=FALSE;
        sink->OnSetFocus(TRUE);
        sink->OnTestKeyDown(&early,'S',0,&wants);
        sink->OnKeyDown(&early,'S',0,&ate);
        std::cout<<"Publication: focus="<<mgr.focusAdvised<<" wants="<<wants<<" eaten="<<ate<<" preedit="<<(early.text==L"ㄋ")<<"\n";
        firstReady=mgr.focusAdvised==1 && wants && ate && early.text==L"ㄋ";
        if(ate)sink->OnKeyDown(&early,VK_ESCAPE,0,&discarded);
    };
    HRESULT result=service->ActivateEx(&mgr,42,TF_TMAE_SECUREMODE);
    bool ok=SUCCEEDED(result)&&vendorAttempts==0&&mgr.advised==1&&mgr.sink;
    std::cout<<(ok?"PASS ":"FAIL ")<<(tested?"packaged DLL factory/sink activation":"included service activation without external services")<<" own sink="<<mgr.advised<<" hr="<<std::hex<<result<<"\n";
    if(!tested)std::cout<<"External service attempts="<<vendorAttempts<<"\n";
    if(!ok){compositionSink.Reset();service->Release();if(tested)FreeLibrary(tested);return 1;}
    auto check=[&](bool condition,const char* name){std::cout<<(condition?"PASS ":"FAIL ")<<name<<"\n";ok=ok&&condition;};
    check(firstReady,"immediate callback sees ready input and focus subscription");
    TestContext first,second;
    auto key=[&](TestContext& c,WPARAM k){BOOL eaten=FALSE;mgr.sink->OnKeyDown(&c,k,0,&eaten);return eaten!=FALSE;};
    BYTE control[256]{};control[VK_CONTROL]=0x80;
    if(!tested)std::copy(std::begin(control),std::end(control),fixtureKeys);
    if(tested && !SetKeyboardState(control))return 2;
    check(!key(first,'S')&&first.text.empty(),"thread-local Control modifier passes key through");
    if(!tested)std::fill(std::begin(fixtureKeys),std::end(fixtureKeys),0);
    if(tested && !SetKeyboardState(keyboard.neutral))return 2;
    mgr.sink->OnSetFocus(FALSE);mgr.sink->OnSetFocus(TRUE);
    check(key(first,'S')&&first.text==L"ㄋ","first key through TSF key sink");
    key(first,'U');key(first,'3');key(first,VK_DOWN);key(first,'2');
    check(first.text==L"妳"&&first.ended==0,"second candidate remains preedit");
    key(first,VK_RETURN);check(first.text==L"妳"&&first.ended==1,"Enter commits once");
    check(!key(first,VK_RETURN)&&first.ended==1,"second Enter passes through");
    first.text.clear();key(first,'U');key(first,VK_SPACE);key(first,VK_ESCAPE);
    check(first.text.empty()&&first.ended==2,"Esc cancels preedit");
    key(first,'S');mgr.sink->OnSetFocus(FALSE);
    check(!key(first,VK_RETURN)&&first.text==L"ㄋ","losing focus rejects Enter before async cleanup");
    check(!key(second,'S')&&second.text.empty(),"new field cannot receive old preedit");
    first.flush();
    check(first.text.empty()&&key(second,'S')&&second.text==L"ㄋ","old field canceled before new field accepts key");
    mgr.sink->OnSetFocus(FALSE);
    compositionSink->OnCompositionTerminated(1,static_cast<ITfComposition*>(&second));
    second.text.clear();
    check(key(second,'U')&&second.text==L"ㄧ","same field can start after external termination");
    second.flush();
    check(second.text==L"ㄧ","stale focus cleanup cannot erase new composition");
    key(second,VK_ESCAPE);
    second.rejectAsync=true;key(second,'S');mgr.sink->OnSetFocus(FALSE);
    check(!key(second,VK_RETURN)&&second.text==L"ㄋ","failed cleanup cannot commit old field");
    second.rejectAsync=false;mgr.sink->OnSetFocus(TRUE);second.flush();
    check(second.text.empty()&&key(first,'U')&&first.text==L"ㄧ","focus return retries failed cleanup");
    key(first,VK_ESCAPE);
    key(first,'S');int oldSelection=first.selectionWrites;
    service->Deactivate(); // Do not flush: Windows may deliver a queued cancellation after reactivation.
    TestThread next;
    check(SUCCEEDED(service->ActivateEx(&next,43,TF_TMAE_SECUREMODE)) && next.sink,"reactivates while old field cleanup is pending");
    BOOL ate=FALSE;
    if(next.sink)next.sink->OnKeyDown(&second,'U',0,&ate);
    check(ate && second.text==L"ㄧ","first key in new field is not held by old activation");
    first.flush();
    check(first.text.empty() && first.selectionWrites==oldSelection && second.text==L"ㄧ","retired field clears only its own preedit and does not move the caret");
    if(next.sink)next.sink->OnKeyDown(&second,VK_ESCAPE,0,&ate);
    if(next.sink)next.sink->OnKeyDown(&second,'S',0,&ate);
    service->Deactivate();
    second.text=L"host-owned"; // The host changed the old range before its pending cancellation.
    second.flush();
    check(second.text==L"host-owned","retired cleanup preserves host edits");
    first.flush();second.flush();
    ok=ok&&mgr.unadvised==1&&!mgr.sink;
    if(!tested){
        TestThread shapeMgr;
        check(SUCCEEDED(service->ActivateEx(&shapeMgr,44,TF_TMAE_SECUREMODE)), "one-shot fixture activates");
        auto shape=static_cast<Service*>(service);
        TestContext field;
        auto state=[&](){return shape->inputMode().fullWidth;};
        auto direct=[&](wchar_t c){return shape->edit(&field,literalKey|c,1);};
        check(!state(),"shape starts half despite legacy registry FullWidth=1");
        shape->chooseFullWidth(true);
        check(state() && direct(L'A')==S_OK && field.text==L"Ａ" && !state(),"one printable commit consumes full-width");
        check(direct(L'B')==S_OK && field.text==L"B","following commit is half width");
        shape->chooseFullWidth(true);
        check(direct(L'字')==S_OK && field.text==L"字" && state(),"a Chinese-only commit does not spend one-shot");
        shape->chooseSimplified(true);
        check(shape->inputMode().simplified && fixtureSimplified==1 && state(),"simplified script selection is independent of width");
        shape->chooseSimplified(false);
        check(!shape->inputMode().simplified && fixtureSimplified==0 && state(),"traditional script selection keeps pending width");
        field.rejectText=true;
        check(FAILED(direct(L'!')) && state(),"a rejected document write does not spend width");
        field.rejectText=false;
        check(direct(L'!')==S_OK && field.text==L"！" && !state(),"punctuation spends pending one-shot");
        shape->chooseFullWidth(true);
        BOOL wantsEscape=TRUE;
        shapeMgr.sink->OnTestKeyDown(&field,VK_ESCAPE,0,&wantsEscape);
        check(!wantsEscape && !state(),"Escape disarms and passes through with no preedit");
        shape->chooseFullWidth(true);
        shapeMgr.sink->OnSetFocus(FALSE);
        check(!state(),"focus loss disarms");
        shapeMgr.sink->OnSetFocus(TRUE);
        check(!state(),"focus return stays half");
        std::wstring mixed=L"甲A2";
        check(widenFirstEligible(mixed) && mixed==L"甲Ａ2","only first eligible glyph is converted");
        service->Deactivate();
    }
    // A failed focus subscription must never expose a key sink; a failed key
    // subscription must roll back focus advice and allow an immediate retry.
    TestThread retry;
    retry.focusResult=E_FAIL;
    check(FAILED(service->ActivateEx(&retry,43,TF_TMAE_SECUREMODE)) && !retry.sink && !retry.advised,
          "failure to subscribe focus never publishes a partially active keyboard");
    retry.focusResult=S_OK;retry.keyResult=E_FAIL;
    check(FAILED(service->ActivateEx(&retry,43,TF_TMAE_SECUREMODE)) && !retry.sink &&
          retry.focusAdvised==1 && retry.focusRemoved==1,"failed keyboard registration rolls back focus");
    retry.keyResult=S_OK;
    check(SUCCEEDED(service->ActivateEx(&retry,43,TF_TMAE_SECUREMODE)) && retry.sink,"activation can retry after registration failure");
    service->Deactivate();
    check(!retry.sink && retry.focusRemoved==2,"deactivation removes retried subscriptions");
    TestThread partial;
    partial.failAfterCallback=true;
    partial.whenPublished=[&](ITfKeyEventSink* s){s->OnKeyDown(&first,'S',0,&ate);};
    check(FAILED(service->ActivateEx(&partial,44,TF_TMAE_SECUREMODE)) && ate && !partial.sink,"rollback handles a composition started inside failed advice");
    partial.failAfterCallback=false;
    partial.whenPublished={};
    check(SUCCEEDED(service->ActivateEx(&partial,44,TF_TMAE_SECUREMODE)) && partial.sink,"retry after reentrant failure");
    if(partial.sink)partial.sink->OnKeyDown(&first,'U',0,&ate);
    first.flush();
    check(ate && first.text==L"ㄧ","late rollback cannot erase a new composition in the same field");
    if(partial.sink)partial.sink->OnKeyDown(&first,VK_ESCAPE,0,&ate);
    service->Deactivate();first.flush();second.flush();
    // Two retired sessions in the same field; the new client's text is identical
    // to theirs. Content comparison alone would erase the new composition.
    for(TfClientId id:{TfClientId(51),TfClientId(52),TfClientId(53)}){
        check(SUCCEEDED(service->ActivateEx(&partial,id,TF_TMAE_SECUREMODE)) && partial.sink,"starts a distinct keyboard client");
        if(partial.sink)partial.sink->OnKeyDown(&first,'S',0,&ate);
        if(id!=53)service->Deactivate();
    }
    first.flush();
    check(ate && first.text==L"ㄋ","retired clients cannot erase identical new text");
    if(partial.sink)partial.sink->OnKeyDown(&first,VK_ESCAPE,0,&ate);
    service->Deactivate();first.flush();
    // Leaving with a syllable half typed: the half goes, the characters already typed stay.
    {
        TestThread leaving;
        TestContext field;
        BOOL took=FALSE;
        auto type=[&](const char* keys){for(;*keys;++keys)leaving.sink->OnKeyDown(&field,WPARAM(*keys),0,&took);};
        auto endedByWindows=[&]{compositionSink->OnCompositionTerminated(1,static_cast<ITfComposition*>(&field));};
        check(SUCCEEDED(service->ActivateEx(&leaving,60,TF_TMAE_SECUREMODE)) && leaving.sink,"starts for leaving a composition");
        if(leaving.sink){
            type("JI");
            check(field.text==L"ㄨㄛ","a half-typed syllable shows in the field");
            endedByWindows();
            check(field.text.empty(),"switching keyboards takes the half-typed syllable out of the field");
            type("S");
            check(took && field.text==L"ㄋ","the first key after switching back is taken");
            leaving.sink->OnKeyDown(&field,VK_ESCAPE,0,&took);
            const int ended=field.ended;
            type("SU3CL3JI");
            check(field.text==L"你好ㄨㄛ","characters stand before the half-typed syllable");
            endedByWindows();
            check(field.text==L"你好" && field.ended==ended,"switching keyboards keeps the characters already typed");
            field.text.clear();type("SU3CL3");endedByWindows();
            check(field.text==L"你好","switching keyboards with nothing half typed changes nothing");
            field.text.clear();type("SU3CL3");leaving.sink->OnKeyDown(&field,VK_LEFT,0,&took);type("JI");
            check(field.text==L"你ㄨㄛ好","a syllable can be half typed inside the sentence");
            endedByWindows();
            check(field.text==L"你好","only the half-typed syllable goes from inside the sentence");
            field.text.clear();type("JI");field.text=L"host-owned";endedByWindows();
            check(field.text==L"host-owned","text the program changed is left alone when it ends the composition");
            field.text.clear();type("JI");field.rejectText=true;endedByWindows();field.rejectText=false;
            check(field.text==L"ㄨㄛ","a refused edit leaves the document as it was");
            field.text.clear();type("S");
            check(took && field.text==L"ㄋ","typing goes on after a refused edit");
            leaving.sink->OnKeyDown(&field,VK_ESCAPE,0,&took);
            type("SU3CL3JI");leaving.sink->OnSetFocus(FALSE);field.flush();
            check(field.text==L"你好","losing focus keeps the characters and drops the half-typed syllable");
            field.text.clear();leaving.sink->OnSetFocus(TRUE);field.flush();type("SU3CL3JI");
            check(field.text==L"你好ㄨㄛ","typing starts again after losing focus");
        }
        service->Deactivate();field.flush();
        check(field.text==L"你好","deactivation keeps the characters and drops the half-typed syllable");
    }
    if(!tested){
        // Learned choices are dropped once a password field has focus; the text already shown must still be recognised.
        std::error_code ignored;
        const auto store=std::filesystem::path(localLearningDir())/L"preferences.sqlite3";
        std::filesystem::remove(store,ignored);
        {
            Learning learned(localLearningDir(),true);
            const std::vector<Correction> pick{{{L"^",L"ㄋㄧˇ"},L"妳"}};
            check(learned.enable(true) && learned.save(pick) && learned.save(pick),"a choice is learned beside the test");
        }
        TestThread learning;
        TestContext field;
        field.plainScope=true;
        BOOL took=FALSE;
        check(SUCCEEDED(service->ActivateEx(&learning,61,0)) && learning.sink,"starts with learning allowed");
        if(learning.sink){
            for(const char* k="SU3JI";*k;++k)learning.sink->OnKeyDown(&field,WPARAM(*k),0,&took);
            check(field.text==L"妳ㄨㄛ","the learned character shows before the half-typed syllable");
            field.plainScope=false;
            learning.sink->OnSetFocus(FALSE);field.flush();
            check(field.text==L"妳","moving to a field without learning still drops the half-typed syllable");
        }
        service->Deactivate();field.flush();
        std::filesystem::remove(store,ignored);
    }
    compositionSink.Reset();service->Release();
    if(tested)FreeLibrary(tested);
    std::cout<<(ok?"PASS ":"FAIL ")<<"standalone TSF contract deactivation\n";
    return ok?0:1;
}
