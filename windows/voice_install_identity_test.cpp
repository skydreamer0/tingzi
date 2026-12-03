#include "voice_install_identity.h"
#include <cassert>
#include <iostream>
int main() {
    using namespace tingzi_voice;
    const std::string old(40,'b'), exact(40,'a'), digest(64,'1');
    Build buildRecord{};
    const auto prefix="1\n"+exact+"\n"+digest+"\n";
    assert(build(prefix+"candidate\n",buildRecord));
    assert(buildRecord.sha==exact && buildRecord.digest==digest && buildRecord.channel=="candidate");
    assert(build(prefix+"release\n",buildRecord));
    assert(buildRecord.channel=="release");
    assert(!build(prefix+"release\nextra\n",buildRecord));
    assert(!build("1\nshort\n"+digest+"\ncandidate\n",buildRecord));
    assert(!build(prefix+"unknown\n",buildRecord));
    const std::string target=R"(\\?\C:\Program Files\Tingzi\v0.11.0\TingziFloat\TingziFloat.exe)";
    const auto line=[&](unsigned pid,const std::string& sha,const std::string& scope,const std::string& path){
        return "1\t"+std::to_string(pid)+"\t"+sha+"\t"+scope+"\t"+path+"\n";
    };
    assert(identityPath(line(103,exact,"installed",target),103,buildRecord)==target);
    assert(identityPath(line(103,old,"installed",target),103,buildRecord).empty()); // same package version and path
    assert(identityPath(line(103,exact,"preview",target),103,buildRecord).empty());
    assert(identityPath(line(104,exact,"installed",target),103,buildRecord).empty());
    assert(identityPath(line(103,"-","installed",target),103,buildRecord).empty());
    assert(identityPath(line(103,exact,"installed",target+'\0'+"forged"),103,buildRecord).empty());
    assert(identityPath(line(103,exact,"installed",std::string(32768,'x')),103,buildRecord).empty());
    assert(cohort(L"v0.10.0") && cohort(L"v0.11.0"));
    assert(!cohort(L"v0.11.0-rc.1") && !cohort(L"v0..0") && !cohort(L"v0.1.0\\..") && !cohort(L"v0.1."));
    std::cout<<"Installed identity, same-version head and preview/invalid fixtures passed.\n";
}
