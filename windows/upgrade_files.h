// A same-version upgrade writes to paths that are already registered. Keep each original
// until every replacement AND registry update succeeds. All renames stay on one volume.
#pragma once
#include <filesystem>
#include <fstream>
#include <vector>
#include <algorithm>
#include <array>

namespace tingzi_upgrade {
namespace fs=std::filesystem;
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
    static void discard(const fs::path& p) {
        std::error_code ec;
        fs::remove(p,ec);
#ifdef _WIN32
        // Only unique transaction paths (never live filenames) can be retired at reboot.
        if(ec)MoveFileExW(p.c_str(),nullptr,MOVEFILE_DELAY_UNTIL_REBOOT);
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
    bool apply() {
        for(auto& e:entries) {
            if(e.existed) {
                if(!move(e.live,e.old))return false;
                e.saved=true;
            }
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
        discard(work);owns=false;
    }
};
}
