// Filesystem-only: pass a NEW temporary directory. No registry, process or installation changes.
#ifdef _WIN32
#include <windows.h>
#endif
#include "upgrade_files.h"
#include <cassert>
#include <iostream>
namespace fs=std::filesystem;
static void put(const fs::path& path, const char* text) { std::ofstream(path,std::ios::binary)<<text; }
static std::string read(const fs::path& path) {
    std::ifstream file(path,std::ios::binary);return {std::istreambuf_iterator<char>(file),{}};
}
int main(int argc,char** argv) {
    if(argc!=2||!fs::create_directory(argv[1]))return 2;
    const auto root=fs::path(argv[1]),src=root/"src",dest=root/"dest",work=dest/"transaction";
    fs::create_directory(src);fs::create_directory(dest);
    for(auto n:{"a","b"}) {put(src/n,"new");put(dest/n,"old");}
    put(src/"c","added");
    // Staging fails late, without touching live files.
    {
        tingzi_upgrade::FileBatch f(work);assert(f.begin());
        assert(f.stage(src/"a",dest/"a"));assert(!f.stage(src/"absent",dest/"b"));
        assert(f.rollback());
    }
    assert(read(dest/"a")=="old"&&read(dest/"b")=="old");
    for(int stop:{0,1,2,3,4}) {
        tingzi_upgrade::FileBatch f(work);assert(f.begin());
        for(auto n:{"a","b","c"})assert(f.stage(src/n,dest/n));
        if(stop<3)fs::remove(work/std::string(1,static_cast<char>('a'+stop)));
        const bool applied=f.apply();assert(applied==(stop>=3));
        if(stop==4)f.cleanup(); // successful file + binding commit
        else {
            // stop=3 is the file rollback used after a late binding failure.
            assert(f.rollback());
            assert(read(dest/"a")=="old"&&read(dest/"b")=="old"&&!fs::exists(dest/"c"));
        }
        assert(!fs::exists(work));
    }
    assert(read(dest/"a")=="new"&&read(dest/"b")=="new"&&read(dest/"c")=="added");
    {
        put(src/"a","newer");
        tingzi_upgrade::FileBatch f(work);assert(f.begin());assert(f.stage(src/"a",dest/"a"));assert(f.apply());
        put(work/"a","collision"); // do not overwrite an unknown entry or delete the backup
        assert(!f.rollback());assert(read(work/"a.previous")=="new");assert(read(work/"a")=="collision");
    }
    fs::remove_all(root);std::cout<<"file cohort: stage, 3 placement faults, post-binding undo, commit, failed undo passed\n";
}
