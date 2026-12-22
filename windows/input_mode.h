#pragma once
#include <string>

namespace tingzi {
// What the taskbar's input indicator shows for the Zhuyin keyboard.
struct InputMode {
    bool chinese=true;
    bool fullWidth=false;
    // The program is on the list that always types English, so neither switch applies there.
    bool englishLocked=false;
    bool simplified=false;
};
// What shows the mode besides the taskbar indicator. The numbers are the ones saved in the registry.
enum class StatusHint:unsigned long {Hidden=0,Bar=1,Brief=2};
inline std::wstring inputModeGlyph(const InputMode& mode){return mode.chinese && !mode.englishLocked?L"中":L"英";}
inline std::wstring inputModeName(const InputMode& mode){
    if(mode.englishLocked)return L"英文（這個程式鎖定英文）";
    return std::wstring(mode.chinese?L"中文":L"英文")+(mode.fullWidth?L"・全形":L"・半形");
}
inline std::wstring inputModeTooltip(const InputMode& mode){
    if(mode.englishLocked)return L"聽字："+inputModeName(mode);
    return L"聽字："+inputModeName(mode)+L"\n按一下切換中英，按右鍵切換全形／半形或選擇狀態提示\nShift 切換中英，Shift＋空白鍵切換全形／半形";
}
// Turns a printable ASCII character into its full-width form; the space becomes the ideographic space.
inline wchar_t fullWidthOf(wchar_t c){
    if(c==L' ')return 0x3000;
    return c>0x20 && c<0x7f?wchar_t(c+0xfee0):c;
}
// Only the first eligible character in a committed string is affected. Preedit is never passed here.
inline bool widenFirstEligible(std::wstring& text){
    for(auto& c:text){
        if(c>=L' ' && c<=L'~'){c=fullWidthOf(c);return true;}
    }
    return false;
}
}
