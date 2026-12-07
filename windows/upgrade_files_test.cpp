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
// Use real file moves, with isolated registry values and controlled write errors.
static void testRegistryRollback(const fs::path& root) {
    const auto live=root/"dll",next=root/"next-dll",work=root/"registry-transaction";
    const std::array<tingzi_upgrade::RegistryChange,4> changes{{
        {64,"SOFTWARE\\Classes\\CLSID\\test","","old64.dll","new64.dll"},
        {32,"SOFTWARE\\Classes\\CLSID\\test","","old32.dll","new32.dll"},
        {64,"SOFTWARE\\Microsoft\\CTF\\TIP\\test","Description",fs::u8path(u8"舊版\t名稱\n第二行"),"new name"},
        {32,"SOFTWARE\\Microsoft\\CTF\\TIP\\test","Description","old name","new name"},
    }};
    for(int scenario:{0,1,2,3,4}) {
        put(live,"old dll");put(next,"new dll");
        tingzi_upgrade::FileBatch files(work);assert(files.begin());assert(files.stage(next,live));
        std::array<fs::path,4> values;
        for(size_t i=0;i<changes.size();++i)values[i]=changes[i].previous;
        std::vector<size_t> writes;
        if(scenario==4)fs::create_directory(work/"recovery.txt"); // refuse before any live or registry write
        const int status=tingzi_upgrade::installStaged(files,changes,[&](size_t i,const fs::path& value){
            assert(read(live)=="new dll");
            assert(fs::is_regular_file(work/"recovery.txt"));
            writes.push_back(i);
            if(scenario==0 && i==0)return false;
            if((scenario==1||scenario==2) && i==3)return false;
            if(scenario==2 && i==1 && value==changes[i].previous)return false;
            values[i]=value;
            return true;
        });
        if(scenario==2) {
            assert(status==11);
            assert((writes==std::vector<size_t>{0,1,2,3,2,1,0})); // keep restoring after one failure
            assert(values[0]==changes[0].previous && values[1]==changes[1].replacement &&
                values[2]==changes[2].previous && values[3]==changes[3].previous);
            assert(read(live)=="new dll" && read(work/"dll.previous")=="old dll");
            const auto snapshot=read(work/"recovery.txt");
            assert(snapshot.find("REG_SZ\t64\tSOFTWARE\\\\Classes\\\\CLSID\\\\test\t\told64.dll\tnew64.dll\n")!=std::string::npos);
            assert(snapshot.find("REG_SZ\t32\tSOFTWARE\\\\Classes\\\\CLSID\\\\test\t\told32.dll\tnew32.dll\n")!=std::string::npos);
            assert(snapshot.find(u8"Description\t舊版\\t名稱\\n第二行\tnew name\n")!=std::string::npos);
            assert(snapshot.find("FILE\tyes\t")!=std::string::npos && snapshot.find("dll.previous\n")!=std::string::npos);
            // Deliberately retained recovery evidence belongs to this throwaway fixture only.
            assert(fs::remove(work/"dll.previous"));
            assert(fs::remove(work/"recovery.txt"));
            assert(fs::remove(work));
        } else if(scenario==3) {
            assert(status==0 && read(live)=="new dll");
            for(size_t i=0;i<changes.size();++i)assert(values[i]==changes[i].replacement);
        } else {
            assert(status==(scenario==4?10:8));assert(read(live)=="old dll");
            for(size_t i=0;i<changes.size();++i)assert(values[i]==changes[i].previous);
            if(scenario==4)assert(writes.empty());
        }
        assert(!fs::exists(work));
    }
}
// An upgrade held for the installer's check: reload it from recovery.txt in a new process, then
// confirm it or undo it. Retired files (an earlier version's voice program) come back on undo.
static void testHeldUpgrade(const fs::path& root) {
    const auto live=root/"held",old=root/"held-old",work=live/"transaction";
    for(int scenario:{0,1,2,3}) {
        fs::remove_all(live);fs::remove_all(old);
        fs::create_directory(live);fs::create_directory(old);
        put(live/"launcher","old launcher");put(old/"float","old float");
        const auto next=root/"next-launcher";put(next,"new launcher");
        const std::array<tingzi_upgrade::RegistryChange,2> changes{{
            {64,"SOFTWARE\\Classes\\CLSID\\test","",fs::u8path(u8"C:\\舊版\\a.dll"),"C:\\new\\a.dll"},
            {32,"SOFTWARE\\Classes\\CLSID\\test","","C:\\old\\b.dll","C:\\new\\b.dll"},
        }};
        std::array<fs::path,2> values{changes[0].previous,changes[1].previous};
        {
            tingzi_upgrade::FileBatch files(work);assert(files.begin());
            assert(files.stage(next,live/"launcher"));
            assert(!files.retire(old/"absent"));
            assert(files.retire(old/"float"));
            const int status=tingzi_upgrade::installStaged(files,changes,[&](size_t i,const fs::path& value){
                values[i]=value;return true;
            },true);
            assert(status==0);
        }
        // Held: new files in place, the earlier program moved aside, the transaction kept.
        assert(read(live/"launcher")=="new launcher" && !fs::exists(old/"float"));
        assert(fs::is_regular_file(work/"recovery.txt") && read(work/"launcher.previous")=="old launcher");
        tingzi_upgrade::FileBatch resumed(work);
        std::vector<tingzi_upgrade::RegistryChange> bindings;
        assert(resumed.resume(bindings) && bindings.size()==2);
        assert(bindings[0].bits==64 && bindings[0].previous==changes[0].previous && bindings[0].replacement==changes[0].replacement);
        assert(bindings[1].key==changes[1].key && bindings[1].name.empty());
        int seen=0;
        assert(resumed.paths([&](const fs::path& l,const fs::path& n,const fs::path& o){
            ++seen;
            if(n.empty())return l==old/"float" && o.parent_path()==work;
            return l==live/"launcher" && n==work/"launcher" && o==work/"launcher.previous";
        }) && seen==2);
        auto readValue=[&](const tingzi_upgrade::RegistryChange& b,fs::path& current){
            current=values[b.bits==64?0:1];return true;
        };
        if(scenario==0) {
            resumed.cleanup(); // confirmed
            assert(read(live/"launcher")=="new launcher" && !fs::exists(old/"float") && !fs::exists(work));
            assert(values[0]==changes[0].replacement);
        } else if(scenario==1) {
            const int status=tingzi_upgrade::revertHeld(resumed,bindings,readValue,[&](const tingzi_upgrade::RegistryChange& b,const fs::path& value){
                values[b.bits==64?0:1]=value;return true;
            });
            assert(status==8);
            assert(read(live/"launcher")=="old launcher" && read(old/"float")=="old float" && !fs::exists(work));
            assert(values[0]==changes[0].previous && values[1]==changes[1].previous);
        } else if(scenario==2) {
            values[1]="C:\\someone\\else.dll"; // changed since the upgrade: touch nothing
            const int status=tingzi_upgrade::revertHeld(resumed,bindings,readValue,[&](const tingzi_upgrade::RegistryChange&,const fs::path&){
                assert(false);return false;
            });
            assert(status==12 && read(live/"launcher")=="new launcher" && fs::is_regular_file(work/"recovery.txt"));
            fs::remove_all(work);
        } else {
            const int status=tingzi_upgrade::revertHeld(resumed,bindings,readValue,[&](const tingzi_upgrade::RegistryChange& b,const fs::path&){
                return b.bits!=32; // the first write, in reverse order, fails
            });
            assert(status==11 && read(live/"launcher")=="new launcher" && fs::is_regular_file(work/"recovery.txt"));
            fs::remove_all(work);
        }
    }
    // A damaged recovery file is refused rather than half read.
    fs::create_directory(work);
    put(work/"recovery.txt","Tingzi upgrade recovery v1 (x)\nFILE\tyes\tbad\\q\tx\ty\n");
    {
        tingzi_upgrade::FileBatch files(work);std::vector<tingzi_upgrade::RegistryChange> b;
        assert(!files.resume(b));
    }
    put(work/"recovery.txt","Tingzi upgrade recovery v1 (x)\nFILE\tno\tlive\t\told\n");
    {
        tingzi_upgrade::FileBatch files(work);std::vector<tingzi_upgrade::RegistryChange> b;
        assert(!files.resume(b)); // a retired file must have existed
    }
    fs::remove_all(work);fs::remove_all(live);fs::remove_all(old);fs::remove(root/"next-launcher");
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
    testRegistryRollback(root);
    testHeldUpgrade(root);
    fs::remove_all(root);std::cout<<"file and registry cohort: 7 file cases, 5 binding cases and 4 held-upgrade cases passed\n";
}
