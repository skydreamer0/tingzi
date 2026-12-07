#pragma once
#include "composition_line.h"
#include "mode_button.h"
#include <windowsx.h>

namespace tingzi {
// A small bar that floats over the desktop while the Zhuyin keyboard is typing, like the status bar of
// other Zhuyin input methods: 中／英 and 全／半, each switched with a click. Drag the dots on the left to
// move it; every program puts it in the same place. The right button opens the same menu as the taskbar.
class StatusBar {
    static constexpr wchar_t className[]=L"TingziStatusBar";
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
    int cellAt(int x) const {
        if(x<grip)return -1;
        const int i=(x-grip)/cell;
        return i<2?i:-1;
    }
    static LRESULT CALLBACK proc(HWND w,UINT m,WPARAM k,LPARAM a){
        if(m==WM_NCCREATE)SetWindowLongPtrW(w,GWLP_USERDATA,LONG_PTR(reinterpret_cast<CREATESTRUCTW*>(a)->lpCreateParams));
        auto self=reinterpret_cast<StatusBar*>(GetWindowLongPtrW(w,GWLP_USERDATA));
        if(!self)return DefWindowProcW(w,m,k,a);
        switch(m){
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
        const wchar_t* labels[2]={mode.chinese && !locked?L"中":L"英",mode.fullWidth && !locked?L"全":L"半"};
        const bool lit[2]={mode.chinese && !locked,mode.fullWidth && !locked};
        auto previous=SelectObject(dc,font);
        for(int i=0;i<2;++i){
            RECT r{grip+i*cell,0,grip+(i+1)*cell,height};
            RECT soft{r.left+2,r.top+3,r.right-2,r.bottom-3};
            if(lit[i])chip(dc,soft,colors.active,chipRadius);
            SetTextColor(dc,locked?colors.muted:lit[i]?colors.activeText:colors.text);
            DrawTextW(dc,labels[i],-1,&r,DT_CENTER|DT_VCENTER|DT_SINGLELINE|DT_NOPREFIX);
        }
        SelectObject(dc,previous);EndPaint(window,&ps);
    }
public:
    StatusBar()=default;
    StatusBar(const StatusBar&)=delete;
    StatusBar& operator=(const StatusBar&)=delete;
    ~StatusBar(){hide();}
    void hide(){
        if(window){DestroyWindow(window);window=nullptr;UnregisterClassW(className,module);}
        if(font){DeleteObject(font);font=nullptr;}
        dragging=false;
    }
    // Shows the bar, or hides it when it is switched off.
    void show(HMODULE instance,ModeOwner* service){
        if(!statusBarWanted()){hide();return;}
        owner=service;
        if(!window){
            module=instance;
            WNDCLASSW wc{};wc.lpfnWndProc=proc;wc.hInstance=module;wc.lpszClassName=className;
            if(!RegisterClassW(&wc) && GetLastError()!=ERROR_CLASS_ALREADY_EXISTS)return;
            window=CreateWindowExW(WS_EX_NOACTIVATE|WS_EX_TOOLWINDOW|WS_EX_TOPMOST,className,L"聽字 狀態列",WS_POPUP,
                                   0,0,0,0,nullptr,nullptr,module,this);
            if(!window){UnregisterClassW(className,module);return;}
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
        const RECT r=place(grip+2*cell+MulDiv(4,dpi,96));
        SetWindowPos(window,HWND_TOPMOST,r.left,r.top,r.right-r.left,r.bottom-r.top,SWP_NOACTIVATE|SWP_SHOWWINDOW);
        InvalidateRect(window,nullptr,FALSE);
    }
    void update(){if(window)InvalidateRect(window,nullptr,FALSE);}
};
}
