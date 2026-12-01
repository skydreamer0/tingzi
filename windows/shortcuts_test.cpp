// Exercising real Windows shell links, only in a fresh temp directory. No desktop menu is used.
#include "shortcuts.cpp"
#include <fstream>
#include <stdexcept>

namespace {
void check(bool condition,const char* label){
    if(!condition)throw std::runtime_error(label);
    printf("PASS %s\n",label);
}
fs::path buildFixture(const fs::path& root,const wchar_t* version){
    auto dest=root/version/L"TingziFloat"/L"TingziFloat.exe";
    fs::create_directories(dest.parent_path());
    std::ofstream(dest)<<"fixture target; never executed";
    return dest;
}
bool fixtureLink(const fs::path& path,const fs::path& target,const wchar_t* argument){
    Handle file(CreateFileW(path.c_str(),GENERIC_READ|GENERIC_WRITE|DELETE,0,nullptr,CREATE_NEW,FILE_ATTRIBUTE_NORMAL,nullptr));
    return file && writeLink(file.value,target,{L"fixture",argument});
}
std::string bytes(const fs::path& path){
    std::ifstream file(path,std::ios::binary);
    return std::string(std::istreambuf_iterator<char>(file),{});
}
bool matches(const fs::path& path,const fs::path& wanted,const wchar_t* args){
    Handle file(CreateFileW(path.c_str(),GENERIC_READ,FILE_SHARE_READ,nullptr,OPEN_EXISTING,FILE_FLAG_OPEN_REPARSE_POINT,nullptr));
    fs::path found;std::wstring arguments;
    return file&&readLink(file.value,found,arguments)&&pathEqual(found,wanted)&&arguments==args;
}
}

int wmain(int argc,wchar_t** argv){
    if(argc!=2)return 2;
    const fs::path base(argv[1]);
    if(!base.is_absolute()||fs::exists(base))return 2;
    if(FAILED(CoInitializeEx(nullptr,COINIT_APARTMENTTHREADED)))return 3;
    try {
        const fs::path expected=L"C:\\Tingzi\\v0.10.0\\TingziTextService32.dll";
        const auto match=classifyBinding(ERROR_SUCCESS,ERROR_SUCCESS,expected,expected);
        const auto absent=classifyBinding(ERROR_FILE_NOT_FOUND,ERROR_INVALID_DATA,{},expected);
        const auto mismatch=classifyBinding(ERROR_SUCCESS,ERROR_SUCCESS,L"D:\\unrelated.dll",expected);
        check(removablePair(match,match)&&removablePair(absent,absent),"exactly matched or already absent pair accepted");
        check(!removablePair(match,absent)&&!removablePair(absent,match),"both one-sided registrations refused");
        check(!removablePair(match,mismatch)&&!removablePair(mismatch,match),"both mixed-version registrations refused");
        check(!removablePair(absent,classifyBinding(ERROR_ACCESS_DENIED,ERROR_INVALID_DATA,{},expected))&&
              !removablePair(absent,classifyBinding(ERROR_SUCCESS,ERROR_FILE_NOT_FOUND,{},expected)),
              "denied or missing default value is not a missing registry key");
        check(removablePair(absent,absent,true),"cleanup allowed only after both registrations gone");
        check(!removablePair(match,match,true)&&!removablePair(match,absent,true)&&
              !removablePair(absent,match,true)&&!removablePair(mismatch,absent,true),
              "cleanup retains files after ineffective, partial, or foreign deregistration");
        fs::create_directory(base);
        auto root=base/L"Tingzi",programs=base/L"Programs";
        fs::create_directory(programs);
        auto a=buildFixture(root,L"v0.9.0"), b=buildFixture(root,L"v0.10.0");
        const auto prior=b.parent_path().parent_path(), side=a.parent_path().parent_path();
        const auto local=base/L"LocalData", kept=local/L"Tingzi"/L"kept-after-uninstall";
        fs::create_directory(local);
        const auto versionWords=prior/L"Tingzi.cin", voiceRoot=prior/L"TingziFloat"/L"voice-root.txt";
        const std::string multiChunk(180000,'x');
        std::ofstream(versionWords,std::ios::binary)<<multiChunk;
        std::ofstream(prior/L"phrases.txt")<<"active phrases";
        std::ofstream(voiceRoot)<<"audio settings marker";
        std::ofstream(root/L"phrases.txt")<<"legacy phrases";
        std::ofstream(side/L"Tingzi.cin")<<"side words";
        check(preserveWordLists(root,prior,local)&&bytes(kept/L"Tingzi.cin")==multiChunk
            &&bytes(kept/L"phrases.txt")=="active phrases"&&bytes(kept/L"voice-root.txt")=="audio settings marker"
            &&bytes(kept/L"legacy-root"/L"phrases.txt")=="legacy phrases"&&bytes(versionWords)==multiChunk,
            "preserves active, legacy and voice files byte for byte without deleting source");
        check(preserveWordLists(root,side,local,false)&&bytes(kept/L"versions"/L"v0.9.0"/L"Tingzi.cin")=="side words"
            &&bytes(kept/L"Tingzi.cin")==multiChunk,"side-by-side version uses an independent backup");
        check(preserveWordLists(root,prior,local)&&!fs::exists(kept/L"Tingzi.cin.saved-1"),
            "retry reuses the same verified backup");
        std::ofstream(versionWords,std::ios::binary)<<"new words";
        check(preserveWordLists(root,prior,local)&&preserveWordLists(root,prior,local)
            &&bytes(kept/L"Tingzi.cin")==multiChunk&&bytes(kept/L"Tingzi.cin.saved-1")=="new words"
            &&!fs::exists(kept/L"Tingzi.cin.saved-2"),"divergent older backup is retained without duplication on retry");
        {
            Handle locked(CreateFileW((kept/L"Tingzi.cin").c_str(),GENERIC_READ,0,nullptr,OPEN_EXISTING,FILE_ATTRIBUTE_NORMAL,nullptr));
            check(locked&&!preserveWordLists(root,prior,local)&&bytes(versionWords)=="new words",
                "unreadable backup fails closed and keeps the source");
        }
        const auto blocked=base/L"BlockedLocal";
        fs::create_directories(blocked/L"Tingzi");
        std::ofstream(blocked/L"Tingzi"/L"kept-after-uninstall")<<"user file, not a folder";
        check(!preserveWordLists(root,prior,blocked)&&bytes(blocked/L"Tingzi"/L"kept-after-uninstall")=="user file, not a folder"
            &&bytes(versionWords)=="new words","invalid backup destination fails closed without deleting or overwriting");
        const auto redirectedLocal=base/L"RedirectedLocal", outsideLocal=base/L"DifferentDirectory";
        fs::create_directories(redirectedLocal/L"Tingzi");fs::create_directory(outsideLocal);
        std::ofstream(outsideLocal/L"sentinel.txt")<<"unchanged";
        if(CreateSymbolicLinkW((redirectedLocal/L"Tingzi"/L"kept-after-uninstall").c_str(),outsideLocal.c_str(),
                            SYMBOLIC_LINK_FLAG_DIRECTORY|SYMBOLIC_LINK_FLAG_ALLOW_UNPRIVILEGED_CREATE)){
            check(!preserveWordLists(root,prior,redirectedLocal)&&
                  std::distance(fs::directory_iterator(outsideLocal),fs::directory_iterator{})==1&&
                  bytes(outsideLocal/L"sentinel.txt")=="unchanged"&&bytes(versionWords)=="new words",
                  "redirected backup path is rejected without touching the target or originals");
        }else fprintf(stderr,"SKIP backup directory reparse fixture: Win32 %lu\n",GetLastError());
        auto menu=programs/L"聽字・注音與語音輸入法";
        auto slot=[&](size_t i){return menu/links[i].name;};
        check(apply(programs,root,{},true)==0&&!fs::exists(menu),"uninstall before setup is a no-op");
        check(apply(programs,root,a.parent_path().parent_path(),false)==0,"initial per-user creation");
        for(size_t i=0;i<3;++i)check(matches(slot(i),a,links[i].args),"valid Unicode name, path and launch arguments");
        check(std::distance(fs::directory_iterator(menu),fs::directory_iterator{})==3,
            "all three menu links were published without leftover temporary files");
        {
            const auto oldBytes=bytes(slot(2));
            Handle locked(CreateFileW(slot(2).c_str(),GENERIC_READ,FILE_SHARE_READ,nullptr,OPEN_EXISTING,FILE_ATTRIBUTE_NORMAL,nullptr));
            check(locked && apply(programs,root,b.parent_path().parent_path(),false)==3&&bytes(slot(2))==oldBytes,
                "locked shortcut remains byte-identical and failed upgrade is reported");
        }
        check(apply(programs,root,a.parent_path().parent_path(),false)==0,"retry after releasing shortcut restores the requested version");
        auto existing=bytes(slot(0));
        check(!existing.empty()&&apply(programs,root,a.parent_path().parent_path(),false)==0&&bytes(slot(0))==existing,
            "same version does not rewrite its shortcut");
        check(apply(programs,root,b.parent_path().parent_path(),false)==0&&matches(slot(2),b,links[2].args),
            "owned shortcuts migrate to the next installed version");
        fs::remove(slot(0));
        auto foreign=base/L"unrelated.exe";
        std::ofstream(foreign)<<"non-product target";
        check(fixtureLink(slot(0),foreign,L"--settings"),"same-name foreign fixture created");
        const auto foreignBefore=bytes(slot(0));
        fs::remove(slot(1));
        check(fixtureLink(slot(1),b,L"--custom-user-arguments"),"same path with modified arguments fixture created");
        const auto editedBefore=bytes(slot(1));
        auto retired=root/L"TingziPad.exe";
        std::ofstream(retired)<<"old fixture";
        check(fixtureLink(slot(3),retired,L""),"legacy product shortcut fixture created");
        check(apply(programs,root,b.parent_path().parent_path(),false)==5&&bytes(slot(0))==foreignBefore
            &&bytes(slot(1))==editedBefore&&!fs::exists(slot(3)),"foreign and repurposed links kept, recognized retired product link removed");
        check(apply(programs,root,{},true)==0&&!fs::exists(slot(2))&&bytes(slot(0))==foreignBefore&&bytes(slot(1))==editedBefore,
            "uninstall removes only links whose owned target and arguments still match");
        check(apply(programs,root,{},true)==0&&bytes(slot(0))==foreignBefore,"second uninstall is harmless");
        auto unknownVersion=buildFixture(root,L"v0.99.0");
        check(fixtureLink(slot(2),unknownVersion,links[2].args),"same-named link into an unknown version fixture created");
        const auto unknown=bytes(slot(2));
        check(apply(programs,root,b.parent_path().parent_path(),false)==5&&bytes(slot(2))==unknown &&
            apply(programs,root,{},true)==0&&bytes(slot(2))==unknown,
            "an unregistered version-shaped folder does not make a shortcut owned");
        const auto stranger=menu/L"other.lnk";
        std::ofstream(stranger)<<"unrelated file";
        check(apply(programs,root,{},true)==0&&bytes(stranger)=="unrelated file","unrelated neighboring user files stay unchanged");
        // A same-name Unicode malformed .lnk is not parsed as a target or replaced.
        fs::remove(slot(2));std::ofstream(slot(2))<<"not a shell link";
        check(apply(programs,root,b.parent_path().parent_path(),false)==5&&bytes(slot(2))=="not a shell link",
            "malformed or unfamiliar links remain byte-identical");
        check(apply(programs,root,{},true)==0&&bytes(slot(2))=="not a shell link",
            "remove does not delete malformed or unfamiliar links");
        // An alias with a second hard link is not a replaceable or deletable product shortcut.
        auto aliasGroup=base/L"HardlinkPrograms";fs::create_directory(aliasGroup);
        check(apply(aliasGroup,root,b.parent_path().parent_path(),false)==0,"new menu for hardlink refusal check");
        auto aliasMenu=aliasGroup/L"聽字・注音與語音輸入法";
        auto aliased=aliasMenu/links[0].name,other=base/L"external-alias.lnk";
        if(CreateHardLinkW(other.c_str(),aliased.c_str(),nullptr)){
            check(apply(aliasGroup,root,{},true)==0&&bytes(aliased)==bytes(other)&&!bytes(other).empty(),
                "remove declines hard-linked shortcut even if contents appear owned");
        }else {
            fprintf(stderr,"SKIP hardlink setup: Win32 %lu\n",GetLastError());
        }
        const auto redirectPrograms=base/L"RedirectedPrograms", redirected=base/L"NotTheMenu";
        fs::create_directory(redirectPrograms);fs::create_directory(redirected);
        const auto sentinel=redirected/L"untouched.txt";
        std::ofstream(sentinel)<<"keep this";
        const auto redirectMenu=redirectPrograms/L"聽字・注音與語音輸入法";
        if(CreateSymbolicLinkW(redirectMenu.c_str(),redirected.c_str(),SYMBOLIC_LINK_FLAG_DIRECTORY|SYMBOLIC_LINK_FLAG_ALLOW_UNPRIVILEGED_CREATE)){
            check(apply(redirectPrograms,root,b.parent_path().parent_path(),false)==3&&apply(redirectPrograms,root,{},true)==3
                &&bytes(sentinel)=="keep this"&&std::distance(fs::directory_iterator(redirected),fs::directory_iterator{})==1,
                "redirected Programs subdirectory is refused on install and uninstall");
        }else fprintf(stderr,"SKIP directory reparse fixture: Win32 %lu\n",GetLastError());
        CoUninitialize();return 0;
    } catch(const std::exception& e){fprintf(stderr,"FAIL %s\n",e.what());CoUninitialize();return 1;}
}
