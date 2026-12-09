#pragma once
#include "composition_line.h"
#include "mode_button.h"
#include <windowsx.h>

namespace tingzi {
// A small bar that floats over the desktop while the Zhuyin keyboard is typing, like the status bar of
// other Zhuyin input methods: 中／英 and 全／半, each switched with a click. Drag the dots on the left to
// move it; every program puts it in the same place. The right button opens the same menu as the taskbar.
//
// Every program that loads the input method has its own StatusBar, so the bars keep each other in check:
// a bar is shown only while its thread owns the foreground window, showing one tells every other bar to
// close, and a shown bar closes itself as soon as its thread is no longer in front. A bar left by an older
// version in a program that has not been restarted since the upgrade is hidden instead.
class StatusBar {
    static constexpr wchar_t className[]=L"TingziStatusBar";
    static constexpr UINT_PTR watchTimer=1;
    static UINT closeMessage(){static const UINT message=RegisterWindowMessageW(L"TingziStatusBarClose");return message;}
    // Marks the bars that understand closeMessage. Programs opened before an upgrade keep the 0.11.0 bar,
    // which has the same class but neither the message nor the foreground check, so it is hidden directly.
    static constexpr wchar_t listensMark[]=L"TingziStatusBarListens";
    HWND window=nullptr;
    HMODULE module=nullptr;
    ModeOwner* owner=nullptr;
    HFONT font=nullptr;
    UINT fontDpi=0;
    bool rounded=false, dragging=false;
    POINT grab{};
    int grip=12, cell=30, height=30;
    static bool storedPlace(POINT& at){
        DWORD x=0,y=0,bytes=sizeof(x);
        if(RegGetValueW(HKEY_CURRENT_USER,engineKey,L"StatusBarX",RRF_RT_REG_DWORD,nullptr,&x,&bytes)!=ERROR_SUCCESS)return false;
        bytes=sizeof(y);
        if(RegGetValueW(HKEY_CURRENT_USER,engineKey,L"StatusBarY",RRF_RT_REG_DWORD,nullptr,&y,&bytes)!=ERROR_SUCCESS)return false;
        at={LONG(int(x)),LONG(int(y))};return true;
    }
    void remember() const {
        RECT r{};
        if(!window || !GetWindowRect(window,&r))return;
        const DWORD x=DWORD(r.left),y=DWORD(r.top);
        RegSetKeyValueW(HKEY_CURRENT_USER,engineKey,L"StatusBarX",REG_DWORD,&x,sizeof(x));
        RegSetKeyValueW(HKEY_CURRENT_USER,engineKey,L"StatusBarY",REG_DWORD,&y,sizeof(y));
    }
    // The saved place, kept inside the screen it is on; the first time, the lower right of the main screen.
    RECT place(int width) const {
        POINT at{};
        const bool stored=storedPlace(at);
        MONITORINFO mon{sizeof(mon)};
        GetMonitorInfoW(stored?MonitorFromPoint(at,MONITOR_DEFAULTTONEAREST):MonitorFromPoint({0,0},MONITOR_DEFAULTTOPRIMARY),&mon);
        const RECT work=mon.rcWork;
        if(!stored)at={work.right-width-cell*3,work.bottom-height-cell/2};
        const LONG x=std::clamp<LONG>(at.x,work.left,(std::max)(work.left,work.right-width));
        const LONG y=std::clamp<LONG>(at.y,work.top,(std::max)(work.top,work.bottom-height));
        return {x,y,x+width,y+height};
    }
    // The 中／英 button, then the wider 全形／半形 button.
    int wide() const {return cell*17/10;}
    int cellAt(int x) const {
        if(x<grip)return -1;
        if(x<grip+cell)return 0;
        return x<grip+cell+wide()?1:-1;
    }
    static LRESULT CALLBACK proc(HWND w,UINT m,WPARAM k,LPARAM a){
        if(m==WM_NCCREATE)SetWindowLongPtrW(w,GWLP_USERDATA,LONG_PTR(reinterpret_cast<CREATESTRUCTW*>(a)->lpCreateParams));
        auto self=reinterpret_cast<StatusBar*>(GetWindowLongPtrW(w,GWLP_USERDATA));
        if(!self)return DefWindowProcW(w,m,k,a);
        // Re-checked on arrival: a close sent just before this thread came to the front must not take its bar away.
        if(m==closeMessage() && m){if(!inFront(GetCurrentThreadId()))self->hide();return 0;}
        switch(m){
        case WM_DESTROY:
            RemovePropW(w,listensMark);
            break;
        case WM_TIMER:
            if(k==watchTimer && !self->dragging && !inFront(GetCurrentThreadId()))self->hide();
            return 0;
        case WM_MOUSEACTIVATE: return MA_NOACTIVATE;
        case WM_ERASEBKGND: return 1;
        case WM_PAINT: self->paint();return 0;
        case WM_SETCURSOR:
            if(LOWORD(a)==HTCLIENT){
                POINT p{};GetCursorPos(&p);ScreenToClient(w,&p);
                SetCursor(LoadCursorW(nullptr,p.x<self->grip?IDC_SIZEALL:IDC_HAND));return TRUE;
            }
            break;
        case WM_LBUTTONDOWN:
            if(GET_X_LPARAM(a)<self->grip){
                // Moved by hand rather than by the system, which would take the focus from the program.
                self->dragging=true;self->grab={GET_X_LPARAM(a),GET_Y_LPARAM(a)};SetCapture(w);
            }
            return 0;
        case WM_MOUSEMOVE:
            if(self->dragging){
                POINT p{};GetCursorPos(&p);
                SetWindowPos(w,HWND_TOPMOST,p.x-self->grab.x,p.y-self->grab.y,0,0,SWP_NOSIZE|SWP_NOACTIVATE);
            }
            return 0;
        case WM_LBUTTONUP:
            if(self->dragging){self->dragging=false;ReleaseCapture();self->remember();return 0;}
            self->click(self->cellAt(GET_X_LPARAM(a)));
            return 0;
        case WM_CAPTURECHANGED:
            if(self->dragging){self->dragging=false;self->remember();}
            return 0;
        case WM_RBUTTONUP:{
            POINT p{GET_X_LPARAM(a),GET_Y_LPARAM(a)};ClientToScreen(w,&p);
            chooseFromModeMenu(self->owner,w,p,TPM_BOTTOMALIGN|TPM_LEFTALIGN);
            return 0;
        }
        }
        return DefWindowProcW(w,m,k,a);
    }
    void click(int which){
        if(!owner || which<0)return;
        const auto mode=owner->inputMode();
        if(which==0)owner->chooseChinese(!mode.chinese);
        else owner->chooseFullWidth(!mode.fullWidth);
    }
    void paint(){
        PAINTSTRUCT ps;HDC dc=BeginPaint(window,&ps);
        RECT bounds;GetClientRect(window,&bounds);
        const Palette colors=palette();
        fill(dc,bounds,colors.back);
        if(!rounded){SetDCBrushColor(dc,colors.frame);FrameRect(dc,&bounds,(HBRUSH)GetStockObject(DC_BRUSH));}
        SetBkMode(dc,TRANSPARENT);
        // Two columns of dots to hold when moving the bar.
        const int dot=(std::max)(2,grip/6);
        for(int row=0;row<3;++row)for(int col=0;col<2;++col){
            const int x=grip/2-dot*2+col*dot*2,y=height/2-dot*3+row*dot*2+dot/2;
            RECT r{x,y,x+dot,y+dot};fill(dc,r,colors.muted);
        }
        const auto mode=owner?owner->inputMode():InputMode{};
        const bool locked=mode.englishLocked;
        const bool chinese=mode.chinese && !locked, full=mode.fullWidth && !locked;
        auto previous=SelectObject(dc,font);
        RECT first{grip,0,grip+cell,height};
        RECT soft{first.left+2,first.top+3,first.right-2,first.bottom-3};
        if(chinese)chip(dc,soft,colors.active,chipRadius);
        SetTextColor(dc,locked?colors.muted:chinese?colors.activeText:colors.text);
        DrawTextW(dc,chinese?L"中":L"英",-1,&first,DT_CENTER|DT_VCENTER|DT_SINGLELINE|DT_NOPREFIX);
        // Full-width is the state that is easy to forget, so it is a solid block in reversed colours.
        RECT second{grip+cell,0,grip+cell+wide(),height};
        RECT block{second.left+2,second.top+3,second.right-2,second.bottom-3};
        if(full)chip(dc,block,colors.activeText,chipRadius);
        SetTextColor(dc,locked?colors.muted:full?colors.back:colors.muted);
        DrawTextW(dc,full?L"全形":L"半形",-1,&second,DT_CENTER|DT_VCENTER|DT_SINGLELINE|DT_NOPREFIX);
        SelectObject(dc,previous);EndPaint(window,&ps);
    }
public:
    // The foreground window belongs to `thread`: the user is typing in it.
    static bool inFront(DWORD thread){
        DWORD process=0;
        const HWND front=GetForegroundWindow();
        return front && GetWindowThreadProcessId(front,&process)==thread;
    }
    StatusBar()=default;
    StatusBar(const StatusBar&)=delete;
    StatusBar& operator=(const StatusBar&)=delete;
    ~StatusBar(){hide();}
    void hide(){
        if(window){DestroyWindow(window);window=nullptr;UnregisterClassW(className,module);}
        // The font goes with the window, so the next showing must make it again even at the same DPI.
        if(font){DeleteObject(font);font=nullptr;}
        fontDpi=0;dragging=false;
    }
    // Shows the bar, or hides it when the status hint is not set to the bar.
    void show(HMODULE instance,ModeOwner* service){
        if(!statusBarWanted() || !inFront(GetCurrentThreadId())){hide();return;}
        owner=service;
        if(!window){
            module=instance;
            WNDCLASSW wc{};wc.lpfnWndProc=proc;wc.hInstance=module;wc.lpszClassName=className;
            if(!RegisterClassW(&wc) && GetLastError()!=ERROR_CLASS_ALREADY_EXISTS)return;
            window=CreateWindowExW(WS_EX_NOACTIVATE|WS_EX_TOOLWINDOW|WS_EX_TOPMOST,className,L"聽字 狀態列",WS_POPUP,
                                   0,0,0,0,nullptr,nullptr,module,this);
            if(!window){UnregisterClassW(className,module);return;}
            SetPropW(window,listensMark,HANDLE(1));
        }
        rounded=roundWindow(window,palette().frame);
        UINT dpi=GetDpiForWindow(window);if(!dpi)dpi=96;
        grip=MulDiv(14,dpi,96);cell=MulDiv(30,dpi,96);height=MulDiv(30,dpi,96);
        if(dpi!=fontDpi){
            if(font)DeleteObject(font);
            font=CreateFontW(-MulDiv(15,dpi,96),0,0,0,FW_NORMAL,FALSE,FALSE,FALSE,DEFAULT_CHARSET,OUT_DEFAULT_PRECIS,
                             CLIP_DEFAULT_PRECIS,CLEARTYPE_QUALITY,DEFAULT_PITCH,L"Microsoft JhengHei UI");
            fontDpi=dpi;
        }
        const RECT r=place(grip+cell+wide()+MulDiv(4,dpi,96));
        // Bars left by other programs close, so there is never more than one on the screen.
        for(HWND other=nullptr;(other=FindWindowExW(nullptr,other,className,nullptr))!=nullptr;)
            if(other!=window){
                if(GetPropW(other,listensMark))PostMessageW(other,closeMessage(),0,0);
                else ShowWindowAsync(other,SW_HIDE);
            }
        SetWindowPos(window,HWND_TOPMOST,r.left,r.top,r.right-r.left,r.bottom-r.top,SWP_NOACTIVATE|SWP_SHOWWINDOW);
        SetTimer(window,watchTimer,300,nullptr);
        InvalidateRect(window,nullptr,FALSE);
    }
    void update(){if(window)InvalidateRect(window,nullptr,FALSE);}
    bool visible() const {return window && IsWindowVisible(window);}
};
}
