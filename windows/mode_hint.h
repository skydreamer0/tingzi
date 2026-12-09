#pragma once
#include "composition_line.h"
#include "input_mode.h"

namespace tingzi {
// The brief hint that confirms a switch of 中／英 or 全／半 next to the caret, when the status hint is
// set to 切換時提示. It shows for 0.8 seconds after a switch that took effect and then closes itself.
// Another switch inside that time updates the same hint and starts the time again; nothing checks on
// it in the meantime. It never takes the focus or the mouse, and it is not shown when there is no
// caret position to put it by.
class ModeHint {
    static constexpr wchar_t className[]=L"TingziModeHint";
    static constexpr UINT_PTR closeTimer=1;
    static constexpr UINT shownFor=800;
    HWND window=nullptr;
    HMODULE module=nullptr;
    HFONT font=nullptr;
    UINT fontDpi=0;
    InputMode mode{};
    bool rounded=false;
    int pad=3,cell=30,dot=10,height=30;
    static LRESULT CALLBACK proc(HWND w,UINT m,WPARAM k,LPARAM a){
        if(m==WM_NCCREATE)SetWindowLongPtrW(w,GWLP_USERDATA,LONG_PTR(reinterpret_cast<CREATESTRUCTW*>(a)->lpCreateParams));
        auto self=reinterpret_cast<ModeHint*>(GetWindowLongPtrW(w,GWLP_USERDATA));
        if(!self)return DefWindowProcW(w,m,k,a);
        switch(m){
        case WM_TIMER: if(k==closeTimer)self->hide();return 0;
        case WM_MOUSEACTIVATE: return MA_NOACTIVATE;
        // Clicks fall through to the program underneath.
        case WM_NCHITTEST: return HTTRANSPARENT;
        case WM_ERASEBKGND: return 1;
        case WM_PAINT: self->paint();return 0;
        }
        return DefWindowProcW(w,m,k,a);
    }
    void paint(){
        PAINTSTRUCT ps;HDC dc=BeginPaint(window,&ps);
        RECT bounds;GetClientRect(window,&bounds);
        const Palette colors=palette();
        fill(dc,bounds,colors.back);
        if(!rounded){SetDCBrushColor(dc,colors.frame);FrameRect(dc,&bounds,(HBRUSH)GetStockObject(DC_BRUSH));}
        SetBkMode(dc,TRANSPARENT);
        const bool chinese=mode.chinese && !mode.englishLocked, full=mode.fullWidth && !mode.englishLocked;
        auto previous=SelectObject(dc,font);
        // The same look as the status bar: 中 on a soft block, 全 as a solid block in reversed colours.
        RECT first{pad,0,pad+cell,height};
        RECT soft{first.left+2,first.top+3,first.right-2,first.bottom-3};
        if(chinese)chip(dc,soft,colors.active,chipRadius);
        SetTextColor(dc,chinese?colors.activeText:colors.text);
        DrawTextW(dc,chinese?L"中":L"英",-1,&first,DT_CENTER|DT_VCENTER|DT_SINGLELINE|DT_NOPREFIX);
        RECT middle{first.right,0,first.right+dot,height};
        SetTextColor(dc,colors.muted);
        DrawTextW(dc,L"·",-1,&middle,DT_CENTER|DT_VCENTER|DT_SINGLELINE|DT_NOPREFIX);
        RECT second{middle.right,0,middle.right+cell,height};
        RECT block{second.left+2,second.top+3,second.right-2,second.bottom-3};
        if(full)chip(dc,block,colors.activeText,chipRadius);
        SetTextColor(dc,full?colors.back:colors.muted);
        DrawTextW(dc,full?L"全":L"半",-1,&second,DT_CENTER|DT_VCENTER|DT_SINGLELINE|DT_NOPREFIX);
        SelectObject(dc,previous);EndPaint(window,&ps);
    }
public:
    ModeHint()=default;
    ModeHint(const ModeHint&)=delete;
    ModeHint& operator=(const ModeHint&)=delete;
    ~ModeHint(){hide();}
    void hide(){
        if(window){DestroyWindow(window);window=nullptr;UnregisterClassW(className,module);}
        if(font){DeleteObject(font);font=nullptr;}
        fontDpi=0;
    }
    bool visible() const {return window && IsWindowVisible(window);}
    // Shows `now` above `caret` (screen coordinates), or below it when there is no room above. With
    // `belowTaken`, the composition line is under the caret, so there is no second place to try.
    // The hint stays on the caret's screen; when it does not fit there, nothing is shown.
    void show(HMODULE instance,const InputMode& now,RECT caret,UINT dpi,bool belowTaken){
        MONITORINFO mon{sizeof(mon)};
        const HMONITOR screen=MonitorFromRect(&caret,MONITOR_DEFAULTTONULL);
        if(!screen || !GetMonitorInfoW(screen,&mon)){hide();return;}
        const RECT work=mon.rcWork;
        if(!dpi)dpi=96;
        pad=MulDiv(3,dpi,96);cell=MulDiv(30,dpi,96);dot=MulDiv(10,dpi,96);height=MulDiv(30,dpi,96);
        const int gap=MulDiv(6,dpi,96),width=pad*2+cell*2+dot;
        if(caret.bottom<=work.top || caret.top>=work.bottom || work.right-work.left<width){hide();return;}
        int y=caret.top-gap-height;
        if(y<work.top){
            y=caret.bottom+gap;
            if(belowTaken || y+height>work.bottom){hide();return;}
        }
        const int x=std::clamp<int>(caret.left-width/2,work.left,work.right-width);
        if(!window){
            module=instance;
            WNDCLASSW wc{};wc.lpfnWndProc=proc;wc.hInstance=module;wc.lpszClassName=className;
            if(!RegisterClassW(&wc) && GetLastError()!=ERROR_CLASS_ALREADY_EXISTS)return;
            window=CreateWindowExW(WS_EX_NOACTIVATE|WS_EX_TOOLWINDOW|WS_EX_TOPMOST,className,L"",WS_POPUP,
                                   0,0,0,0,nullptr,nullptr,module,this);
            if(!window){UnregisterClassW(className,module);return;}
        }
        mode=now;
        rounded=roundWindow(window,palette().frame);
        if(dpi!=fontDpi){
            if(font)DeleteObject(font);
            font=CreateFontW(-MulDiv(15,dpi,96),0,0,0,FW_NORMAL,FALSE,FALSE,FALSE,DEFAULT_CHARSET,OUT_DEFAULT_PRECIS,
                             CLIP_DEFAULT_PRECIS,CLEARTYPE_QUALITY,DEFAULT_PITCH,L"Microsoft JhengHei UI");
            fontDpi=dpi;
        }
        // Screen readers read the full words once, when the hint appears or changes.
        SetWindowTextW(window,(L"聽字 "+inputModeName(now)).c_str());
        SetWindowPos(window,HWND_TOPMOST,x,y,width,height,SWP_NOACTIVATE|SWP_SHOWWINDOW);
        SetTimer(window,closeTimer,shownFor,nullptr);
        InvalidateRect(window,nullptr,FALSE);
    }
};
}
