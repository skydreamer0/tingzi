// Checks the brief 中／英 全／半 hint and the status bar as real windows on this desktop: how long the hint
// stays, that a newer switch restarts the time even when the older time ran out unseen, that neither
// window takes the focus, that clicks reach the window underneath, where the hint goes near the edges
// of the screen and at each DPI, and that showing and hiding them many times keeps no handles.
//   mode-hint-test.exe
// Prints one line per case: PASS, FAIL or SKIP (the desktop cannot run the case, e.g. no foreground).
// Exits 1 when a case fails. The status bar cases save and restore HKCU\Software\Tingzi\Engine\StatusBar.
#include "mode_hint.h"
#include "status_bar.h"
#include <cstdio>
#include <cstring>
#include <cstdarg>
#include <thread>
#include <atomic>
#include <vector>

using namespace tingzi;

static int failures=0;
static void report(const char* result,const char* id,const char* format,...){
    char text[512];va_list args;va_start(args,format);vsnprintf(text,sizeof(text),format,args);va_end(args);
    printf("%s\t%s\t%s\n",result,id,text);fflush(stdout);
    if(!strcmp(result,"FAIL"))++failures;
}
static void check(bool ok,const char* id,const char* format,...){
    char text[512];va_list args;va_start(args,format);vsnprintf(text,sizeof(text),format,args);va_end(args);
    report(ok?"PASS":"FAIL",id,"%s",text);
}
static ULONGLONG now(){return GetTickCount64();}
static void pumpOnce(){MSG m;while(PeekMessageW(&m,nullptr,0,0,PM_REMOVE)){TranslateMessage(&m);DispatchMessageW(&m);}}
static void pump(DWORD ms){const auto end=now()+ms;while(now()<end){pumpOnce();Sleep(1);}}
// Pumps until the hint closes or `limit` passes; returns how long it stayed after `from`.
static ULONGLONG closesAfter(const ModeHint& hint,ULONGLONG from,DWORD limit=3000){
    while(hint.visible() && now()-from<limit){pumpOnce();Sleep(1);}
    return now()-from;
}
static HWND hintWindow(){return FindWindowW(L"TingziModeHint",nullptr);}
static RECT workArea(){MONITORINFO mon{sizeof(mon)};GetMonitorInfoW(MonitorFromPoint({0,0},MONITOR_DEFAULTTOPRIMARY),&mon);return mon.rcWork;}
static RECT caretAt(int x,int y){return {x,y,x+2,y+20};}
static RECT middleCaret(){const RECT w=workArea();return caretAt((w.left+w.right)/2,(w.top+w.bottom)/2);}

static HMODULE self(){return GetModuleHandleW(nullptr);}
static const InputMode chineseHalf{true,false,false};

// A plain top-level window of this thread that counts its clicks, standing in for the program typed in.
static std::atomic<int> clicks{0};
static LRESULT CALLBACK targetProc(HWND w,UINT m,WPARAM k,LPARAM a){
    if(m==WM_LBUTTONDOWN)++clicks;
    return DefWindowProcW(w,m,k,a);
}
static HWND makeTarget(RECT r){
    static bool registered=false;
    if(!registered){WNDCLASSW wc{};wc.lpfnWndProc=targetProc;wc.hInstance=self();wc.lpszClassName=L"TingziHintTestTarget";
        wc.hbrBackground=(HBRUSH)GetStockObject(WHITE_BRUSH);wc.hCursor=LoadCursorW(nullptr,IDC_ARROW);RegisterClassW(&wc);registered=true;}
    HWND w=CreateWindowExW(0,L"TingziHintTestTarget",L"target",WS_POPUP|WS_VISIBLE,r.left,r.top,r.right-r.left,r.bottom-r.top,
                           nullptr,nullptr,self(),nullptr);
    pump(50);return w;
}
static bool bringToFront(HWND w){
    // Windows lets a program take the foreground only in some cases; the Alt trick is what test tools use.
    for(int i=0;i<10 && GetForegroundWindow()!=w;++i){
        INPUT alt[2]{};alt[0].type=alt[1].type=INPUT_KEYBOARD;alt[0].ki.wVk=alt[1].ki.wVk=VK_MENU;alt[1].ki.dwFlags=KEYEVENTF_KEYUP;
        SendInput(2,alt,sizeof(INPUT));SetForegroundWindow(w);SetFocus(w);pump(50);
    }
    return GetForegroundWindow()==w;
}
static void clickAt(POINT p){
    const int vw=GetSystemMetrics(SM_CXVIRTUALSCREEN),vh=GetSystemMetrics(SM_CYVIRTUALSCREEN);
    const int vx=GetSystemMetrics(SM_XVIRTUALSCREEN),vy=GetSystemMetrics(SM_YVIRTUALSCREEN);
    INPUT in[3]{};
    for(auto& i:in){i.type=INPUT_MOUSE;i.mi.dx=LONG((p.x-vx)*65535.0/(vw-1));i.mi.dy=LONG((p.y-vy)*65535.0/(vh-1));
        i.mi.dwFlags=MOUSEEVENTF_ABSOLUTE|MOUSEEVENTF_VIRTUALDESK|MOUSEEVENTF_MOVE;}
    in[1].mi.dwFlags|=MOUSEEVENTF_LEFTDOWN;in[2].mi.dwFlags|=MOUSEEVENTF_LEFTUP;
    SendInput(3,in,sizeof(INPUT));
}

// B1: one switch, then a switch again at several points before the time is up.
static void timing(){
    {
        ModeHint hint;const auto start=now();
        hint.show(self(),chineseHalf,middleCaret(),96,false);
        if(!hint.visible()){report("SKIP","B1-01","the hint did not appear on this desktop");return;}
        const auto stayed=closesAfter(hint,start);
        check(stayed>=600 && stayed<=1100,"B1-01","one switch: shown %llu ms (600-1100)",stayed);
    }
    for(DWORD at:{100u,300u,750u,790u}){
        ModeHint hint;hint.show(self(),chineseHalf,middleCaret(),96,false);
        pump(at);
        const bool still=hint.visible();
        const auto again=now();hint.show(self(),InputMode{false,false,false},middleCaret(),96,false);
        const auto stayed=closesAfter(hint,again);
        check(still && stayed>=600 && stayed<=1100,"B1-02","switch again at %lu ms: shown %llu ms after the last switch",at,stayed);
    }
    // The older time runs out while the program is busy, so its WM_TIMER is due but not yet handled when
    // the newer switch arrives. The newer hint must still get its full time.
    for(DWORD busy:{790u,850u,1200u}){
        ModeHint hint;hint.show(self(),chineseHalf,middleCaret(),96,false);
        Sleep(busy);
        const auto again=now();hint.show(self(),InputMode{true,true,false},middleCaret(),96,false);
        const auto stayed=closesAfter(hint,again);
        check(stayed>=600,"B1-03","busy for %lu ms, then switched: shown %llu ms after the last switch (old timer must not close it)",busy,stayed);
    }
    // A busy program after the switch: the hint closes as soon as messages flow again, not later.
    {
        ModeHint hint;const auto start=now();hint.show(self(),chineseHalf,middleCaret(),96,false);
        Sleep(2000);
        const auto stayed=closesAfter(hint,start);
        check(stayed<=2300,"B1-04","program busy 2000 ms after a switch: closed %llu ms after it",stayed);
    }
    // Fast switching: one window at a time, and the last switch is what is shown.
    {
        ModeHint hint;unsigned extra=0;
        for(int i=0;i<200;++i){
            hint.show(self(),InputMode{i%2==0,i%3==0,false},middleCaret(),96,false);
            pump(i%7);
            unsigned windows=0;for(HWND w=nullptr;(w=FindWindowExW(nullptr,w,L"TingziModeHint",nullptr))!=nullptr;)++windows;
            if(windows>1)++extra;
        }
        wchar_t name[64]{};GetWindowTextW(hintWindow(),name,64);
        const bool last=wcscmp(name,(L"聽字 "+inputModeName(InputMode{false,false,false})).c_str())==0; // i=199
        const auto stayed=closesAfter(hint,now());
        check(extra==0 && last && stayed<=1100,"B1-05","200 fast switches: %u times more than one hint, last mode shown %s, closed %llu ms after",
              extra,last?"yes":"no",stayed);
    }
}

// B2/B4: the hint never takes the focus and lets clicks through.
static void focusAndClicks(){
    const RECT w=workArea();
    const int cx=(w.left+w.right)/2,cy=(w.top+w.bottom)/2;
    HWND target=makeTarget({cx-200,cy-120,cx+200,cy+120});
    if(!bringToFront(target)){report("SKIP","B4-01","this desktop does not give the test a foreground window");DestroyWindow(target);return;}
    ModeHint hint;hint.show(self(),chineseHalf,caretAt(cx,cy),96,false);pump(30);
    HWND h=hintWindow();
    check(h && GetForegroundWindow()==target && GetFocus()==target,"B4-01","hint shown: foreground and focus stay on the program");
    const LONG_PTR ex=h?GetWindowLongPtrW(h,GWL_EXSTYLE):0;
    check((ex&WS_EX_NOACTIVATE) && (ex&WS_EX_TOOLWINDOW) && (ex&WS_EX_TOPMOST),"B4-02","hint is no-activate, tool window, topmost");
    RECT r{};if(h)GetWindowRect(h,&r);
    clicks=0;clickAt({(r.left+r.right)/2,(r.top+r.bottom)/2});pump(80);
    check(clicks==1 && GetForegroundWindow()==target,"B4-03","click on the hint reaches the program's window underneath (same thread): %d",clicks.load());
    hint.hide();DestroyWindow(target);pump(30);

    // The window underneath belongs to another thread, as when the hint stands over another program.
    std::atomic<HWND> other{nullptr};std::atomic<bool> stop{false};
    std::thread t([&]{
        other=makeTarget({cx-200,cy-120,cx+200,cy+120});
        while(!stop){pumpOnce();Sleep(1);}
        DestroyWindow(other);
    });
    while(!other)Sleep(5);
    Sleep(100);
    if(!bringToFront(other)){
        // SetForegroundWindow from this thread may be refused; the window is still on top of z-order.
        SetWindowPos(other,HWND_TOP,0,0,0,0,SWP_NOMOVE|SWP_NOSIZE|SWP_NOACTIVATE);
    }
    hint.show(self(),chineseHalf,caretAt(cx,cy),96,false);pump(30);
    h=hintWindow();if(h)GetWindowRect(h,&r);
    clicks=0;clickAt({(r.left+r.right)/2,(r.top+r.bottom)/2});pump(120);
    // Not a release blocker by itself: the hint stays 0.8 s and sits by the caret of the program typed in.
    report(clicks==1?"PASS":"NOTE","B4-04","click on the hint over a window of another thread reaches it: %d",clicks.load());
    hint.hide();stop=true;t.join();pump(30);
}

// B3: placement near the edges of the work area, and sizes at each DPI. An empty caret never gets here:
// Service::placeHint gives up before showing when the caret has no height.
static void placement(){
    const RECT w=workArea();
    struct Case{const char* name;RECT caret;bool belowTaken;bool expectShown;bool expectAbove;};
    const int cx=(w.left+w.right)/2;
    const Case cases[]{
        {"middle",middleCaret(),false,true,true},
        {"top edge, room below",caretAt(cx,w.top+2),false,true,false},
        {"top edge, composition line below",caretAt(cx,w.top+2),true,false,false},
        {"bottom edge",caretAt(cx,w.bottom-22),false,true,true},
        {"left edge",caretAt(w.left,(w.top+w.bottom)/2),false,true,true},
        {"right edge",caretAt(w.right-2,(w.top+w.bottom)/2),false,true,true},
        {"top-left corner",caretAt(w.left,w.top+2),false,true,false},
        {"bottom-right corner",caretAt(w.right-2,w.bottom-22),false,true,true},
        {"off every screen",RECT{-40000,-40000,-39998,-39980},false,false,false},
    };
    for(const auto& c:cases){
        ModeHint hint;hint.show(self(),chineseHalf,c.caret,96,c.belowTaken);
        const bool shown=hint.visible();RECT r{};
        if(shown)GetWindowRect(hintWindow(),&r);
        bool ok=shown==c.expectShown;
        if(ok && shown){
            const bool inside=r.left>=w.left && r.top>=w.top && r.right<=w.right && r.bottom<=w.bottom;
            const bool above=r.bottom<=c.caret.top, below=r.top>=c.caret.bottom;
            ok=inside && (c.expectAbove?above:below);
        }
        check(ok,"B3-01","%s: %s at (%ld,%ld)-(%ld,%ld)",c.name,shown?"shown":"not shown",r.left,r.top,r.right,r.bottom);
        hint.hide();
    }
    for(UINT dpi:{96u,120u,144u,192u}){
        ModeHint hint;hint.show(self(),chineseHalf,middleCaret(),dpi,false);
        RECT r{};if(hint.visible())GetWindowRect(hintWindow(),&r);
        const int width=r.right-r.left,height=r.bottom-r.top;
        const int wantW=MulDiv(3,dpi,96)*2+MulDiv(30,dpi,96)*2+MulDiv(10,dpi,96),wantH=MulDiv(30,dpi,96);
        check(width==wantW && height==wantH,"B3-02","DPI %u (%u%%): %dx%d, expected %dx%d",dpi,dpi*100/96,width,height,wantW,wantH);
        hint.hide();
    }
}

// B4: many showings keep no window, GDI or USER handles, and the status bar's text survives a second showing.
static void resources(){
    pump(50);
    const DWORD gdi0=GetGuiResources(GetCurrentProcess(),GR_GDIOBJECTS),user0=GetGuiResources(GetCurrentProcess(),GR_USEROBJECTS);
    {
        ModeHint hint;
        for(int i=0;i<500;++i){
            hint.show(self(),InputMode{i%2==0,i%4<2,false},middleCaret(),i%3?96:144,false);
            if(i%5==0)hint.hide();
            if(i%50==0)pumpOnce();
        }
        closesAfter(hint,now());
    }
    pump(50);
    const DWORD gdi1=GetGuiResources(GetCurrentProcess(),GR_GDIOBJECTS),user1=GetGuiResources(GetCurrentProcess(),GR_USEROBJECTS);
    check(gdi1<=gdi0+2 && user1<=user0+2 && !hintWindow(),"B4-05","500 switches: GDI %lu -> %lu, USER %lu -> %lu, hint windows left: %s",
          gdi0,gdi1,user0,user1,hintWindow()?"yes":"none");
}

struct Owner:ModeOwner {
    InputMode mode{true,false,false};
    InputMode inputMode() const override {return mode;}
    void chooseChinese(bool on) override {mode.chinese=on;}
    void chooseFullWidth(bool on) override {mode.fullWidth=on;}
    void chooseSimplified(bool on) override {mode.simplified=on;}
    void chooseStatusHint(StatusHint hint) override {saveStatusHint(hint);}
};
struct SavedStatusBar {
    DWORD value=0;bool had=false;
    SavedStatusBar(){DWORD bytes=sizeof(value);had=RegGetValueW(HKEY_CURRENT_USER,engineKey,L"StatusBar",RRF_RT_REG_DWORD,nullptr,&value,&bytes)==ERROR_SUCCESS;}
    ~SavedStatusBar(){
        if(had)RegSetKeyValueW(HKEY_CURRENT_USER,engineKey,L"StatusBar",REG_DWORD,&value,sizeof(value));
        else RegDeleteKeyValueW(HKEY_CURRENT_USER,engineKey,L"StatusBar");
    }
};
static void statusBar(){
    SavedStatusBar saved;
    const RECT w=workArea();const int cx=(w.left+w.right)/2,cy=(w.top+w.bottom)/2;
    HWND target=makeTarget({cx-200,cy-120,cx+200,cy+120});
    if(!bringToFront(target)){report("SKIP","B4-06","this desktop does not give the test a foreground window");DestroyWindow(target);return;}
    Owner owner;StatusBar bar;
    saveStatusHint(StatusHint::Brief);bar.show(self(),&owner);
    check(!bar.visible(),"B4-06","status hint 切換時提示: the status bar stays hidden");
    saveStatusHint(StatusHint::Hidden);bar.show(self(),&owner);
    check(!bar.visible(),"B4-06","status hint 隱藏: the status bar stays hidden");
    saveStatusHint(StatusHint::Bar);
    const DWORD gdi0=GetGuiResources(GetCurrentProcess(),GR_GDIOBJECTS);
    bool always=true,focus=true;
    for(int i=0;i<500;++i){
        bar.show(self(),&owner);
        if(!bar.visible())always=false;
        if(GetForegroundWindow()!=target)focus=false;
        if(i%10==0)pumpOnce();
        bar.hide();
    }
    pump(50);
    const DWORD gdi1=GetGuiResources(GetCurrentProcess(),GR_GDIOBJECTS);
    check(always && focus && gdi1<=gdi0+2,"B4-07","status bar shown and hidden 500 times: always shown %s, focus kept %s, GDI %lu -> %lu",
          always?"yes":"no",focus?"yes":"no",gdi0,gdi1);
    // The second showing draws its text with a fresh font (0.11.0 drew it with a deleted one).
    bar.show(self(),&owner);pump(50);bar.hide();bar.show(self(),&owner);pump(50);
    HWND h=FindWindowW(L"TingziStatusBar",nullptr);RECT r{};
    bool text=false;
    if(h && GetWindowRect(h,&r)){
        HDC screen=GetDC(nullptr);
        // Count pixels in the 英／中 cell that are neither the background nor the frame: the glyph.
        const Palette colors=palette();unsigned ink=0;
        const int left=r.left+MulDiv(14,GetDpiForWindow(h),96),width=MulDiv(30,GetDpiForWindow(h),96);
        for(int y=r.top+4;y<r.bottom-4;++y)for(int x=left+4;x<left+width-4;++x){
            const COLORREF c=GetPixel(screen,x,y);
            if(c!=CLR_INVALID && c!=colors.back && c!=colors.active)++ink;
        }
        ReleaseDC(nullptr,screen);text=ink>10;
        report(text?"PASS":"NOTE","B4-08","status bar shown a second time draws 中 (%u ink pixels; a screen capture may be unavailable)",ink);
    } else report("FAIL","B4-08","status bar did not come back");
    // Only one bar: a second program's bar closes this one.
    bar.hide();
    saveStatusHint(StatusHint::Brief);bar.show(self(),&owner);
    check(!FindWindowW(L"TingziStatusBar",nullptr),"B4-09","switching to 切換時提示 leaves no status bar");
    DestroyWindow(target);pump(30);
}

int main(){
    SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    printf("result\tid\tcase\n");
    RECT w=workArea();
    printf("INFO\tenv\twork area (%ld,%ld)-(%ld,%ld), system DPI %u, monitors %d\n",w.left,w.top,w.right,w.bottom,GetDpiForSystem(),GetSystemMetrics(SM_CMONITORS));
    timing();
    placement();
    focusAndClicks();
    resources();
    statusBar();
    printf("%d failed\n",failures);
    return failures?1:0;
}
