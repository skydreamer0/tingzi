// A same-version upgrade writes to paths that are already registered. Keep each original
// until every replacement AND registry update succeeds. All renames stay on one volume.
#pragma once
#include <filesystem>
#include <fstream>
#include <vector>
#include <algorithm>
#include <array>
#include <sstream>
#include <string>

namespace tingzi_upgrade {
namespace fs=std::filesystem;
struct RegistryChange {
    unsigned bits;
    fs::path key, name, previous, replacement;
};
// Use UTF-8 with escaped field delimiters, not a script that can be imported accidentally.
inline void recoveryField(std::ostream& out,const fs::path& field) {
    out<<'\t';
    for(char ch:field.u8string()) {
        switch(ch) {
        case '\\': out<<"\\\\"; break;
        case '\t': out<<"\\t"; break;
        case '\r': out<<"\\r"; break;
        case '\n': out<<"\\n"; break;
        default: out.put(ch); break;
        }
    }
}
// The reverse of recoveryField. False for a truncated escape or an unknown one.
inline bool readRecoveryField(const std::string& text,fs::path& field) {
    std::string out;
    for(size_t i=0;i<text.size();++i) {
        if(text[i]!='\\') {out.push_back(text[i]);continue;}
        if(++i==text.size())return false;
        switch(text[i]) {
        case '\\': out.push_back('\\'); break;
        case 't': out.push_back('\t'); break;
        case 'r': out.push_back('\r'); break;
        case 'n': out.push_back('\n'); break;
        default: return false;
        }
    }
    field=fs::u8path(out);
    return true;
}
inline std::vector<std::string> splitTabs(const std::string& line) {
    std::vector<std::string> parts;size_t start=0;
    for(size_t tab;(tab=line.find('\t',start))!=std::string::npos;start=tab+1)parts.push_back(line.substr(start,tab-start));
    parts.push_back(line.substr(start));
    return parts;
}
inline bool sameBytes(const fs::path& a,const fs::path& b) {
    if(fs::file_size(a)!=fs::file_size(b))return false;
    std::ifstream left(a,std::ios::binary),right(b,std::ios::binary);
    if(!left || !right)return false;
    std::array<char,8192> l{},r{};
    do {
        left.read(l.data(),l.size());right.read(r.data(),r.size());
        if(left.bad()||right.bad()||left.gcount()!=right.gcount()||
            !std::equal(l.begin(),l.begin()+left.gcount(),r.begin()))return false;
    } while(left && right);
    return left.eof() && right.eof();
}
class FileBatch {
    struct Entry { fs::path live, next, old; bool existed, saved=false, placed=false; };
    std::vector<Entry> entries;
    fs::path work;
    bool owns=false;
    static bool move(const fs::path& from,const fs::path& to) {
#ifdef _WIN32
        return MoveFileExW(from.c_str(),to.c_str(),0)!=0; // never overwrite an unexpected file
#else
        std::error_code ec;
        if(fs::exists(to,ec) || ec)return false;
        fs::rename(from,to,ec);
        return !ec;
#endif
    }
    static bool regular(const fs::path& p) {
#ifdef _WIN32
        auto a=GetFileAttributesW(p.c_str());
        if(a==INVALID_FILE_ATTRIBUTES || (a&(FILE_ATTRIBUTE_DIRECTORY|FILE_ATTRIBUTE_REPARSE_POINT)))return false;
#endif
        return fs::is_regular_file(fs::symlink_status(p));
    }
    size_t deferred=0;
    void discard(const fs::path& p) {
        if(p.empty())return;
        std::error_code ec;
        fs::remove(p,ec);
        if(!ec)return;
        ++deferred; // in use, for example a DLL an open program has loaded
#ifdef _WIN32
        // Only unique transaction paths (never live filenames) can be retired at reboot.
        MoveFileExW(p.c_str(),nullptr,MOVEFILE_DELAY_UNTIL_REBOOT);
#endif
    }
public:
    explicit FileBatch(const fs::path& dir):work(dir) {}
    FileBatch(const FileBatch&)=delete;
    bool begin() { owns=fs::create_directory(work); return owns; }
    bool stage(const fs::path& from,const fs::path& live) {
        const auto old=fs::symlink_status(live);
        const bool exists=fs::exists(old);
        if(!regular(from)||(exists&&!regular(live)))return false;
        if(exists&&sameBytes(from,live))return true;
        // Include the original name in recovery files. All known product filenames are distinct.
        auto next=work/live.filename(),backup=next;
        backup+=".previous";
        entries.push_back({live,next,backup,exists});
        return fs::copy_file(from,next); // never truncate live files, even on disk-full
    }
    // Moves a file out of the way without a replacement, for example the voice program of an
    // earlier version: an input host that still holds that version's DLL starts the program next
    // to it, and must not bring back an old voice program after the upgrade. Rollback restores it.
    bool retire(const fs::path& live) {
        if(!regular(live))return false;
        auto old=work/("retired-"+std::to_string(entries.size())+"-");
        old+=live.filename();
        entries.push_back({live,{},old,true});
        return true;
    }
    // Reads the transaction a held upgrade left behind (see installStaged's hold), in the state a
    // completed apply leaves it: every original saved, every replacement placed.
    bool resume(std::vector<RegistryChange>& bindings) {
        std::ifstream in(work/"recovery.txt",std::ios::binary);
        std::string line;
        if(!in || !std::getline(in,line) || line.rfind("Tingzi upgrade recovery v1 ",0)!=0)return false;
        entries.clear();bindings.clear();
        while(std::getline(in,line)) {
            auto parts=splitTabs(line);
            if(parts[0]=="REG_SZ" && parts.size()==6 && (parts[1]=="32"||parts[1]=="64")) {
                RegistryChange change{parts[1]=="64"?64u:32u,{},{},{},{}};
                if(!readRecoveryField(parts[2],change.key)||!readRecoveryField(parts[3],change.name)||
                   !readRecoveryField(parts[4],change.previous)||!readRecoveryField(parts[5],change.replacement))return false;
                bindings.push_back(change);
            } else if(parts[0]=="FILE" && parts.size()==5 && (parts[1]=="yes"||parts[1]=="no")) {
                Entry e{{},{},{},parts[1]=="yes"};
                if(!readRecoveryField(parts[2],e.live)||!readRecoveryField(parts[3],e.next)||!readRecoveryField(parts[4],e.old))return false;
                // A retired file has no replacement and must have been present.
                if(e.live.empty()||e.old.empty()||(e.next.empty()&&!e.existed))return false;
                e.saved=e.existed;e.placed=!e.next.empty();
                entries.push_back(e);
            } else if(parts[0]=="REG_SZ"||parts[0]=="FILE")return false;
        }
        owns=true;
        return true;
    }
    template<class Accept>
    bool paths(Accept accept) const {
        for(const auto& e:entries)if(!accept(e.live,e.next,e.old))return false;
        return true;
    }
    template<class Bindings>
    bool writeRecovery(const Bindings& bindings) const {
        std::ofstream out(work/"recovery.txt",std::ios::binary);
        if(!out)return false;
        out<<"Tingzi upgrade recovery v1 (UTF-8; fields separated by tabs; escapes: \\\\, \\t, \\r, \\n)\n"
            <<"Inspect both HKLM views before repair. A partial rollback can leave both versions referenced.\n"
            <<"REG_SZ: view (bits), HKLM key, value name (empty = default), previous value, replacement value\n"
            <<"FILE: originally present, live path, staged replacement path (empty = retired), original backup path\n";
        for(const auto& b:bindings) {
            out<<"REG_SZ\t"<<b.bits;
            recoveryField(out,b.key);recoveryField(out,b.name);recoveryField(out,b.previous);recoveryField(out,b.replacement);
            out<<'\n';
        }
        for(const auto& e:entries) {
            out<<"FILE\t"<<(e.existed?"yes":"no");
            recoveryField(out,e.live);recoveryField(out,e.next);recoveryField(out,e.old);
            out<<'\n';
        }
        out.close();
        return !out.fail();
    }
    const fs::path& recoveryDirectory() const { return work; }
    // Files cleanup could not remove because they were in use; Windows removes them at restart.
    size_t deferredRemovals() const { return deferred; }
    bool apply() {
        for(auto& e:entries) {
            if(e.existed) {
                if(!move(e.live,e.old))return false;
                e.saved=true;
            }
            if(e.next.empty())continue; // retired
            if(!move(e.next,e.live))return false;
            e.placed=true;
        }
        return true;
    }
    // Keep all backup evidence if even one original cannot be put back.
    bool rollback() {
        bool ok=true;
        for(auto it=entries.rbegin();it!=entries.rend();++it) {
            auto& e=*it;
            if(e.placed && !move(e.live,e.next)) {ok=false; continue;}
            if(e.saved && !move(e.old,e.live)) {ok=false; continue;}
        }
        if(ok)cleanup();
        return ok;
    }
    void cleanup() {
        if(!owns)return;
        for(const auto& e:entries) {discard(e.next); discard(e.old);}
        discard(work/"recovery.txt");discard(work);owns=false;
    }
};
// One policy for the real registry writer and the isolated failure-injection test.
// hold keeps the transaction (recovery.txt and every original) after success, so that the
// installer can still undo it with revertHeld if the new voice program does not start, or
// release it with FileBatch::cleanup once it does.
template<size_t N,class WriteBinding>
int installStaged(FileBatch& files,const std::array<RegistryChange,N>& bindings,WriteBinding write,bool hold=false) {
    if(!files.writeRecovery(bindings))return files.rollback()?10:11;
    if(!files.apply())return files.rollback()?6:11;
    for(size_t i=0;i<N;++i) {
        if(write(i,bindings[i].replacement))continue;
        bool restored=true;
        while(i>0) {
            --i;
            if(!write(i,bindings[i].previous))restored=false;
        }
        // A binding may still point to the new cohort. Keep both that cohort and its
        // originals, rather than removing the live files or erasing repair evidence.
        if(!restored)return 11;
        return files.rollback()?8:11;
    }
    if(!hold)files.cleanup();
    return 0;
}
// Undoes a held upgrade: bindings first, in reverse, then files. 8 when everything is back as it
// was; 12 when a binding no longer holds what the upgrade wrote, so nothing was changed; 11 when it
// stopped midway, keeping the transaction for repair.
template<class ReadBinding,class WriteBinding>
int revertHeld(FileBatch& files,const std::vector<RegistryChange>& bindings,ReadBinding read,WriteBinding write) {
    for(const auto& b:bindings) {
        fs::path current;
        if(!read(b,current))return 12;
        if(current!=b.replacement && current!=b.previous)return 12;
    }
    for(auto it=bindings.rbegin();it!=bindings.rend();++it)
        if(!write(*it,it->previous))return 11;
    return files.rollback()?8:11;
}
}
