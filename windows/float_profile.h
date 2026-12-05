#pragma once
// A session-local, read-only observation for the voice window. Lifetimes of
// overlapping TSF service objects are not interchangeable, even on the same thread.
#include <windows.h>
#include <cstdint>
#include <string>

namespace tingzi {
struct FloatOwner {
    HWND window=nullptr, focus=nullptr;
    DWORD process=0, thread=0;
    bool operator==(const FloatOwner& b) const {
        return window==b.window && focus==b.focus && process==b.process && thread==b.thread;
    }
    explicit operator bool() const {return window && focus && process && thread;}
    std::wstring name() const {
        return L"Local\\TingziProfileV1-"+std::to_wstring(process)+L"-"+std::to_wstring(thread)+L"-"+
            std::to_wstring(static_cast<unsigned long>(reinterpret_cast<std::uintptr_t>(window)))+L"-"+
            std::to_wstring(static_cast<unsigned long>(reinterpret_cast<std::uintptr_t>(focus)));
    }
};

class FloatPresence {
    HANDLE event=nullptr;
    FloatOwner owner;
public:
    FloatPresence()=default;
    FloatPresence(const FloatPresence&)=delete;
    FloatPresence& operator=(const FloatPresence&)=delete;
    ~FloatPresence(){clear();}
    void clear(){
        if(event){ResetEvent(event);CloseHandle(event);event=nullptr;}
        owner={};
    }
    void publish(FloatOwner next){
        if(event && owner==next)return;
        clear();
        if(!next)return;
        const auto name=next.name();
        SetLastError(ERROR_SUCCESS);
        HANDLE made=CreateEventW(nullptr,TRUE,TRUE,name.c_str());
        if(!made)return;
        // Do not edit/reset a different TSF object's event. A later confirmed
        // focus callback retries once that owner (and any observer) has closed it.
        if(GetLastError()==ERROR_ALREADY_EXISTS){CloseHandle(made);return;}
        event=made;owner=next;
    }
};
}
