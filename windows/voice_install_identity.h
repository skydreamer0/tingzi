// The installed manifest is small and exact. Commit and executable digest are distinct.
#pragma once
#include <cstdint>
#include <string>
#include <string_view>

namespace tingzi_voice {
inline bool hex(std::string_view text, size_t count) {
    if(text.size()!=count)return false;
    for(auto c:text)if(!((c>='0'&&c<='9')||(c>='a'&&c<='f')))return false;
    return true;
}
struct Build {
    std::string sha, digest, channel;
};
inline bool build(std::string_view text, Build& out) {
    if(text.size()<109 || text.substr(0,2)!="1\n" || text[42]!='\n' || text[107]!='\n' ||
       !hex(text.substr(2,40),40) || !hex(text.substr(43,64),64))return false;
    const auto channel=text.substr(108);
    if(channel!="candidate\n"&&channel!="release\n")return false;
    out={std::string(text.substr(2,40)),std::string(text.substr(43,64)),std::string(channel.substr(0,channel.size()-1))};
    return true;
}
inline std::string_view identityPath(std::string_view reply, uint32_t pid, const Build& expected) {
    const auto prefix="1\t"+std::to_string(pid)+"\t"+expected.sha+"\tinstalled\t";
    if(reply.size()<=prefix.size()+1 || reply.size()>32768 || reply.back()!='\n' || reply.substr(0,prefix.size())!=prefix)return{};
    const auto path=reply.substr(prefix.size(),reply.size()-prefix.size()-1);
    for(auto c:path)if(c=='\0'||c=='\r'||c=='\n'||c=='\t')return{};
    return path;
}
inline bool cohort(std::wstring_view name) {
    if(name.size()<6 || name.front()!=L'v')return false;
    unsigned dots=0,digits=0;
    for(auto c:name.substr(1)) {
        if(c==L'.' && digits) {++dots;digits=0;}
        else if(c>=L'0' && c<=L'9')++digits;
        else return false;
    }
    return dots==2 && digits!=0;
}
}
