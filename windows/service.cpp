#include "profile.h"
#include "engine.h"
#include <cstdint>
#include <iterator>
#include <memory>
#include <initguid.h>
#include <inputscope.h>
#include "candidates.h"
#include "composition_line.h"
#include "journal.h"
#include "english_lock.h"
#include "status_bar.h"
#include "mode_hint.h"
#ifndef TINGZI_STANDALONE
#include "float_profile.h"
#endif
using namespace tingzi;
namespace {
HMODULE module;
long liveObjects;
// How often each repeating problem has happened in this program, for the record; see noteOften.
long keysRefused,keysWhileEnding,staleEdits,endedByProgram,editFailures,activations;
class Service;
// Leaving a composition keeps its characters and takes away only the Zhuyin that is not a syllable yet.
// S_FALSE when there is none, or when the program has changed the text since: that text is not ours to edit.
// The application's caret is left to the application.
HRESULT eraseUnfinished(TfEditCookie ec,ITfRange* range,const Input::Unfinished& left){
    if(!left.count || !range)return S_FALSE;
    std::vector<wchar_t> buffer(left.shown.size()+1);
    ULONG read=0;
    HRESULT hr=range->GetText(ec,0,buffer.data(),ULONG(buffer.size()),&read);
    if(FAILED(hr))return hr;
    if(Text(buffer.data(),read)!=left.shown)return S_FALSE;
    ComPtr<ITfRange> part;LONG moved=0;
    if(FAILED(hr=range->Clone(&part)) || FAILED(hr=part->Collapse(ec,TF_ANCHOR_START)) ||
       FAILED(hr=part->ShiftEnd(ec,LONG(left.at+left.count),&moved,nullptr)))return hr;
    if(moved!=LONG(left.at+left.count))return E_FAIL;
    if(FAILED(hr=part->ShiftStart(ec,LONG(left.at),&moved,nullptr)))return hr;
    if(moved!=LONG(left.at))return E_FAIL;
    return part->SetText(ec,0,L"",0);
}
// The same for a composition about to end or just ended, with a line in the record when the Zhuyin has to stay.
void eraseUnfinished(TfEditCookie ec,ITfComposition* ending,const Input::Unfinished& left){
    if(!left.count)return;
    ComPtr<ITfRange> range;
    HRESULT hr=ending->GetRange(&range);
    if(SUCCEEDED(hr))hr=eraseUnfinished(ec,range.Get(),left);
    if(FAILED(hr))noteOften(editFailures,L"沒拼完的注音清不掉 "+hex(hr));
    else if(hr==S_FALSE)noteOften(editFailures,L"文字和組字內容不同，沒拼完的注音留在原處");
}
class KeyEdit final:public ITfEditSession {
    long refs=1;
    ComPtr<ITfContext> context;
    Service* owner;
    std::optional<WPARAM> key;
    std::optional<unsigned long long> generation;
    ComPtr<ITfComposition> retired;
    Input::Unfinished retiredText;
    bool retirement=false;
    TfClientId retirementClient=TF_CLIENTID_NULL;
public:
    KeyEdit(Service* owner,ITfContext* context,std::optional<WPARAM> key,std::optional<unsigned long long> generation={});
    ~KeyEdit();
    void retire(ITfComposition* old,Input::Unfinished text,TfClientId id){retirement=true;retired=old;retiredText=std::move(text);retirementClient=id;}
    void beforeFieldReuse(TfEditCookie ec,TfClientId id){
        // A write lock from a different client must never end the old client's composition.
        // Its own queued edit can end it, but must not erase text subsequently written here.
        if(id==retirementClient)finishRetired(ec);else retiredText={};
    }
    bool retiringIn(ITfContext* c) const {return retired && context.Get()==c;}
    HRESULT finishRetired(TfEditCookie ec);
    STDMETHODIMP QueryInterface(REFIID iid,void** ptr) override {
        if(!ptr)return E_POINTER;
        *ptr=nullptr;
        if(iid!=IID_IUnknown && iid!=IID_ITfEditSession)return E_NOINTERFACE;
        *ptr=static_cast<ITfEditSession*>(this);AddRef();return S_OK;
    }
    STDMETHODIMP_(ULONG) AddRef() override {return InterlockedIncrement(&refs);}
    STDMETHODIMP_(ULONG) Release() override {long n=InterlockedDecrement(&refs);if(!n)delete this;return n;}
    STDMETHODIMP DoEditSession(TfEditCookie ec) override;
};
// Reads where the caret is, for the brief 中／英 全／半 hint.
class HintRead final:public ITfEditSession {
    long refs=1;
    Service* owner;
    ComPtr<ITfContext> context;
    const std::uint64_t generation;
public:
    HintRead(Service*,ITfContext*,std::uint64_t);
    ~HintRead();
    STDMETHODIMP QueryInterface(REFIID iid,void** out) override {
        if(!out)return E_POINTER;
        *out=nullptr;if(iid!=IID_IUnknown && iid!=IID_ITfEditSession)return E_NOINTERFACE;
        *out=static_cast<ITfEditSession*>(this);AddRef();return S_OK;
    }
    STDMETHODIMP_(ULONG) AddRef() override {return InterlockedIncrement(&refs);}
    STDMETHODIMP_(ULONG) Release() override {auto n=InterlockedDecrement(&refs);if(!n)delete this;return n;}
    STDMETHODIMP DoEditSession(TfEditCookie ec) override;
};
#ifndef TINGZI_STANDALONE
class FloatRead final:public ITfEditSession {
    long refs=1;
    Service* owner;
    ComPtr<ITfContext> context;
    const std::uint64_t generation;
    const FloatOwner window;
public:
    FloatRead(Service*,ITfContext*,std::uint64_t,FloatOwner);
    ~FloatRead();
    STDMETHODIMP QueryInterface(REFIID iid,void** out) override {
        if(!out)return E_POINTER;
        *out=nullptr;if(iid!=IID_IUnknown && iid!=IID_ITfEditSession)return E_NOINTERFACE;
        *out=static_cast<ITfEditSession*>(this);AddRef();return S_OK;
    }
    STDMETHODIMP_(ULONG) AddRef() override {return InterlockedIncrement(&refs);}
    STDMETHODIMP_(ULONG) Release() override {auto n=InterlockedDecrement(&refs);if(!n)delete this;return n;}
    STDMETHODIMP DoEditSession(TfEditCookie ec) override;
};
#endif
class Service final:public ITfTextInputProcessorEx, public ITfKeyEventSink, public ITfCompositionSink, public ITfThreadMgrEventSink, public ITfThreadFocusSink, public ITfTextLayoutSink, public ITfCompartmentEventSink, public ModeOwner
#ifndef TINGZI_STANDALONE
    , public ITfInputProcessorProfileActivationSink
#endif
{
    long refs=1;
    ComPtr<ITfThreadMgr> thread;
    TfClientId client=TF_CLIENTID_NULL;
    DWORD focusCookie=TF_INVALID_COOKIE;
    DWORD threadFocusCookie=TF_INVALID_COOKIE;
    ComPtr<ITfComposition> composition;
    ComPtr<ITfContext> composingIn;
    CandidateWindow menu;
    CompositionLine line;
    DWORD layoutCookie=TF_INVALID_COOKIE;
    std::optional<RECT> lastAnchor;
    HWND anchorParent=nullptr;
    bool losingFocus=false;
    unsigned long long compositionGeneration=0;
    // Non-owning: a queued edit holds the service alive and removes itself on destruction.
    std::vector<KeyEdit*> retiringEdits;
    DWORD activationFlags=0;
    DWORD learningStatus=0;
    static const Dictionary& dictionary() {
        static const Dictionary data=[] {
            Dictionary bundled;
            auto dir=folder(module);
            bundled.load(dir);
            bundled.loadPairs(dir+L"pairs.txt");
            return bundled;
        }();
        return data;
    }
    // A service belongs to one TSF apartment. Never mutate the bundled, process-wide dictionary.
    struct Seen {
        std::filesystem::file_time_type phrases,templates; std::vector<std::pair<Text,Text>> learned;
        bool operator==(const Seen& o) const {return phrases==o.phrases && templates==o.templates && learned==o.learned;}
    };
    std::optional<Seen> last;
    std::shared_ptr<const Dictionary::UserPhrases> userWords;
    // Refresh at composition boundaries; retained Input copies keep a stable view.
    void refreshUserWords(Input& state,const std::vector<NewWord>& learned){
        auto stamp=[](const Text& file){std::error_code error;auto at=std::filesystem::last_write_time(std::filesystem::path(file),error);return error?std::filesystem::file_time_type{}:at;};
        Seen now{stamp(userPhraseFile()),stamp(userTemplateFile()),{}};
        for(const auto& word:learned)now.learned.push_back({word.reading,word.text});
        if(!last || !(*last==now)){
            auto words=Dictionary::readUser(userPhraseFile());
            for(auto& word:Dictionary::readTemplates(userTemplateFile()))words.push_back(std::move(word));
            for(const auto& word:learned)words.push_back({word.reading,word.text,userPhraseScore});
            userWords=dictionary().withUserWords(words);
            last=std::move(now);
        }
        state.setUserWords(userWords);
    }
    std::unique_ptr<Input> input;
    // A standalone symbol list is selectable without any text in the composition.
    static bool menuOnly(const Input& state){return state.selecting() && !state.active();}
    static bool atSelection(ITfContext* context,TfEditCookie ec,ITfRange* range){
        TF_SELECTION selection{};ULONG fetched=0;
        const HRESULT hr=context->GetSelection(ec,TF_DEFAULT_SELECTION,1,&selection,&fetched);
        ComPtr<ITfRange> current;current.Attach(selection.range);
        BOOL sameStart=FALSE,sameEnd=FALSE;
        return SUCCEEDED(hr) && fetched==1 && current &&
            SUCCEEDED(range->IsEqualStart(ec,current.Get(),TF_ANCHOR_START,&sameStart)) && sameStart &&
            SUCCEEDED(range->IsEqualEnd(ec,current.Get(),TF_ANCHOR_END,&sameEnd)) && sameEnd;
    }
    bool chinese=true, shiftPending=false;
    bool englishLocked=false;
    ULONGLONG refreshEnglishAfter=0;
    static bool englishLockForProcess(){
        static const Text exe=[] {
            wchar_t path[32768];
            const auto n=GetModuleFileNameW(nullptr,path,DWORD(std::size(path)));
            if(!n || n>=std::size(path))return Text{};
            const std::wstring_view name(path,n);
            const auto cut=name.find_last_of(L"\\/");
            return Text(name.substr(cut==std::wstring_view::npos?0:cut+1));
        }();
        wchar_t names[englishLockBuffer];
        DWORD bytes=sizeof(names);
        const auto rc=RegGetValueW(HKEY_CURRENT_USER,L"Software\\Tingzi\\Engine",L"EnglishLockPrograms",
                                   RRF_RT_REG_MULTI_SZ,nullptr,names,&bytes);
        return rc==ERROR_SUCCESS && bytes<=sizeof(names) && bytes%sizeof(wchar_t)==0 &&
            englishLockListed(exe,names,bytes/sizeof(wchar_t));
    }
    void refreshEnglishLock(){
        // A settings change cannot take a key or force-update an active composition/candidate,
        // nor steal the release of a Shift that has already entered the existing mode gesture.
        if(!input || losingFocus || composition || input->active() || input->selecting() || shiftPending)return;
        const auto now=GetTickCount64();
        if(now<refreshEnglishAfter)return;
        refreshEnglishAfter=now+250;
        const bool chosen=!(activationFlags&(TF_TMAE_SECUREMODE|TF_TMAE_COMLESS|TF_TMAE_CONSOLE)) && englishLockForProcess();
        if(chosen!=englishLocked){englishLocked=chosen;clearWidth();indicateMode();}
    }
    // Per-focus, one-shot shape. Never inherit a persistent FullWidth setting from older versions.
    bool fullWidth=false;
    void clearWidth(){
        if(!fullWidth)return;
        fullWidth=false;
        indicateMode();statusBar.update();
    }
    // Full-width cannot change in the middle of a composition or a list, the same as with Shift+Space.
    bool canChangeWidth() const {return !losingFocus && input && !input->active() && !input->selecting();}
    void switchWidth(){fullWidth=!fullWidth;indicateMode();refreshStatusBar();briefHint();}
    // GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION. Windows' own Shift+Space ("shape toggle") for Traditional
    // Chinese changes its full-shape flag before the key reaches this input method, so the flag is followed too.
    static constexpr GUID conversionId={0xccf05dd8,0x4a87,0x11d7,{0xa6,0xe2,0x00,0x06,0x5b,0x84,0x43,0x5c}};
    ComPtr<ITfCompartment> conversion;
    DWORD conversionCookie=TF_INVALID_COOKIE;
    LONG conversionValue() const {
        return (chinese && !englishLocked?TF_CONVERSIONMODE_NATIVE:0)|(fullWidth && !englishLocked?TF_CONVERSIONMODE_FULLSHAPE:0);
    }
    void publishConversion(){
        if(!conversion || client==TF_CLIENTID_NULL)return;
        VARIANT now;VariantInit(&now);
        if(SUCCEEDED(conversion->GetValue(&now)) && now.vt==VT_I4 && now.lVal==conversionValue())return;
        VariantClear(&now);
        VARIANT next;VariantInit(&next);next.vt=VT_I4;next.lVal=conversionValue();
        conversion->SetValue(client,&next);
    }
    void watchConversion(){
        ComPtr<ITfCompartmentMgr> compartments;
        if(!thread || FAILED(thread.As(&compartments)) || FAILED(compartments->GetCompartment(conversionId,&conversion)) || !conversion){conversion.Reset();return;}
        ComPtr<ITfSource> source;
        if(FAILED(conversion.As(&source)) ||
           FAILED(source->AdviseSink(__uuidof(ITfCompartmentEventSink),static_cast<ITfCompartmentEventSink*>(this),&conversionCookie)))
            conversionCookie=TF_INVALID_COOKIE;
        publishConversion();
    }
    void unwatchConversion(){
        ComPtr<ITfSource> source;
        if(conversion && conversionCookie!=TF_INVALID_COOKIE && SUCCEEDED(conversion.As(&source)))source->UnadviseSink(conversionCookie);
        conversionCookie=TF_INVALID_COOKIE;conversion.Reset();
    }
    // When Windows switched for this Shift+Space already, the same key reaching this input method must not switch back.
    ULONGLONG shapeSwitchedAt=0;
    StatusBar statusBar;
    bool showsStatusBar() const {return !(activationFlags&(TF_TMAE_SECUREMODE|TF_TMAE_COMLESS|TF_TMAE_CONSOLE)) && input;}
    // This thread has the keyboard and Windows sends its keys to this input method.
    bool ownsKeyboard() const {
        if(!thread || !StatusBar::inFront(GetCurrentThreadId()))return false;
        ComPtr<ITfKeystrokeMgr> keys;CLSID foreground{};
        return SUCCEEDED(thread.As(&keys)) && keys->GetForeground(&foreground)==S_OK && foreground==serviceId;
    }
    // Switching to this keyboard in a window that already has focus, a field getting focus, or a
    // composition starting all show the bar, not only a window coming to the front.
    void refreshStatusBar(){
        if(!statusBar.visible() && showsStatusBar() && ownsKeyboard())statusBar.show(module,this);
    }
    // 切換時提示: called only after the user's own switch has taken effect, never when focus, a program's
    // English lock or another program's choice changes the mode. A newer switch or a focus change makes
    // a pending caret read stale.
    ModeHint modeHint;
    std::uint64_t hintGeneration=0;
    void dropHint(){++hintGeneration;modeHint.hide();}
    void briefHint(){
        ++hintGeneration;
        if(statusHint()!=StatusHint::Brief || !showsStatusBar() || !ownsKeyboard()){modeHint.hide();return;}
        ComPtr<ITfDocumentMgr> doc;ComPtr<ITfContext> top;
        if(FAILED(thread->GetFocus(&doc)) || !doc || FAILED(doc->GetTop(&top)) || !top){modeHint.hide();return;}
        auto read=new HintRead(this,top.Get(),hintGeneration);HRESULT ignored=E_FAIL;
        if(FAILED(top->RequestEditSession(client,read,TF_ES_ASYNCDONTCARE|TF_ES_READ,&ignored)))modeHint.hide();
        read->Release();
    }
public:
    void placeHint(ITfContext* c,TfEditCookie ec,std::uint64_t generation){
        if(generation!=hintGeneration)return;
        if(statusHint()!=StatusHint::Brief || !input || input->selecting() || !ownsKeyboard()){modeHint.hide();return;}
        ComPtr<ITfDocumentMgr> doc;ComPtr<ITfContext> top;
        if(FAILED(thread->GetFocus(&doc)) || !doc || FAILED(doc->GetTop(&top)) || top.Get()!=c){modeHint.hide();return;}
        TF_SELECTION selection{};ULONG count=0;
        const auto read=c->GetSelection(ec,TF_DEFAULT_SELECTION,1,&selection,&count);
        ComPtr<ITfRange> range;range.Attach(selection.range);
        // Password and PIN fields get no hint; nothing of the field's text is read.
        if(FAILED(read) || count!=1 || !range || !allowsOverlay(c,ec,range.Get())){modeHint.hide();return;}
        ComPtr<ITfContextView> view;HWND document=nullptr;
        if(FAILED(c->GetActiveView(&view)) || !view){modeHint.hide();return;}
        view->GetWnd(&document);
        if(!document)document=GetFocus();
        RECT caret{};BOOL clipped=FALSE;ComPtr<ITfRange> end;
        bool found=SUCCEEDED(range->Clone(&end)) && SUCCEEDED(end->Collapse(ec,TF_ANCHOR_END)) &&
            SUCCEEDED(view->GetTextExt(ec,end.Get(),&caret,&clipped)) && !clipped && caret.bottom>caret.top;
        if(!found && document){
            GUITHREADINFO info{sizeof(info)};
            if(GetGUIThreadInfo(GetCurrentThreadId(),&info) && info.hwndCaret &&
               GetAncestor(info.hwndCaret,GA_ROOT)==GetAncestor(document,GA_ROOT) && info.rcCaret.bottom>info.rcCaret.top){
                caret=info.rcCaret;MapWindowPoints(info.hwndCaret,nullptr,reinterpret_cast<POINT*>(&caret),2);found=true;
            }
        }
        // No caret to stand by: the taskbar indicator already shows the mode, so no place is guessed.
        if(!found){modeHint.hide();return;}
        const UINT dpi=document?GetDpiForWindow(document):0;
        modeHint.show(module,inputMode(),caret,dpi,input->active() && lineSize()>0);
    }
private:
    ModeButton* modeButton=nullptr;
    void addModeButton(){
        ComPtr<ITfLangBarItemMgr> items;
        if(!thread || FAILED(thread.As(&items)))return;
        auto button=new ModeButton(this,module);
        if(SUCCEEDED(items->AddItem(button)))modeButton=button;
        else {button->detach();button->Release();}
    }
    void removeModeButton(){
        if(!modeButton)return;
        ComPtr<ITfLangBarItemMgr> items;
        if(thread && SUCCEEDED(thread.As(&items)))items->RemoveItem(modeButton);
        modeButton->detach();modeButton->Release();modeButton=nullptr;
    }
    static bool otherModifier(){
        return ((GetKeyState(VK_CONTROL)|GetKeyState(VK_MENU)|GetKeyState(VK_LWIN)|GetKeyState(VK_RWIN))&0x8000)!=0;
    }
    bool widthSwitch(ITfContext* c,WPARAM k) const {
        return k==VK_SPACE && (GetKeyState(VK_SHIFT)&0x8000) && !otherModifier() && c && canChangeWidth();
    }
    static WPARAM printable(WPARAM k,LPARAM flags) {
        BYTE state[256];wchar_t typed[4];
        // Flag 4 asks Windows to translate without disturbing dead-key state.
        if(!GetKeyboardState(state) || ToUnicode(UINT(k),UINT((flags>>16)&0xff),state,typed,4,4)!=1)return 0;
        if(typed[0]<0x20 || typed[0]>0x7e)return 0;
        return typed[0];
    }
    static WPARAM withShift(WPARAM k){return (GetKeyState(VK_SHIFT)&0x8000)?(k|shiftKey):k;}
    static bool shift(WPARAM k){return k==VK_SHIFT || k==VK_LSHIFT || k==VK_RSHIFT;}
    bool canSwitch() const {return input && !input->selecting() && !otherModifier();}
    HANDLE launchingFloat=nullptr;
    bool profileReadyPending=false;
#ifndef TINGZI_STANDALONE
    friend class FloatRead;
    FloatPresence presence;
    std::uint64_t floatGeneration=0;
    DWORD profileCookie=TF_INVALID_COOKIE;
    bool keyFocus=false, profileDeactivated=false;
    ComPtr<ITfInputProcessorProfileMgr> profileMgr;
    static bool ordinaryProcess(){
        HANDLE token=nullptr;
        if(!OpenProcessToken(GetCurrentProcess(),TOKEN_QUERY,&token))return false;
        TOKEN_ELEVATION elevation{};DWORD bytes=0,container=0;
        const bool normal=GetTokenInformation(token,TokenElevation,&elevation,sizeof(elevation),&bytes) && !elevation.TokenIsElevated
            && GetTokenInformation(token,TokenIsAppContainer,&container,sizeof(container),&bytes) && !container;
        CloseHandle(token);return normal;
    }
    FloatOwner floatOwner() const {
        if(!keyFocus || profileDeactivated || !thread || !profileMgr ||
           (activationFlags&(TF_TMAE_SECUREMODE|TF_TMAE_COMLESS|TF_TMAE_CONSOLE)))return {};
        const HWND window=GetForegroundWindow(), focus=GetFocus();
        DWORD pid=0;const DWORD tid=GetWindowThreadProcessId(window,&pid);
        if(!window || !focus || pid!=GetCurrentProcessId() || tid!=GetCurrentThreadId() ||
           GetWindowThreadProcessId(focus,nullptr)!=tid || GetAncestor(focus,GA_ROOT)!=window)return {};
        GUITHREADINFO info{sizeof(info)};
        if(!GetGUIThreadInfo(tid,&info) || info.hwndFocus!=focus ||
           (info.flags&(GUI_INMENUMODE|GUI_SYSTEMMENUMODE|GUI_POPUPMENUMODE|GUI_INMOVESIZE)))return {};
        TF_INPUTPROCESSORPROFILE active{};
        // Query in the owning TSF apartment only, alongside foreground proof.
        if(profileMgr->GetActiveProfile(GUID_TFCAT_TIP_KEYBOARD,&active)!=S_OK ||
           active.dwProfileType!=TF_PROFILETYPE_INPUTPROCESSOR || active.langid!=languageId ||
           active.clsid!=serviceId || active.guidProfile!=profileId)return {};
        return {window,focus,pid,tid};
    }
    void clearPresence(){++floatGeneration;presence.clear();}
    void trackPresence(ITfDocumentMgr* doc=nullptr){
        clearPresence();
        const auto owner=floatOwner();
        if(!owner || !ordinaryProcess())return;
        ComPtr<ITfDocumentMgr> current;
        ComPtr<ITfContext> context;
        if(!doc){
            if(FAILED(thread->GetFocus(&current)) || !current)return;
            doc=current.Get();
        }
        if(FAILED(doc->GetTop(&context)) || !context)return;
        auto check=new FloatRead(this,context.Get(),floatGeneration,owner);
        HRESULT ignored=E_FAIL;
        context->RequestEditSession(client,check,TF_ES_ASYNCDONTCARE|TF_ES_READ,&ignored);
        check->Release(); // No lock or timer is held when the host declines the read.
    }
    void confirmPresence(ITfContext* c,TfEditCookie ec,std::uint64_t generation,FloatOwner owner){
        if(generation!=floatGeneration || !(owner==floatOwner()))return;
        ComPtr<ITfDocumentMgr> doc;ComPtr<ITfContext> top;
        if(FAILED(thread->GetFocus(&doc)) || !doc || FAILED(doc->GetTop(&top)) || top.Get()!=c)return;
        ComPtr<ITfContextView> view;HWND document=nullptr;
        if(FAILED(c->GetActiveView(&view)) || !view || FAILED(view->GetWnd(&document)) || !document ||
           GetAncestor(document,GA_ROOT)!=owner.window || GetWindowThreadProcessId(document,nullptr)!=owner.thread)return;
        TF_SELECTION selection{};ULONG count=0;
        auto read=c->GetSelection(ec,TF_DEFAULT_SELECTION,1,&selection,&count);
        ComPtr<ITfRange> range;range.Attach(selection.range);
        if(FAILED(read) || count!=1 || !range || !allowsOverlay(c,ec,range.Get(),true))return;
        // No text, selection/caret offsets, app names or credentials leave this process.
        if(generation==floatGeneration && owner==floatOwner())presence.publish(owner);
    }
#endif
    static bool signalFloat(const wchar_t* name){
        auto event=OpenEventW(EVENT_MODIFY_STATE,FALSE,name);
        if(!event)return false;
        const bool sent=SetEvent(event)!=FALSE;
        CloseHandle(event);return sent;
    }
    void indicateMode(){
        if(modeButton)modeButton->changed();
        statusBar.update();publishConversion();
#ifndef TINGZI_STANDALONE
        signalFloat(chinese&&!englishLocked?L"Local\\TingziChinese":L"Local\\TingziEnglish");
        signalFloat(fullWidth&&!englishLocked?L"Local\\TingziFullWidth":L"Local\\TingziHalfWidth");
#endif
    }
    void startFloat(){
#ifndef TINGZI_STANDALONE
        if(activationFlags&(TF_TMAE_SECUREMODE|TF_TMAE_COMLESS|TF_TMAE_CONSOLE))return;
        DWORD foreground=0;
        GetWindowThreadProcessId(GetForegroundWindow(),&foreground);
        if(foreground!=GetCurrentProcessId())return;
        HANDLE token=nullptr;
        if(!OpenProcessToken(GetCurrentProcess(),TOKEN_QUERY,&token))return;
        TOKEN_ELEVATION elevation{};DWORD bytes=0,container=0;
        bool normal=GetTokenInformation(token,TokenElevation,&elevation,sizeof(elevation),&bytes) && !elevation.TokenIsElevated
            && GetTokenInformation(token,TokenIsAppContainer,&container,sizeof(container),&bytes) && !container;
        CloseHandle(token);if(!normal)return;
        HANDLE running=OpenMutexW(SYNCHRONIZE,FALSE,L"Local\\TingziFloat020");
        if(running){
            CloseHandle(running);
            if(profileReadyPending){
                if(signalFloat(L"Local\\TingziFloatProfileReady"))profileReadyPending=false;
            }else signalFloat(L"Local\\TingziFloatReveal");
            return;
        }
        if(GetLastError()!=ERROR_FILE_NOT_FOUND)return;
        if(launchingFloat){
            if(WaitForSingleObject(launchingFloat,0)!=WAIT_OBJECT_0)return;
            CloseHandle(launchingFloat);launchingFloat=nullptr;
        }
        // Do not start an executable next to this DLL: an input host can still
        // hold a DLL from a previous cohort after installation.
        wchar_t programFiles[MAX_PATH];DWORD pathBytes=sizeof(programFiles);
        if(RegGetValueW(HKEY_LOCAL_MACHINE,L"SOFTWARE\\Microsoft\\Windows\\CurrentVersion",
                        L"ProgramFilesDir",RRF_RT_REG_SZ|RRF_SUBKEY_WOW6464KEY,
                        nullptr,programFiles,&pathBytes)!=ERROR_SUCCESS)return;
        Text dir=programFiles;
        if(dir.size()<3 || dir[1]!=L':' || dir[2]!=L'\\')return;
        dir+=L"\\Tingzi";
        const DWORD directory=GetFileAttributesW(dir.c_str());
        if(directory==INVALID_FILE_ATTRIBUTES || !(directory&FILE_ATTRIBUTE_DIRECTORY) ||
           (directory&FILE_ATTRIBUTE_REPARSE_POINT))return;
        Text app=dir+L"\\TingziLauncher.exe";
        const DWORD executable=GetFileAttributesW(app.c_str());
        if(executable==INVALID_FILE_ATTRIBUTES || (executable&(FILE_ATTRIBUTE_DIRECTORY|FILE_ATTRIBUTE_REPARSE_POINT)))return;
        STARTUPINFOW info{sizeof(info)}; PROCESS_INFORMATION proc{};
        Text command=L"\""+app+(profileReadyPending?L"\" --profile-ready":L"\" --reveal");
        if(CreateProcessW(app.c_str(),command.data(),nullptr,nullptr,FALSE,0,nullptr,dir.c_str(),&info,&proc)){
            CloseHandle(proc.hThread);launchingFloat=proc.hProcess;profileReadyPending=false;
        }
#endif
    }
    void hideMenu(){menu.hide();}
    void hideCompositionUI(){hideMenu();line.hide();lastAnchor.reset();anchorParent=nullptr;}
    void detachLayout(){
        if(layoutCookie!=TF_INVALID_COOKIE && composingIn){
            ComPtr<ITfSource> source;
            if(SUCCEEDED(composingIn.As(&source)))source->UnadviseSink(layoutCookie);
        }
        layoutCookie=TF_INVALID_COOKIE;
    }
    bool allowsOverlay(ITfContext* c,TfEditCookie ec,ITfRange* range,bool requireKnown=false) const {
        if(losingFocus || (activationFlags&(TF_TMAE_SECUREMODE|TF_TMAE_CONSOLE|TF_TMAE_COMLESS)))return false;
        TF_STATUS status{};
        const auto statusResult=c->GetStatus(&status);
        if((requireKnown && FAILED(statusResult)) || (SUCCEEDED(statusResult) && (status.dwDynamicFlags&TF_SD_READONLY)))return false;
        HWND focus=GetFocus();wchar_t cls[64]{};
        GetClassNameW(focus,cls,64);
        const bool plainEdit=!_wcsicmp(cls,L"Edit") || !_wcsnicmp(cls,L"RichEdit",8);
        if(plainEdit && (GetWindowLongPtrW(focus,GWL_STYLE)&(ES_PASSWORD|ES_READONLY)))return false;
        ComPtr<ITfReadOnlyProperty> prop;
        if(FAILED(c->GetAppProperty(GUID_PROP_INPUTSCOPE,&prop)) || !prop)return !requireKnown || plainEdit;
        VARIANT value;VariantInit(&value);
        HRESULT hr=prop->GetValue(ec,range,&value);
        ComPtr<ITfInputScope> scope;
        if(SUCCEEDED(hr) && value.vt==VT_UNKNOWN && value.punkVal)value.punkVal->QueryInterface(IID_PPV_ARGS(&scope));
        VariantClear(&value);
        if(!scope)return !requireKnown || plainEdit;
        InputScope* types=nullptr;UINT n=0;
        if(FAILED(scope->GetInputScopes(&types,&n)))return false;
        bool ok=!requireKnown || plainEdit || n>0;
        for(UINT i=0;i<n;++i){
            switch(types[i]){
            case IS_PASSWORD:case IS_PRIVATE:case IS_NUMERIC_PASSWORD:case IS_NUMERIC_PIN:
            case IS_ALPHANUMERIC_PIN:case IS_ALPHANUMERIC_PIN_SET: ok=false;break;
            default:break;
            }
        }
        CoTaskMemFree(types);return ok;
    }
    static bool learnable(ITfContext* c,TfEditCookie ec,ITfRange* range,DWORD flags) {
        if(flags & (TF_TMAE_SECUREMODE|TF_TMAE_COMLESS|TF_TMAE_CONSOLE))return false;
        wchar_t file[MAX_PATH]{};
        GetModuleFileNameW(nullptr,file,MAX_PATH);
        Text exe=std::filesystem::path(file).filename().wstring();
        if(!_wcsicmp(exe.c_str(),L"Code.exe") || !_wcsicmp(exe.c_str(),L"devenv.exe") || !_wcsicmp(exe.c_str(),L"WindowsTerminal.exe"))return false;
        HWND focus=GetFocus();wchar_t cls[128]{};GetClassNameW(focus,cls,128);
        if((!_wcsicmp(cls,L"Edit") || !_wcsnicmp(cls,L"RichEdit",8)) &&
            (GetWindowLongPtrW(focus,GWL_STYLE)&ES_PASSWORD) && SendMessageW(focus,EM_GETPASSWORDCHAR,0,0))return false;
        bool plain=!_wcsicmp(exe.c_str(),L"notepad.exe");
        ComPtr<ITfReadOnlyProperty> property;
        if(FAILED(c->GetAppProperty(GUID_PROP_INPUTSCOPE,&property)) || !property)return plain;
        VARIANT v;VariantInit(&v);
        HRESULT hr=property->GetValue(ec,range,&v);
        if(v.vt==VT_EMPTY){VariantClear(&v);return plain;}
        ComPtr<ITfInputScope> scope;
        if(SUCCEEDED(hr) && v.vt==VT_UNKNOWN && v.punkVal) v.punkVal->QueryInterface(IID_PPV_ARGS(&scope));
        VariantClear(&v);if(!scope)return false;
        InputScope* types=nullptr;UINT n=0;
        if(FAILED(scope->GetInputScopes(&types,&n)))return false;
        bool allow=n?true:plain;
        for(UINT i=0;i<n;++i) if(types[i]!=IS_DEFAULT && types[i]!=IS_TEXT && types[i]!=IS_CHAT && types[i]!=IS_CHAT_WITHOUT_EMOJI && types[i]!=IS_NATIVE_SCRIPT)allow=false;
        CoTaskMemFree(types);return allow;
    }
    std::optional<RECT> locate(TfEditCookie ec,ITfContext* c,ITfRange* range,HWND& parent){
        ComPtr<ITfContextView> view;
        if(FAILED(c->GetActiveView(&view)) || !view)return {};
        view->GetWnd(&parent);
        if(!parent)parent=GetFocus();
        if(!parent)return {};
        if(anchorParent!=parent){lastAnchor.reset();anchorParent=parent;}
        RECT rect{}; BOOL clipped=FALSE;ComPtr<ITfRange> end;
        if(SUCCEEDED(range->Clone(&end)) && SUCCEEDED(end->Collapse(ec,TF_ANCHOR_END)) &&
           SUCCEEDED(view->GetTextExt(ec,end.Get(),&rect,&clipped)) && !clipped && rect.bottom>rect.top)
            return lastAnchor=rect;
        if(lastAnchor)return lastAnchor;
        GUITHREADINFO info{sizeof(info)};
        if(GetGUIThreadInfo(GetCurrentThreadId(),&info) && info.hwndCaret &&
           GetAncestor(info.hwndCaret,GA_ROOT)==GetAncestor(parent,GA_ROOT) && info.rcCaret.bottom>info.rcCaret.top){
            rect=info.rcCaret;MapWindowPoints(info.hwndCaret,nullptr,reinterpret_cast<POINT*>(&rect),2);
            return lastAnchor=rect;
        }
        return {};
    }
    void present(TfEditCookie ec,ITfContext* c,ITfRange* range,bool retryMissing=false){
        if(!allowsOverlay(c,ec,range)){hideCompositionUI();return;}
        HWND parent=nullptr;auto rect=locate(ec,c,range,parent);
        if(!rect){
            line.hide();hideMenu();
            if(retryMissing){
                auto read=new KeyEdit(this,c,std::nullopt);HRESULT result;
                c->RequestEditSession(client,read,TF_ES_ASYNC|TF_ES_READ,&result);
                read->Release();
            }
            return;
        }
        RECT anchor=*rect;
        if(menuOnly(*input))line.hide();
        else anchor=line.show(module,parent,anchor,*input,lineSize());
        if(!input->selecting()){hideMenu();return;}
        dropHint();
        menu.show(module,parent,anchor,*input,learningStatus,this,[](void* object,WPARAM key){
            auto self=static_cast<Service*>(object);
            if(!self->composingIn)return;
            auto session=new KeyEdit(self,self->composingIn.Get(),key,self->compositionGeneration);HRESULT result;
            self->composingIn->RequestEditSession(self->client,session,TF_ES_ASYNCDONTCARE|TF_ES_READWRITE,&result);
            session->Release();
        });
    }
    // The key as the engine takes it, or 0 when it is not for the engine.
    WPARAM engineKey(ITfContext* c,WPARAM key,LPARAM flags) const {
        if(losingFocus || !input || !c || (composingIn && c!=composingIn.Get()))return 0;
        if(!chinese){
            if(otherModifier())return 0;
            if(!input->active()){
                // With no preedit, English keys normally pass through; intercept one printable key when armed.
                if(!fullWidth || input->selecting())return 0;
                const WPARAM ch=printable(key,flags);
                return ch?literalKey|ch:0;
            }
            if(c!=composingIn.Get())return 0;
            switch(key){
            case VK_BACK: case VK_RETURN: case VK_ESCAPE: case VK_UP: case VK_DOWN:
            case VK_LEFT: case VK_RIGHT: case VK_HOME: case VK_DELETE:
                return key;
            case VK_END:
                return caretEndKey;
            default:
                if(input->selecting())return 0;
                const WPARAM ch=printable(key,flags);
                return ch?letterKey|ch:0;
            }
        }
        if((GetKeyState(VK_MENU)|GetKeyState(VK_LWIN)|GetKeyState(VK_RWIN)) & 0x8000)return 0;
        if(GetKeyState(VK_CONTROL)&0x8000){
            // Ctrl alone with a digit keeps characters as a word; every other Ctrl shortcut belongs to the application.
            const WPARAM kept=controlKey|key;
            return !(GetKeyState(VK_SHIFT)&0x8000) && input->wants(kept)?kept:0;
        }
        const WPARAM typed=withShift(key);
        if(fullWidth && (typed&shiftKey) && key>='A' && key<='Z' && input->active() && input->wants(letterKey|key)){
            // Keep shifted letters raw until the final composition commits.
            const WPARAM ch=printable(key,flags);
            if(ch)return letterKey|ch;
        }
        if(input->wants(typed))return typed;
        if(fullWidth && !input->active() && !input->selecting()){
            const WPARAM ch=printable(key,flags);
            if(ch)return literalKey|ch;
        }
        return 0;
    }
    void endLater(){
        hideCompositionUI();
        if(!composition || !composingIn)return;
        losingFocus=true;
        auto c=composingIn; auto session=new KeyEdit(this,c.Get(),0,compositionGeneration);HRESULT hr=E_FAIL;
        c->RequestEditSession(client,session,TF_ES_ASYNCDONTCARE|TF_ES_READWRITE,&hr);session->Release();
    }
    void retireInput(){
        auto c=composingIn;
        KeyEdit* cleanup=nullptr;
        if(composition && c){
            cleanup=new KeyEdit(this,c.Get(),std::nullopt);
            cleanup->retire(composition.Get(),input?input->unfinished():Input::Unfinished{},client);
            retiringEdits.push_back(cleanup);
        }
        hideCompositionUI();detachLayout();++compositionGeneration;
        composition.Reset();composingIn.Reset();input.reset();losingFocus=false;shiftPending=false;
        if(cleanup){
            HRESULT result=E_FAIL;
            // Cleanup needs the old client's lock. Rejection never leaves old state in the new keyboard.
            HRESULT request=c->RequestEditSession(client,cleanup,TF_ES_ASYNCDONTCARE|TF_ES_READWRITE,&result);
            if(FAILED(request) || FAILED(result))noteOften(editFailures,L"停用時無法清理舊組字 "+hex(FAILED(request)?request:result));
            cleanup->Release();
        }
    }
public:
    void forgetRetired(KeyEdit* edit){
        retiringEdits.erase(std::remove(retiringEdits.begin(),retiringEdits.end(),edit),retiringEdits.end());
    }
    InputMode inputMode() const override {return {chinese,fullWidth,englishLocked,configuredSimplifiedOutput()};}
    // The taskbar indicator's choices; a Chinese list being picked from keeps its mode, like Shift.
    void chooseChinese(bool on) override {
        if(englishLocked || !input || input->selecting() || chinese==on)return;
        chinese=on;shiftPending=false;indicateMode();refreshStatusBar();briefHint();
    }
    void chooseFullWidth(bool on) override {
        if(englishLocked || !canChangeWidth() || fullWidth==on)return;
        switchWidth();
    }
    void chooseSimplified(bool on) override {
        if(englishLocked || !canChangeWidth())return;
        const DWORD value=on?1:0;
        if(RegSetKeyValueW(HKEY_CURRENT_USER,tingzi::engineKey,L"SimplifiedOutput",REG_DWORD,&value,sizeof(value))==ERROR_SUCCESS)
            statusBar.update();
    }
    void chooseStatusHint(StatusHint hint) override {
        saveStatusHint(hint);dropHint();
        if(hint==StatusHint::Bar && showsStatusBar())statusBar.show(module,this);else statusBar.hide();
    }
    STDMETHODIMP OnChange(REFGUID which) override {
        if(which!=conversionId || !conversion)return S_OK;
        VARIANT value;VariantInit(&value);
        if(FAILED(conversion->GetValue(&value)) || value.vt!=VT_I4){VariantClear(&value);return S_OK;}
        const bool wide=(value.lVal&TF_CONVERSIONMODE_FULLSHAPE)!=0;
        if(wide==fullWidth)return S_OK;
        // Only Shift+Space switches here. Programs that set the flag themselves when a field gets focus
        // (spreadsheets, for one) would otherwise change the choice for every program.
        const bool shapeKey=(GetAsyncKeyState(VK_SHIFT)&0x8000) && (GetAsyncKeyState(VK_SPACE)&0x8000);
        if(shapeKey && !englishLocked && canChangeWidth()){switchWidth();shapeSwitchedAt=GetTickCount64();}
        else publishConversion();
        return S_OK;
    }
    Service(){InterlockedIncrement(&liveObjects);}
    ~Service(){if(launchingFloat)CloseHandle(launchingFloat);hideCompositionUI();InterlockedDecrement(&liveObjects);}
    STDMETHODIMP QueryInterface(REFIID iid,void** out) override {
        if(!out)return E_POINTER;
        *out=nullptr;
        if(iid==IID_IUnknown || iid==IID_ITfTextInputProcessor || iid==IID_ITfTextInputProcessorEx)*out=static_cast<ITfTextInputProcessorEx*>(this);
        else if(iid==IID_ITfKeyEventSink)*out=static_cast<ITfKeyEventSink*>(this);
        else if(iid==IID_ITfCompositionSink)*out=static_cast<ITfCompositionSink*>(this);
        else if(iid==IID_ITfThreadMgrEventSink)*out=static_cast<ITfThreadMgrEventSink*>(this);
        else if(iid==IID_ITfThreadFocusSink)*out=static_cast<ITfThreadFocusSink*>(this);
        else if(iid==IID_ITfTextLayoutSink)*out=static_cast<ITfTextLayoutSink*>(this);
        else if(iid==__uuidof(ITfCompartmentEventSink))*out=static_cast<ITfCompartmentEventSink*>(this);
#ifndef TINGZI_STANDALONE
        else if(iid==__uuidof(ITfInputProcessorProfileActivationSink))*out=static_cast<ITfInputProcessorProfileActivationSink*>(this);
#endif
        else return E_NOINTERFACE;
        AddRef();return S_OK;
    }
    STDMETHODIMP_(ULONG) AddRef() override {return InterlockedIncrement(&refs);}
    STDMETHODIMP_(ULONG) Release() override {long n=InterlockedDecrement(&refs);if(!n)delete this;return n;}
    STDMETHODIMP Activate(ITfThreadMgr* mgr,TfClientId id) override {return ActivateEx(mgr,id,0);}
    STDMETHODIMP ActivateEx(ITfThreadMgr* mgr,TfClientId id,DWORD flags) override {
        if(!mgr)return E_INVALIDARG;
        if(thread)return E_UNEXPECTED;
        activationFlags=flags;
        auto& data=dictionary();
#ifdef TINGZI_STANDALONE
        // The standalone keyboard has no voice window to fall back to.
        if(data.byCode.empty())return HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND);
#else
        if(data.byCode.empty()){note(L"找不到注音詞庫，只開啟語音浮窗");profileReadyPending=true;startFloat();return S_OK;}
#endif
        ComPtr<ITfKeystrokeMgr> keys;
        HRESULT hr=mgr->QueryInterface(IID_PPV_ARGS(&keys));if(FAILED(hr))return hr;
        ComPtr<ITfSource> source;
        hr=mgr->QueryInterface(IID_PPV_ARGS(&source));if(FAILED(hr))return hr;
        // Publish the foreground key sink last. An incoming first key must see a valid
        // client, input state and focus observer, even if advice re-enters this object.
        try{input=std::make_unique<Input>(data);}catch(const std::bad_alloc&){return E_OUTOFMEMORY;}
        thread=mgr;client=id;
        hr=source->AdviseSink(IID_ITfThreadMgrEventSink,static_cast<ITfThreadMgrEventSink*>(this),&focusCookie);
        if(FAILED(hr)){
            note(L"無法接收焦點變化 "+hex(hr));
            focusCookie=TF_INVALID_COOKIE;thread.Reset();client=TF_CLIENTID_NULL;input.reset();
            return hr;
        }
        // A program coming back to the front keeps its focused field, so only this tells the status bar to return.
        if(FAILED(source->AdviseSink(IID_ITfThreadFocusSink,static_cast<ITfThreadFocusSink*>(this),&threadFocusCookie)))threadFocusCookie=TF_INVALID_COOKIE;
        fullWidth=false;addModeButton();watchConversion();
#ifndef TINGZI_STANDALONE
        profileDeactivated=false;
        if(!(flags&(TF_TMAE_SECUREMODE|TF_TMAE_COMLESS|TF_TMAE_CONSOLE))){
            if(FAILED(source->AdviseSink(__uuidof(ITfInputProcessorProfileActivationSink),static_cast<ITfInputProcessorProfileActivationSink*>(this),&profileCookie)))
                profileCookie=TF_INVALID_COOKIE;
            CoCreateInstance(CLSID_TF_InputProcessorProfiles,nullptr,CLSCTX_INPROC_SERVER,IID_PPV_ARGS(&profileMgr));
        }
#endif
        refreshUserWords(*input,Learning().learnedWords());
        hr=keys->AdviseKeyEventSink(id,this,TRUE);
        if(FAILED(hr)){
            note(L"無法接收按鍵 "+hex(hr));
            Deactivate();
            return hr;
        }
#ifndef TINGZI_STANDALONE
        // Some hosts report keyboard focus before returning from AdviseKeyEventSink.
        // Reuse that report, but still check current profile, owner and scope.
        if(!(flags&(TF_TMAE_SECUREMODE|TF_TMAE_COMLESS|TF_TMAE_CONSOLE)))trackPresence();
#endif
        Text mode;
        if(flags&TF_TMAE_SECUREMODE)mode+=L"，安全模式";
        if(flags&TF_TMAE_CONSOLE)mode+=L"，主控台";
        if(flags&TF_TMAE_COMLESS)mode+=L"，無 COM";
        // ActivateEx may arrive while the Windows picker owns focus. Carry the
        // cue to the first eligible foreground callback, not every focus change.
        profileReadyPending=true;
        startFloat();
        refreshStatusBar();
        noteOften(activations,L"啟用"+mode);
        return S_OK;
    }
    STDMETHODIMP Deactivate() override {
        profileReadyPending=false;
#ifndef TINGZI_STANDALONE
        keyFocus=false;profileDeactivated=true;clearPresence();
        ComPtr<ITfSource> profiles;
        if(thread && profileCookie!=TF_INVALID_COOKIE && SUCCEEDED(thread.As(&profiles)))profiles->UnadviseSink(profileCookie);
        profileCookie=TF_INVALID_COOKIE;profileMgr.Reset();
#endif
        retireInput();removeModeButton();unwatchConversion();statusBar.hide();dropHint(); ComPtr<ITfKeystrokeMgr> keys;
        ComPtr<ITfSource> source;
        if(thread)thread.As(&source);
        if(source && focusCookie!=TF_INVALID_COOKIE)source->UnadviseSink(focusCookie);
        if(source && threadFocusCookie!=TF_INVALID_COOKIE)source->UnadviseSink(threadFocusCookie);
        focusCookie=threadFocusCookie=TF_INVALID_COOKIE;
        if(thread && SUCCEEDED(thread.As(&keys)))keys->UnadviseKeyEventSink(client);
        thread.Reset();client=TF_CLIENTID_NULL;return S_OK;
    }
#ifndef TINGZI_STANDALONE
    STDMETHODIMP OnActivated(DWORD type,LANGID lang,REFCLSID cls,REFGUID category,REFGUID profile,HKL,DWORD flags) override {
        const bool ours=type==TF_PROFILETYPE_INPUTPROCESSOR && lang==languageId && cls==serviceId && profile==profileId;
        const bool selected=(flags&TF_IPSINK_FLAG_ACTIVE)!=0;
        if(ours){profileDeactivated=!selected;if(selected){trackPresence();refreshStatusBar();}else{clearWidth();clearPresence();statusBar.hide();dropHint();}}
        else if(selected && (type==TF_PROFILETYPE_KEYBOARDLAYOUT || category==GUID_TFCAT_TIP_KEYBOARD)){
            // Recheck the actual selection; another apartment's late notification
            // must not replace newer foreground evidence with a bare profile name.
            trackPresence();
        }
        return S_OK;
    }
#endif
    STDMETHODIMP OnSetFocus(BOOL foreground) override {
#ifndef TINGZI_STANDALONE
        keyFocus=foreground!=FALSE;
        if(keyFocus)trackPresence();else clearPresence();
#endif
        shiftPending=false;
        if(!foreground){clearWidth();statusBar.hide();dropHint();}
        if(!foreground || losingFocus)endLater();
        else {
            refreshEnglishAfter=0;refreshEnglishLock();startFloat();
            if(showsStatusBar())statusBar.show(module,this);
            indicateMode();
        }
        return S_OK;
    }
    STDMETHODIMP OnSetFocus(ITfDocumentMgr* doc,ITfDocumentMgr* previous) override {
        if(doc!=previous){clearWidth();dropHint();}
        if(doc && profileReadyPending)startFloat();
        if(doc)refreshStatusBar();
#ifndef TINGZI_STANDALONE
        if(doc)trackPresence(doc);else clearPresence();
#endif
        if(!composingIn)return S_OK;
        ComPtr<ITfContext> next;if(doc)doc->GetTop(&next);
        if(next.Get()!=composingIn.Get())endLater();
        return S_OK;
    }
    // Switching back to an open program: the status bar chosen in the meantime appears without reopening it.
    STDMETHODIMP OnSetThreadFocus() override {refreshStatusBar();return S_OK;}
    STDMETHODIMP OnKillThreadFocus() override {clearWidth();statusBar.hide();dropHint();return S_OK;}
    STDMETHODIMP OnInitDocumentMgr(ITfDocumentMgr*) override {return S_OK;}
    STDMETHODIMP OnUninitDocumentMgr(ITfDocumentMgr*) override {return S_OK;}
    STDMETHODIMP OnPushContext(ITfContext* c) override {
#ifndef TINGZI_STANDALONE
        trackPresence();
#endif
        if(composingIn && c!=composingIn.Get())endLater();return S_OK;
    }
    STDMETHODIMP OnPopContext(ITfContext* c) override {
#ifndef TINGZI_STANDALONE
        clearPresence();
#endif
        clearWidth();if(c==composingIn.Get())endLater();return S_OK;
    }
    STDMETHODIMP OnTestKeyDown(ITfContext* c,WPARAM k,LPARAM flags,BOOL* eat) override {
        if(!eat)return E_POINTER;
        refreshEnglishLock();
        if(englishLocked){*eat=FALSE;return S_OK;}
        if(!shift(k))shiftPending=false;
        if(k==VK_ESCAPE && !engineKey(c,k,flags))clearWidth();
        *eat=shift(k)?canSwitch():(widthSwitch(c,k) || engineKey(c,k,flags));return S_OK;
    }
    STDMETHODIMP OnKeyDown(ITfContext* c,WPARAM k,LPARAM flags,BOOL* eat) override {
        if(!eat)return E_POINTER;
        refreshEnglishLock();
        if(englishLocked){*eat=FALSE;return S_OK;}
        if(shift(k)){
            if(!(flags&(1L<<30)))shiftPending=canSwitch();
            *eat=canSwitch();return S_OK;
        }
        shiftPending=false;
        if(widthSwitch(c,k)){
            if(!(flags&(1L<<30)) && GetTickCount64()-shapeSwitchedAt>500)switchWidth(); // Not again while the key repeats.
            *eat=TRUE;return S_OK;
        }
        if(k==VK_ESCAPE)clearWidth();
        const WPARAM typed=engineKey(c,k,flags);
        *eat=FALSE;if(!typed)return S_OK;
        auto session=new KeyEdit(this,c,typed);HRESULT result=E_FAIL;
        HRESULT hr=c->RequestEditSession(client,session,TF_ES_SYNC|TF_ES_READWRITE,&result);
        session->Release();*eat=SUCCEEDED(hr)&&result==S_OK;
        // A key the input method wanted but could not take goes to the program as a plain letter.
        if(FAILED(hr))noteOften(keysRefused,L"程式沒有讓輸入法處理按鍵 "+hex(hr)+(input && input->active()?L"，正在組字":L"")+L"，這個鍵直接交給程式");
        else if(result!=S_OK && result!=S_FALSE)noteOften(editFailures,L"處理按鍵失敗 "+hex(result)+L"，這個鍵直接交給程式");
        return S_OK;
    }
    STDMETHODIMP OnTestKeyUp(ITfContext*,WPARAM k,LPARAM,BOOL* e) override {
        if(!e)return E_POINTER;
        refreshEnglishLock();
        if(englishLocked){*e=FALSE;return S_OK;}
        *e=shift(k)&&shiftPending&&canSwitch();return S_OK;
    }
    STDMETHODIMP OnKeyUp(ITfContext*,WPARAM k,LPARAM,BOOL* e) override {
        if(!e)return E_POINTER;
        refreshEnglishLock();
        if(englishLocked){*e=FALSE;return S_OK;}
        *e=shift(k)&&shiftPending&&canSwitch();
        if(*e){chinese=!chinese;indicateMode();refreshStatusBar();briefHint();}
        shiftPending=false;return S_OK;
    }
    STDMETHODIMP OnPreservedKey(ITfContext*,REFGUID,BOOL* e) override {*e=FALSE;return S_OK;}
    STDMETHODIMP OnCompositionTerminated(TfEditCookie ec,ITfComposition* which) override {
        // Windows ends the composition this way when the user switches keyboards, before Deactivate. The text
        // stays in the document, and this is the last moment it can be edited.
        if(!which || which!=composition.Get())return S_OK;
        const ComPtr<ITfComposition> ended=composition;
        const bool typing=input && input->active();
        const auto left=input?input->unfinished():Input::Unfinished{};
        if(typing)clearWidth();
        hideCompositionUI();detachLayout();composition.Reset();composingIn.Reset();++compositionGeneration;losingFocus=false;if(input)input->clear();
        if(typing)noteOften(endedByProgram,L"程式在組字途中結束了組字，只清掉沒拼完的注音");
        eraseUnfinished(ec,ended.Get(),left);
        return S_OK;
    }
    STDMETHODIMP OnLayoutChange(ITfContext* c,TfLayoutCode code,ITfContextView*) override {
        if(c!=composingIn.Get() || !composition || losingFocus)return S_OK;
        if(code==TF_LC_DESTROY){hideCompositionUI();return S_OK;}
        auto session=new KeyEdit(this,c,std::nullopt);HRESULT hr;
        c->RequestEditSession(client,session,TF_ES_ASYNCDONTCARE|TF_ES_READ,&hr);
        session->Release();return S_OK;
    }
    HRESULT refresh(ITfContext* c,TfEditCookie ec){
        ComPtr<ITfRange> range;
        if(c==composingIn.Get() && !losingFocus && composition && input && (input->active() || input->selecting()) &&
           SUCCEEDED(composition->GetRange(&range)))present(ec,c,range.Get());
        return S_OK;
    }
    // Up to `most` characters on one side of `range`.
    static Text beside(TfEditCookie ec,ITfRange* range,bool ahead,LONG most){
        ComPtr<ITfRange> part;
        if(FAILED(range->Clone(&part)) || FAILED(part->Collapse(ec,ahead?TF_ANCHOR_END:TF_ANCHOR_START)))return {};
        LONG moved=0;
        if(FAILED(ahead?part->ShiftEnd(ec,most,&moved,nullptr):part->ShiftStart(ec,-most,&moved,nullptr)))return {};
        std::vector<wchar_t> buffer(size_t(most)+1);ULONG got=0;
        if(FAILED(part->GetText(ec,0,buffer.data(),ULONG(most),&got)))return {};
        return Text(buffer.data(),std::min<ULONG>(got,ULONG(most)));
    }
    // When the committed word replaced part of a recent dictation, notes what it replaced for the
    // voice window to learn from. `range` holds the committed text as it appears in the document.
    void noteFix(TfEditCookie ec,ITfRange* range,const Text& shown,const NewWord& word){
        Learning store;
        if(!store.enabled())return;
        auto recent=store.recentDictations();
        if(recent.empty())return;
        size_t longest=0;for(const auto& said:recent)longest=std::max(longest,said.size());
        const LONG most=LONG(std::min<size_t>(longest+8,4096));
        const Text before=beside(ec,range,false,most),after=beside(ec,range,true,most);
        for(const auto& said:recent)
            if(auto part=replaced(said,before,shown,after)){store.saveFix({*part,word.text,word.reading});return;}
        // Some programs do not let an input method read their text; the voice window then compares with its dictations itself.
        if(before.empty() && after.empty())store.saveFix({L"",word.text,word.reading});
    }
    HRESULT edit(ITfContext* c,WPARAM key,TfEditCookie ec,std::optional<unsigned long long> expected={}){
        if(expected && *expected!=compositionGeneration){if(key)noteOften(staleEdits,L"點選的候選字晚到，那一段組字已經結束，略過");return S_FALSE;}
        if(key && losingFocus){noteOften(keysWhileEnding,L"還在結束上一段組字時收到按鍵，這個鍵直接交給程式");return S_FALSE;}
        if(!input || (composingIn && composingIn.Get()!=c))return S_FALSE;
        if(!key && !composition)return S_FALSE;
        // If a new activation writes the very same field before its old async cleanup,
        // settle that specific composition under this field's current write lock first.
        if(key && !retiringEdits.empty()){
            std::vector<ComPtr<KeyEdit>> pending;
            for(auto* edit:retiringEdits)if(edit->retiringIn(c))pending.emplace_back(edit);
            for(auto& edit:pending)edit->beforeFieldReuse(ec,client);
            if(!input || losingFocus || (composingIn && composingIn.Get()!=c))return S_FALSE;
        }
        Input next=*input;
        const bool wasMenuOnly=menuOnly(*input);
        const bool opensMenuOnly=!composition && !input->active() && !input->selecting() && key==VK_OEM_3;
        if(!composition && !key)return S_FALSE;
        ComPtr<ITfRange> range;
        HRESULT hr;
        if(!composition) {
            ComPtr<ITfInsertAtSelection> insert;
            hr=c->QueryInterface(IID_PPV_ARGS(&insert));if(FAILED(hr))return hr;
            hr=insert->InsertTextAtSelection(ec,TF_IAS_QUERYONLY,nullptr,0,&range);if(FAILED(hr)){noteOften(editFailures,L"讀不到游標位置 "+hex(hr));return hr;}
            ComPtr<ITfContextComposition> cc;
            hr=c->QueryInterface(IID_PPV_ARGS(&cc));if(FAILED(hr))return hr;
            if(opensMenuOnly && !allowsOverlay(c,ec,range.Get()))return S_FALSE;
            HWND parent=nullptr;const auto anchor=locate(ec,c,range.Get(),parent);
            if(opensMenuOnly && !anchor)return S_FALSE; // Do not consume a key for an invisible list.
            hr=cc->StartComposition(ec,range.Get(),this,&composition);
            if(FAILED(hr) || !composition){noteOften(editFailures,L"無法開始組字 "+hex(hr));hideCompositionUI();return FAILED(hr)?hr:E_FAIL;}
            composingIn=c;
            ++compositionGeneration;
            refreshStatusBar();
            losingFocus=false;
            ComPtr<ITfSource> source;
            if(SUCCEEDED(c->QueryInterface(IID_PPV_ARGS(&source))) &&
               FAILED(source->AdviseSink(IID_ITfTextLayoutSink,static_cast<ITfTextLayoutSink*>(this),&layoutCookie)))
                layoutCookie=TF_INVALID_COOKIE;
        } else {hr=composition->GetRange(&range);if(FAILED(hr))return hr;}
        // A click within the same client may move its caret without a focus notification.
        // Dismiss without a write, and give the key back, rather than insert at the old range.
        const bool staleMenu=key && wasMenuOnly && (!allowsOverlay(c,ec,range.Get()) || !atSelection(c,ec,range.Get()));
        if(staleMenu)key=0;
        bool allowed=learnable(c,ec,range.Get(),activationFlags);
        if(!allowed){next.setPreferences(nullptr);next.setFavorites(nullptr);next.setSentences(nullptr);next.setRecentSymbols(nullptr);learningStatus=1;}
        else if(!input->active() && !wasMenuOnly && !opensMenuOnly){
            Learning store;
            bool enabled=store.enabled();learningStatus=enabled?3:2;
            refreshUserWords(next,store.learnedWords());
            next.setPreferences(enabled?std::make_shared<const Preferences>(store.ranks()):nullptr);
            next.setFavorites(enabled?std::make_shared<const Favorites>(store.favorites()):nullptr);
            next.setSentences(enabled?std::make_shared<const std::vector<Sentence>>(store.sentences()):nullptr);
        }
        auto edits=next.corrections();
        auto fresh=next.newWords();
        Text commit;
        if(key)commit=next.press(key);else next.clear();
        const bool usedWidth=fullWidth && !next.active() && !next.selecting() && widenFirstEligible(commit);
        if(allowed && next.inSymbolTable() && !input->inSymbolTable()){
            Learning store;
            const bool enabled=store.enabled();
            learningStatus=enabled?3:2;
            next.setRecentSymbols(enabled?std::make_shared<const std::vector<Text>>(store.recentSymbols()):nullptr);
        }
        const auto symbol=key?next.pickedSymbol():std::nullopt;
        auto added=next.addedWord();
        auto said=next.committedSentence();
        auto typed=next.typedWord();
        // A word kept with Ctrl and a digit is saved at once; the sentence is still being typed.
        if(added && allowed)appendUserPhrase(added->reading,added->text);
        // Opening, navigating or dismissing an empty symbol list must not replace
        // the application's active selection with an empty string or move its caret.
        if(!key){
            // The composition still ends when this fails; otherwise it would hold up the next field.
            // `next` may have lost the user's learned choices above and read differently from the document.
            eraseUnfinished(ec,composition.Get(),input->unfinished());
        }else if(!((wasMenuOnly || menuOnly(next)) && !next.active() && commit.empty())){
            Text text=next.active()?next.preview():commit;
            hr=range->SetText(ec,0,text.c_str(),(LONG)text.size());if(FAILED(hr)){noteOften(editFailures,L"無法寫入組字區 "+hex(hr));return hr;}
            ComPtr<ITfRange> caret;
            if(SUCCEEDED(range->Clone(&caret))){
                // The application's own caret follows the one inside the sentence.
                LONG moved=0;
                if(next.active() && next.caretInside() && SUCCEEDED(caret->Collapse(ec,TF_ANCHOR_START)))caret->ShiftEnd(ec,LONG(next.caretOffset()),&moved,nullptr);
                if(SUCCEEDED(caret->Collapse(ec,TF_ANCHOR_END))){TF_SELECTION s{caret.Get(),{TF_AE_NONE,FALSE}};c->SetSelection(ec,1,&s);}
            }
        }
        input=std::make_unique<Input>(std::move(next));
        if(input->active() || input->selecting()){
            if(allowed && symbol)Learning().saveSymbol(*symbol);
            present(ec,c,range.Get(),true);return S_OK;
        }
        hideCompositionUI();auto done=composition;hr=done->EndComposition(ec);
        if(FAILED(hr))noteOften(editFailures,L"無法結束組字 "+hex(hr));
        if(SUCCEEDED(hr)){detachLayout();composition.Reset();composingIn.Reset();++compositionGeneration;losingFocus=false;if(usedWidth)clearWidth();if(allowed && !commit.empty()){
                if(!edits.empty() || !fresh.empty() || said || symbol){Learning store;store.save(edits);store.saveWords(fresh);if(said)store.saveSentence(*said);if(symbol)store.saveSymbol(*symbol);}
                if(typed)noteFix(ec,range.Get(),commit,*typed);
            }}
        return staleMenu && SUCCEEDED(hr) ? S_FALSE : hr;
    }
};
#ifndef TINGZI_STANDALONE
FloatRead::FloatRead(Service* service,ITfContext* c,std::uint64_t g,FloatOwner target):owner(service),context(c),generation(g),window(target){owner->AddRef();}
FloatRead::~FloatRead(){owner->Release();}
HRESULT FloatRead::DoEditSession(TfEditCookie ec){owner->confirmPresence(context.Get(),ec,generation,window);return S_OK;}
#endif
HintRead::HintRead(Service* s,ITfContext* c,std::uint64_t g):owner(s),context(c),generation(g){owner->AddRef();}
HintRead::~HintRead(){owner->Release();}
HRESULT HintRead::DoEditSession(TfEditCookie ec){owner->placeHint(context.Get(),ec,generation);return S_OK;}
KeyEdit::KeyEdit(Service* s,ITfContext* c,std::optional<WPARAM> k,std::optional<unsigned long long> g):context(c),owner(s),key(k),generation(g){owner->AddRef();}
KeyEdit::~KeyEdit(){if(retirement)owner->forgetRetired(this);owner->Release();}
HRESULT KeyEdit::finishRetired(TfEditCookie ec){
    owner->forgetRetired(this);
    auto old=std::move(retired);if(!old)return S_FALSE;
    // Do not move the application's caret or erase changed text. GetRange fails for a
    // composition the host has already terminated. An empty/menu-only range is untouched.
    eraseUnfinished(ec,old.Get(),retiredText);
    return old->EndComposition(ec);
}
HRESULT KeyEdit::DoEditSession(TfEditCookie ec){if(retirement)return finishRetired(ec);return key?owner->edit(context.Get(),*key,ec,generation):owner->refresh(context.Get(),ec);}
class Factory final:public IClassFactory {
    long refs=1;
public:
    Factory(){InterlockedIncrement(&liveObjects);}
    ~Factory(){InterlockedDecrement(&liveObjects);}
    STDMETHODIMP QueryInterface(REFIID iid,void** p) override {if(!p)return E_POINTER;*p=nullptr;if(iid!=IID_IUnknown&&iid!=IID_IClassFactory)return E_NOINTERFACE;*p=this;AddRef();return S_OK;}
    STDMETHODIMP_(ULONG) AddRef() override {return InterlockedIncrement(&refs);}
    STDMETHODIMP_(ULONG) Release() override {auto n=InterlockedDecrement(&refs);if(!n)delete this;return n;}
    STDMETHODIMP CreateInstance(IUnknown* outer,REFIID iid,void** out) override {if(outer)return CLASS_E_NOAGGREGATION;auto s=new Service;auto hr=s->QueryInterface(iid,out);s->Release();return hr;}
    STDMETHODIMP LockServer(BOOL lock) override {if(lock)InterlockedIncrement(&liveObjects);else InterlockedDecrement(&liveObjects);return S_OK;}
};
}
BOOL WINAPI DllMain(HINSTANCE instance,DWORD reason,LPVOID){if(reason==DLL_PROCESS_ATTACH) module=instance;return TRUE;}
extern "C" HRESULT WINAPI DllCanUnloadNow(){return liveObjects?S_FALSE:S_OK;}
extern "C" HRESULT WINAPI DllGetClassObject(REFCLSID cls,REFIID iid,void** out){if(cls!=serviceId)return CLASS_E_CLASSNOTAVAILABLE;auto f=new Factory;auto hr=f->QueryInterface(iid,out);f->Release();return hr;}
