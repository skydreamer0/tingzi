#pragma once
#include <cstddef>
#include <string_view>

namespace tingzi {
// TSF reads the same bounded REG_MULTI_SZ on x86 and x64. Reject a malformed list in full.
inline constexpr std::size_t englishLockMaxNames=32, englishLockNameMax=96;
inline constexpr std::size_t englishLockBuffer=englishLockMaxNames*(englishLockNameMax+1)+1;
inline wchar_t foldEnglishLock(wchar_t c){return c>=L'A' && c<=L'Z'?c+(L'a'-L'A'):c;}
inline bool englishLockAlphaNum(wchar_t c){
    c=foldEnglishLock(c);
    return (c>=L'a' && c<=L'z') || (c>=L'0' && c<=L'9');
}
inline bool englishLockEqual(std::wstring_view first,std::wstring_view second){
    if(first.size()!=second.size())return false;
    for(std::size_t i=0;i<first.size();++i)if(foldEnglishLock(first[i])!=foldEnglishLock(second[i]))return false;
    return true;
}
inline bool validEnglishLockName(std::wstring_view name){
    if(name.size()<5 || name.size()>englishLockNameMax || !englishLockAlphaNum(name.front()) ||
        !englishLockEqual(name.substr(name.size()-4),L".exe"))return false;
    for(wchar_t c:name)if(!englishLockAlphaNum(c) && c!=L'.' && c!=L'_' && c!=L'-' && c!=L' ')return false;
    return true;
}
inline bool englishLockListed(std::wstring_view exe,const wchar_t* names,std::size_t size){
    if(!validEnglishLockName(exe) || !names || size<2 || size>englishLockBuffer || names[size-1] || names[size-2])return false;
    bool matched=false;
    std::size_t i=0, count=0;
    while(i<size-1 && names[i]){
        const auto start=i;
        while(i<size && names[i])++i;
        const std::wstring_view item(names+start,i-start);
        if(++count>englishLockMaxNames || !validEnglishLockName(item))return false;
        matched=matched || englishLockEqual(exe,item);
        ++i;
    }
    return i==size-1 && matched;
}
}
