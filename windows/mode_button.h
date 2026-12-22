#pragma once
#include "profile.h"
#include "engine.h"
#include "input_mode.h"
#include <oleauto.h>
#include <olectl.h>

namespace tingzi {
// The input method that owns the taskbar indicator. Called on that input method's TSF thread.
struct ModeOwner {
    virtual InputMode inputMode() const=0;
    virtual void chooseChinese(bool chinese)=0;
    virtual void chooseFullWidth(bool fullWidth)=0;
    virtual void chooseStatusHint(StatusHint hint)=0;
    virtual void chooseSimplified(bool simplified)=0;
};
// How the Zhuyin keyboard shows 中／英 and 全／半 besides the taskbar: not at all, briefly after each
// switch, or as the status bar. One value, StatusBar, keeps the choice; versions before 0.11.1 read any
// value but 0 as "show the bar", so going back to one of them keeps working.
inline StatusHint statusHint(){
    DWORD value=0,bytes=sizeof(value);
    if(RegGetValueW(HKEY_CURRENT_USER,engineKey,L"StatusBar",RRF_RT_REG_DWORD,nullptr,&value,&bytes)==ERROR_SUCCESS)
        return value==0?StatusHint::Hidden:value==2?StatusHint::Brief:StatusHint::Bar;
    // 0.11.0 showed the bar without saving a choice; a bar the user has moved is one they use.
    DWORD x=0;bytes=sizeof(x);
    return RegGetValueW(HKEY_CURRENT_USER,engineKey,L"StatusBarX",RRF_RT_REG_DWORD,nullptr,&x,&bytes)==ERROR_SUCCESS?
        StatusHint::Bar:StatusHint::Brief;
}
inline bool statusBarWanted(){return statusHint()==StatusHint::Bar;}
inline void saveStatusHint(StatusHint hint){
    const DWORD value=DWORD(hint);
    RegSetKeyValueW(HKEY_CURRENT_USER,engineKey,L"StatusBar",REG_DWORD,&value,sizeof(value));
}
// The menu shared by the taskbar indicator and the status bar. `window` must belong to this thread.
inline void chooseFromModeMenu(ModeOwner* owner,HWND window,POINT at,UINT align){
    if(!owner || !window)return;
    const auto mode=owner->inputMode();
    HMENU menu=CreatePopupMenu();
    if(!menu)return;
    const UINT locked=mode.englishLocked?MF_GRAYED:0;
    AppendMenuW(menu,MF_STRING|locked|(mode.chinese?MF_CHECKED:0),1,L"中文");
    AppendMenuW(menu,MF_STRING|locked|(!mode.chinese?MF_CHECKED:0),2,L"英文");
    AppendMenuW(menu,MF_SEPARATOR,0,nullptr);
    AppendMenuW(menu,MF_STRING|locked|(!mode.fullWidth?MF_CHECKED:0),3,L"半形");
    AppendMenuW(menu,MF_STRING|locked|(mode.fullWidth?MF_CHECKED:0),4,L"全形");
    AppendMenuW(menu,MF_SEPARATOR,0,nullptr);
    // The same three choices as 狀態提示 on the settings window's 注音 page.
    HMENU hints=CreatePopupMenu();
    if(hints){
        AppendMenuW(hints,MF_STRING,5,L"隱藏");
        AppendMenuW(hints,MF_STRING,6,L"切換時提示");
        AppendMenuW(hints,MF_STRING,7,L"顯示狀態列");
        const auto now=statusHint();
        CheckMenuRadioItem(hints,5,7,now==StatusHint::Hidden?5:now==StatusHint::Brief?6:7,MF_BYCOMMAND);
        if(!AppendMenuW(menu,MF_POPUP,UINT_PTR(hints),L"狀態提示"))DestroyMenu(hints);
    }
    // The program keeps the keyboard focus: activating a window here would end the typing it belongs to.
    const UINT picked=UINT(TrackPopupMenuEx(menu,TPM_RETURNCMD|TPM_NONOTIFY|TPM_RIGHTBUTTON|align,at.x,at.y,window,nullptr));
    DestroyMenu(menu);
    switch(picked){
    case 1: case 2: owner->chooseChinese(picked==1);break;
    case 3: case 4: owner->chooseFullWidth(picked==4);break;
    case 5: owner->chooseStatusHint(StatusHint::Hidden);break;
    case 6: owner->chooseStatusHint(StatusHint::Brief);break;
    case 7: owner->chooseStatusHint(StatusHint::Bar);break;
    }
}
// GUID_LBI_INPUTMODE: Windows shows this language bar item as the input indicator on the taskbar.
inline constexpr GUID inputModeItem={0x2c77a81e,0x41cc,0x4178,{0xa3,0xa7,0x5f,0x8a,0x98,0x75,0x68,0xe6}};

// The 中／英 indicator on the taskbar. A click switches Chinese and English; the right button
// opens a menu that also switches full-width and half-width.
class ModeButton final:public ITfLangBarItemButton,public ITfSource {
    long refs=1;
    ModeOwner* owner;
    HMODULE module;
    ComPtr<ITfLangBarItemSink> sink;
    static constexpr DWORD sinkCookie=0x54e5;
    static bool lightTaskbar(){
        DWORD light=0,bytes=sizeof(light);
        return RegGetValueW(HKEY_CURRENT_USER,L"Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
                            L"SystemUsesLightTheme",RRF_RT_REG_DWORD,nullptr,&light,&bytes)==ERROR_SUCCESS && light;
    }
    // Draws the glyph in white on black, then uses the brightness as coverage so the edges stay smooth.
    static HICON drawIcon(const InputMode& mode){
        const int size=GetSystemMetrics(SM_CXSMICON)>0?GetSystemMetrics(SM_CXSMICON):16;
        BITMAPINFO info{};
        info.bmiHeader.biSize=sizeof(BITMAPINFOHEADER);info.bmiHeader.biWidth=size;info.bmiHeader.biHeight=-size;
        info.bmiHeader.biPlanes=1;info.bmiHeader.biBitCount=32;info.bmiHeader.biCompression=BI_RGB;
        HDC screen=GetDC(nullptr);
        if(!screen)return nullptr;
        void* bits=nullptr;
        HBITMAP color=CreateDIBSection(screen,&info,DIB_RGB_COLORS,&bits,nullptr,0);
        HDC dc=CreateCompatibleDC(screen);
        ReleaseDC(nullptr,screen);
        HBITMAP mask=CreateBitmap(size,size,1,1,nullptr);
        HICON icon=nullptr;
        if(color && dc && mask && bits){
            auto previous=SelectObject(dc,color);
            RECT all{0,0,size,size};
            FillRect(dc,&all,static_cast<HBRUSH>(GetStockObject(BLACK_BRUSH)));
            HFONT font=CreateFontW(-size*7/8,0,0,0,FW_NORMAL,FALSE,FALSE,FALSE,DEFAULT_CHARSET,OUT_DEFAULT_PRECIS,
                                   CLIP_DEFAULT_PRECIS,ANTIALIASED_QUALITY,DEFAULT_PITCH,L"Microsoft JhengHei UI");
            auto oldFont=font?SelectObject(dc,font):nullptr;
            SetBkMode(dc,TRANSPARENT);SetTextColor(dc,RGB(255,255,255));
            const auto glyph=inputModeGlyph(mode);
            if(mode.fullWidth && !mode.englishLocked){
                // Full-width: the glyph cut out of a solid rounded block, so it reads differently at a glance.
                auto oldBrush=SelectObject(dc,GetStockObject(WHITE_BRUSH));
                auto oldPen=SelectObject(dc,GetStockObject(NULL_PEN));
                RoundRect(dc,0,0,size+1,size+1,size/3,size/3);
                SelectObject(dc,oldPen);SelectObject(dc,oldBrush);
                SetTextColor(dc,RGB(0,0,0));
            }
            DrawTextW(dc,glyph.c_str(),int(glyph.size()),&all,DT_CENTER|DT_VCENTER|DT_SINGLELINE|DT_NOPREFIX);
            GdiFlush();
            if(oldFont)SelectObject(dc,oldFont);
            if(font)DeleteObject(font);
            SelectObject(dc,previous);
            const BYTE ink=lightTaskbar()?0:255;
            auto pixel=static_cast<DWORD*>(bits);
            for(int i=0;i<size*size;++i){
                const DWORD p=pixel[i];
                DWORD a=p&0xff;if(((p>>8)&0xff)>a)a=(p>>8)&0xff;if(((p>>16)&0xff)>a)a=(p>>16)&0xff;
                const DWORD c=ink*a/255;
                pixel[i]=(a<<24)|(c<<16)|(c<<8)|c;
            }
            // The mask must be all zeros so the alpha channel alone decides what shows.
            HDC maskDc=CreateCompatibleDC(nullptr);
            if(maskDc){
                auto oldMask=SelectObject(maskDc,mask);
                PatBlt(maskDc,0,0,size,size,BLACKNESS);
                SelectObject(maskDc,oldMask);DeleteDC(maskDc);
            }
            ICONINFO parts{TRUE,0,0,mask,color};
            icon=CreateIconIndirect(&parts);
        }
        if(dc)DeleteDC(dc);
        if(color)DeleteObject(color);
        if(mask)DeleteObject(mask);
        return icon;
    }
    void showMenu(POINT at){
        // A menu needs a window of this thread; a hidden one leaves the program's own windows alone.
        HWND window=CreateWindowExW(WS_EX_TOOLWINDOW|WS_EX_NOACTIVATE,L"STATIC",L"",WS_POPUP,at.x,at.y,0,0,nullptr,nullptr,module,nullptr);
        if(!window)return;
        chooseFromModeMenu(owner,window,at,TPM_BOTTOMALIGN|TPM_RIGHTALIGN);
        DestroyWindow(window);
    }
public:
    ModeButton(ModeOwner* service,HMODULE dll):owner(service),module(dll){}
    // The input method is going away; TSF may still hold this item for a moment.
    void detach(){owner=nullptr;sink.Reset();}
    void changed(){if(sink)sink->OnUpdate(TF_LBI_ICON|TF_LBI_TEXT|TF_LBI_TOOLTIP|TF_LBI_STATUS);}
    STDMETHODIMP QueryInterface(REFIID iid,void** out) override {
        if(!out)return E_POINTER;
        *out=nullptr;
        if(iid==IID_IUnknown || iid==__uuidof(ITfLangBarItem) || iid==__uuidof(ITfLangBarItemButton))*out=static_cast<ITfLangBarItemButton*>(this);
        else if(iid==__uuidof(ITfSource))*out=static_cast<ITfSource*>(this);
        else return E_NOINTERFACE;
        AddRef();return S_OK;
    }
    STDMETHODIMP_(ULONG) AddRef() override {return InterlockedIncrement(&refs);}
    STDMETHODIMP_(ULONG) Release() override {long n=InterlockedDecrement(&refs);if(!n)delete this;return n;}
    STDMETHODIMP GetInfo(TF_LANGBARITEMINFO* info) override {
        if(!info)return E_INVALIDARG;
        *info={};
        info->clsidService=serviceId;info->guidItem=inputModeItem;
        info->dwStyle=TF_LBI_STYLE_BTN_BUTTON|TF_LBI_STYLE_SHOWNINTRAY;info->ulSort=0;
        wcsncpy_s(info->szDescription,L"聽字中英與全形半形",_TRUNCATE);
        return S_OK;
    }
    STDMETHODIMP GetStatus(DWORD* status) override {if(!status)return E_INVALIDARG;*status=0;return S_OK;}
    STDMETHODIMP Show(BOOL) override {return E_NOTIMPL;}
    STDMETHODIMP GetTooltipString(BSTR* text) override {
        if(!text)return E_INVALIDARG;
        *text=SysAllocString(inputModeTooltip(owner?owner->inputMode():InputMode{}).c_str());
        return *text?S_OK:E_OUTOFMEMORY;
    }
    STDMETHODIMP OnClick(TfLBIClick click,POINT at,const RECT*) override {
        if(!owner)return S_OK;
        if(click==TF_LBI_CLK_RIGHT)showMenu(at);
        else if(click==TF_LBI_CLK_LEFT)owner->chooseChinese(!owner->inputMode().chinese);
        return S_OK;
    }
    STDMETHODIMP InitMenu(ITfMenu*) override {return S_OK;}
    STDMETHODIMP OnMenuSelect(UINT) override {return S_OK;}
    STDMETHODIMP GetIcon(HICON* icon) override {
        if(!icon)return E_INVALIDARG;
        *icon=drawIcon(owner?owner->inputMode():InputMode{});
        return *icon?S_OK:E_FAIL;
    }
    STDMETHODIMP GetText(BSTR* text) override {
        if(!text)return E_INVALIDARG;
        *text=SysAllocString(inputModeGlyph(owner?owner->inputMode():InputMode{}).c_str());
        return *text?S_OK:E_OUTOFMEMORY;
    }
    STDMETHODIMP AdviseSink(REFIID iid,IUnknown* unknown,DWORD* cookie) override {
        if(!unknown || !cookie)return E_INVALIDARG;
        if(iid!=__uuidof(ITfLangBarItemSink))return CONNECT_E_CANNOTCONNECT;
        if(sink)return CONNECT_E_ADVISELIMIT;
        if(FAILED(unknown->QueryInterface(IID_PPV_ARGS(&sink))))return E_NOINTERFACE;
        *cookie=sinkCookie;return S_OK;
    }
    STDMETHODIMP UnadviseSink(DWORD cookie) override {
        if(cookie!=sinkCookie || !sink)return CONNECT_E_NOCONNECTION;
        sink.Reset();return S_OK;
    }
};
}
