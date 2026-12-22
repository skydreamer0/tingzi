#include "engine.h"
#include "english_lock.h"
#include "input_mode.h"
#include <iterator>
#include <iostream>
using namespace tingzi;
int wmain(int argc,wchar_t** argv) {
    {
        const wchar_t names[]=L"Code.exe\0notepad.exe\0";
        const wchar_t malformed[]=L"Code.exe\0C:\\tool.exe\0";
        const wchar_t partial[]=L"Code.exe";
        if(!tingzi::englishLockListed(L"CODE.EXE",names,std::size(names)) ||
            !tingzi::englishLockListed(L"NotePad.exe",names,std::size(names)) ||
            tingzi::englishLockListed(L"NewCode.exe",names,std::size(names)) ||
            tingzi::englishLockListed(L"Code.exe",malformed,std::size(malformed)) ||
            tingzi::englishLockListed(L"Code.exe",partial,std::size(partial)))return 1;
    }
    {
        // The taskbar indicator and full-width typing.
        if(tingzi::fullWidthOf(L'a')!=0xff41 || tingzi::fullWidthOf(L'0')!=0xff10 || tingzi::fullWidthOf(L'~')!=0xff5e ||
           tingzi::fullWidthOf(L' ')!=0x3000 || tingzi::fullWidthOf(L'\n')!=L'\n')return 3;
        const tingzi::InputMode wideChinese{true,true,false},narrowEnglish{false,false,false},locked{true,true,true};
        if(tingzi::inputModeGlyph(wideChinese)!=L"中" || tingzi::inputModeGlyph(narrowEnglish)!=L"英" ||
           tingzi::inputModeGlyph(locked)!=L"英")return 3;
        if(tingzi::inputModeName(wideChinese)!=L"中文・全形" || tingzi::inputModeName(narrowEnglish)!=L"英文・半形" ||
           tingzi::inputModeName(locked).find(L"鎖定")==std::wstring::npos)return 3;
    }
    if(argc!=2)return 2;
    Dictionary d;
    if(!d.load(Text(argv[1])+L"\\"))return 2;
    Input input(d);
    input.setSegmenter(Segmenter::Path);input.setLayout(KeyLayout::Standard);
    auto expect=[](bool condition,const char* label){
        if(!condition){std::cerr<<"FAIL "<<label<<"\n";std::exit(1);}
        std::cout<<"PASS "<<label<<"\n";
    };
    auto enter=[&](const char* keys){for(const char* k=keys;*k;++k)input.press((WPARAM)*k);};
    auto letters=[&](const wchar_t* chars){for(;*chars;++chars)input.press(letterKey|WPARAM(*chars));};
    expect(!input.wants(letterKey|'a') && !input.wants(shiftKey|'A'),"English letters pass through when idle");
    enter("SU3");letters(L"abc");enter("CL3");
    expect(input.press(VK_RETURN)==L"你abc好","English letters join the composition");
    enter("SU3");
    for(WPARAM key:{'A','B','C'})input.press(shiftKey|key);
    enter("CL3");
    expect(input.press(VK_RETURN)==L"你ABC好","Shift letters join the composition in uppercase");

    enter("SU3CL3");input.press(VK_LEFT);letters(L"abc");
    expect(input.preview()==L"你abc好" && input.caretOffset()==4,"English is inserted at the caret one character at a time");
    enter("A87");
    expect(input.press(VK_RETURN)==L"你abc嗎好" && !input.committedSentence() && !input.typedWord(),"Zhuyin resumes after English without remembering the sentence");

    enter("SU3");letters(L"abc");
    input.press(VK_BACK);expect(input.preview()==L"你ab","Backspace deletes the last English letter");
    input.press(VK_BACK);expect(input.preview()==L"你a","Backspace deletes the next English letter");
    input.press(VK_BACK);expect(input.preview()==L"你","Backspace leaves the preceding Chinese character");
    letters(L"a b");input.press(VK_HOME);input.press(VK_RIGHT);input.press(VK_RIGHT);
    expect(input.caretOffset()==2 && input.preview()==L"你a b","English space occupies one caret position");
    input.press(VK_UP);input.press(VK_DOWN);
    expect(!input.selecting(),"Up and Down do not open a list for an English character");
    input.press(VK_DELETE);input.press(VK_END);
    expect(input.caretOffset()==3 && input.preview()==L"你ab" && !input.selecting(),"Delete removes the space and End moves to the tail");
    input.press(VK_ESCAPE);expect(!input.active(),"Escape clears the mixed composition");

    enter("SU3CL3");input.press(VK_LEFT);input.press(caretEndKey);
    expect(input.caretOffset()==2 && !input.selecting(),"English End moves to the tail before any English is typed");
    input.clear();
    input.setSimplifiedOutput(true);
    enter("U");letters(L"Ａ　!");enter("A87");
    expect(input.press(VK_RETURN)==L"一Ａ　!吗","Letter input finishes the raw syllable and survives simplified output");
    input.setSimplifiedOutput(false);
    enter("SU3");
    for(size_t i=0;i<128;++i)input.press(letterKey|'a');
    expect(input.press(VK_RETURN)==L"你"+Text(127,L'a'),"Mixed input respects the 128-syllable limit");

    input.setPreferences(std::make_shared<const Preferences>());
    enter("SU3");input.press(VK_DOWN);
    expect(!input.wants(letterKey|'a') && !input.wants(shiftKey|'A'),"Letter input does not take keys from the candidate list");
    input.press('2');
    expect(input.corrections().size()==1,"Choosing a different character records a correction in Chinese");
    letters(L"a");enter("CL3A87");
    expect(input.corrections().empty() && input.newWords().empty() && !input.wants(controlKey|'2'),"A mixed composition skips correction and word learning");
    expect(input.press(shiftKey|VK_RETURN)==L"妳a好嗎" && !input.addedWord() && !input.typedWord() && !input.committedSentence(),"Shift+Enter commits mixed text without learning it");
    input.setPreferences(nullptr);

    enter("SU3");letters(L"abc");enter("CL3");input.press(VK_DOWN);
    expect(input.selecting() && !input.choices().empty() && input.choices()[0].text==L"你","English ends the first Chinese candidate run");
    input.press(VK_RETURN);input.press(VK_DOWN);
    expect(input.selecting() && !input.choices().empty() && input.choices()[0].text==L"好","Choosing again skips English and reaches the next Chinese run");
    input.press(VK_RETURN);
    expect(input.press(VK_RETURN)==L"你abc好","Choosing both Chinese runs leaves English untouched");
    enter("S");
    auto runs=input.displayRuns();
    expect(runs.before.empty() && runs.active==L"ㄋ" && runs.after.empty(),"first key is the active reading");
    enter("U3D04SU");
    runs=input.displayRuns();
    expect(runs.before==L"你看" && runs.active==L"ㄋㄧ" && runs.after.empty(),"composed words beside active phonetics");
    input.press(VK_BACK);
    expect(input.displayRuns().active==L"ㄋ","backspace shrinks active reading");
    input.clear();
    enter("SU3");input.press(VK_DOWN);
    auto options=input.choices();
    expect(options.size()>=2 && options[0].text==L"你" && options[1].text==L"妳","candidate order");
    input.press(VK_DOWN);
    expect(input.displayRuns().active==L"妳" && input.preview()==L"你","browse highlights without committing");
    input.press('2');expect(input.preview()==L"妳","second choice held");
    expect(input.press(VK_RETURN)==L"妳" && !input.active(),"commit once");
    expect(input.press(VK_RETURN).empty(),"no repeated commit");
    enter("U");input.press(VK_SPACE);expect(input.preview()==L"一","first tone preview");
    input.press(VK_ESCAPE);expect(!input.active(),"cancel without commit");
    enter("SU3CL3A87");input.press(VK_DOWN);options=input.choices();
    auto prefix=std::find_if(options.begin(),options.end(),[](const Choice& c){return c.text==L"你好" && c.count==2;});
    expect(prefix!=options.end(),"two-syllable prefix beside full phrase");
    size_t i=(size_t)(prefix-options.begin());
    for(size_t page=0; page<i/9; ++page)input.press(VK_NEXT);
    input.press('1'+i%9);
    expect(input.active() && input.preview().substr(0,2)==L"你好","prefix choice preserves suffix");
    input.press(VK_DOWN);options=input.choices();
    expect(std::any_of(options.begin(),options.end(),[](const Choice& c){return c.text==L"嗎" && c.count==1;}),"editable final syllable");
    input.clear();
    enter("SU3");input.press(VK_DOWN);input.press(VK_NEXT);
    expect(!input.menu().empty(),"next candidate page");
    input.press(VK_ESCAPE);expect(input.active() && !input.selecting(),"dismiss candidates");
    input.press(VK_BACK);expect(!input.active(),"backspace last completed syllable");

    // Span choice, independent of any dictionary. Fields: start, length, weight, text.
    using Spans=std::vector<WordSpan>;
    expect(chooseSpan(Spans{{0,2,5,L"甲"}})==0,"single span");
    expect(chooseSpan(Spans{{0,2,5,L"甲"},{0,2,9,L"乙"}})==1,"same span keeps the heavier word");
    expect(chooseSpan(Spans{{0,2,5,L"甲"},{0,2,5,L"乙"}})==0,"same span tie keeps the first word");
    expect(chooseSpan(Spans{{0,3,1,L"長"},{0,2,9,L"短"}})==0,"same start prefers the longer word");
    expect(chooseSpan(Spans{{0,2,5,L"前"},{1,2,5,L"後"}})==0,"overlap tie keeps the earlier word");
    expect(chooseSpan(Spans{{0,2,5,L"前"},{1,2,6,L"後"}})==1,"overlap gives way to a heavier later word");
    expect(chooseSpan(Spans{{0,3,5,L"前"},{1,2,9,L"後"}})==0,"shared end keeps the earlier word");
    expect(chooseSpan(Spans{{0,2,5,L"前"},{1,2,7,L"中"},{3,2,1,L"後"}})==0,"later word needs the full margin");
    expect(chooseSpan(Spans{{0,2,5,L"前"},{1,2,8,L"中"},{3,2,1,L"後"}})==1,"later word wins with the full margin");
    expect(chooseSpan(Spans{{0,2,5,L"前"},{1,2,8,L"中"},{2,2,6,L"後"}})==0,"later word must also clear the next one");

    input.clear();input.setSegmenter(Segmenter::Staged);
    enter("SU3");expect(input.preview()==L"你","staged single syllable keeps candidate order");
    enter("CL3");expect(input.preview()==L"你好","staged two-syllable word");
    input.press(VK_DOWN);options=input.choices();
    expect(!options.empty() && options[0].text==L"你好","staged first choice matches preview");
    input.press(VK_ESCAPE);
    expect(input.press(VK_RETURN)==L"你好" && !input.active(),"staged commit once");
    enter("SU3");input.press(VK_DOWN);input.press('2');enter("CL3");
    expect(input.preview().substr(0,1)==L"妳" && input.preview().size()==2,"staged keeps a chosen character");
    input.clear();

    expect(convertScript(L"語音輸入與體驗",true)==L"语音输入与体验","traditional to simplified");
    expect(convertScript(L"语音输入与体验",false)==L"語音輸入與體驗","simplified to traditional");
    expect(convertScript(L"abc 123，注音ㄋㄧˇ",true)==L"abc 123，注音ㄋㄧˇ","other characters pass through");
    input.setSegmenter(Segmenter::Path);input.setSimplifiedOutput(true);
    enter("SU3CL3A87");
    expect(input.preview()==L"你好嗎","preview stays traditional while composing");
    expect(input.press(VK_RETURN)==L"你好吗","commit follows simplified output");
    input.setSimplifiedOutput(false);
    enter("SU3CL3A87");
    expect(input.press(VK_RETURN)==L"你好嗎","commit stays traditional when off");

    expect(codeKey('N',KeyLayout::ETen)==L's' && codeKey(VK_OEM_7,KeyLayout::ETen)==L'h' && codeKey('5',KeyLayout::ETen)==0,"ETen keys map to the word list");
    input.setLayout(KeyLayout::ETen);
    enter("NE3HZ3");
    expect(input.press(VK_RETURN)==L"你好","ETen layout types the same words");
    enter("DE84BZ3"); // 電腦, with B (ㄅ) pressed next to N (ㄋ).
    expect(input.preview().size()==2 && input.preview().back()!=L'腦',"an ETen typo is not replaced automatically");
    input.press(VK_END);input.press(VK_TAB);
    const auto nearby=input.choices();
    const auto brain=std::find_if(nearby.begin(),nearby.end(),[](const Choice& c){return c.text==L"腦";});
    expect(brain!=nearby.end() && brain-nearby.begin()<9,"an ETen physical neighbour is on the first page");
    input.press('1'+(brain-nearby.begin()));
    expect(input.press(VK_RETURN)==L"電腦","the chosen ETen correction is committed");
    enter("T");expect(input.displayRuns().active==L"ㄊ","ETen key shows its own symbol");
    input.clear();input.setLayout(KeyLayout::Standard);

    expect(input.press(shiftKey|VK_OEM_COMMA).empty() && input.active() && input.preview()==L"，","Shift+comma starts a composition without committing");
    expect(input.press(VK_RETURN)==L"，" && !input.active(),"Enter commits the full-width comma");
    input.press(shiftKey|VK_OEM_COMMA);input.press(VK_SPACE);
    expect(!input.pickedSymbol(),"Space does not record a symbol-table pick");
    expect(!input.selecting() && input.press(VK_RETURN)==L"、","Space replaces a comma with the second similar symbol");
    input.press(VK_OEM_5);input.press(VK_DOWN);
    options=input.choices();
    expect(options.size()==4 && options[0].text==L"、" && options[1].text==L"﹑","a leading match takes precedence over an earlier row containing the symbol");
    input.clear();
    enter("SU3CL3");input.press(shiftKey|VK_OEM_COMMA);enter("SU3CL3");input.press(shiftKey|'1');
    expect(input.preview()==L"你好，你好！","punctuation stays inside the sentence");
    expect(input.press(VK_RETURN)==L"你好，你好！","sentence with punctuation commits whole");
    expect(input.press(shiftKey|'6').empty() && input.preview()==L"……","the two-character ellipsis starts a composition");
    input.press(VK_DOWN);
    options=input.choices();
    expect(options.size()==5 && options[0].text==L"……" && options[1].text==L"…","Down matches the whole two-character ellipsis");
    input.press(VK_ESCAPE);input.press(VK_SPACE);
    expect(input.press(VK_RETURN)==L"…","Space replaces the entire ellipsis");
    input.press(shiftKey|VK_OEM_MINUS);input.press(VK_SPACE);
    expect(input.press(VK_RETURN)==L"—","Space replaces the entire two-character dash");
    expect(input.press(VK_OEM_4).empty() && input.active() && input.preview()==L"「","a left bracket starts a composition");
    expect(input.press(VK_RETURN)==L"「" && !input.active(),"Enter commits a bracket-only composition");
    input.press(VK_OEM_4);input.press(VK_OEM_6);input.press(VK_OEM_6);
    expect(input.press(VK_RETURN)==L"「」」","consecutive bracket keys join the same composition");
    expect(input.press(VK_OEM_6).empty() && input.preview()==L"」" && input.press(VK_RETURN)==L"」","a right bracket can start a composition");
    expect(input.press(shiftKey|VK_OEM_6).empty() && input.preview()==L"』" && input.press(VK_RETURN)==L"』","a shifted right bracket can start a composition");
    input.press(VK_OEM_4);enter("SU3");input.press(VK_OEM_6);
    expect(input.press(VK_RETURN)==L"「你」","Zhuyin joins a composition started by a bracket");

    input.press(VK_OEM_4);input.press(VK_DOWN);
    const auto leftBrackets=input.choices();
    Text leftMarks;
    for(const auto& choice:leftBrackets)leftMarks+=choice.text;
    expect(input.selecting() && leftBrackets.size()==13 && leftMarks==L"「『《〈〔｛【︿︽︹︻﹁﹃","Down lists all 13 left brackets in order");
    expect(input.menu()==L"1 「  2 『  3 《  4 〈  5 〔  6 ｛  7 【  8 ︿  9 ︽    PgUp/PgDn","the first page shows nine left brackets");
    input.press(VK_NEXT);
    expect(input.menu()==L"1 ︹  2 ︻  3 ﹁  4 ﹃    PgUp/PgDn","the second page shows four left brackets starting with ︹");
    expect(input.press('1').empty() && !input.selecting() && input.preview()==L"︹","choosing a bracket on page two replaces it in the composition");
    expect(!input.pickedSymbol(),"a similar-symbol selection is not recorded");
    input.press(VK_DOWN);
    const auto verticalBrackets=input.choices();
    expect(verticalBrackets.size()==13 && verticalBrackets[0].text==L"︹" && verticalBrackets[1].text==L"「","a vertical bracket is first when reopening its list");
    input.press(VK_TAB);
    expect(input.listTitle()==L"符號・括號 3/25（Tab 換類別）" && input.choices().size()==34,"Tab opens the full bracket category");
    input.press('2');
    expect(input.press(VK_RETURN)==L"」","the full symbol table still replaces the bracket at the caret");

    expect(input.press(shiftKey|VK_OEM_4).empty() && input.preview()==L"『","a shifted left bracket can start a composition");
    input.press(VK_DOWN);
    const auto shiftedBrackets=input.choices();
    expect(shiftedBrackets.size()==13 && shiftedBrackets[0].text==L"『" && shiftedBrackets[1].text==L"「","Down puts the current shifted bracket first");
    input.press(VK_ESCAPE);
    expect(input.press(VK_SPACE).empty() && !input.selecting() && input.press(VK_RETURN)==L"「","Space swaps a shifted left bracket back to 「");
    input.press(VK_OEM_4);
    expect(input.press(VK_SPACE).empty() && !input.selecting() && input.press(VK_RETURN)==L"『","Space replaces a left bracket without opening a list");
    input.press(VK_OEM_4);input.press(VK_DOWN);input.press(VK_ESCAPE);
    expect(!input.selecting() && input.press(VK_RETURN)==L"「","Escape closes the list and Enter commits the original bracket");
    input.press(VK_OEM_6);input.press(VK_DOWN);
    const auto rightBrackets=input.choices();
    Text rightMarks;
    for(const auto& choice:rightBrackets)rightMarks+=choice.text;
    expect(input.selecting() && rightBrackets.size()==13 && rightMarks==L"」』》〉〕｝】﹀︾︺︼﹂﹄","Down lists all 13 right brackets in order");
    input.press(VK_ESCAPE);
    expect(input.press(VK_SPACE).empty() && !input.selecting() && input.press(VK_RETURN)==L"』","Space replaces a right bracket without opening a list");
    input.press(VK_OEM_4);enter("SU3");input.press(VK_LEFT);
    expect(input.press(VK_SPACE).empty() && !input.selecting() && input.press(VK_RETURN)==L"『你","Space replaces the bracket before the caret");
    input.press(VK_OEM_4);enter("U");input.press(VK_SPACE);
    expect(input.press(VK_RETURN)==L"「一","Space finishes raw Zhuyin after a bracket");

    enter("SU3");input.press(shiftKey|'9');input.press(VK_DOWN);
    const auto parenBrackets=input.choices();
    expect(parenBrackets.size()==9 && parenBrackets[0].text==L"（" && parenBrackets[1].text==L"［","Down lists the parenthesis first and the square bracket second");
    input.press('2');input.press(VK_DOWN);
    options=input.choices();
    expect(options.size()==9 && options[0].text==L"［" && options[1].text==L"（","Down reopens the same group from a square bracket");
    input.press(VK_ESCAPE);
    expect(input.press(VK_RETURN)==L"你［","the similar-symbol list replaces a parenthesis");
    input.press(VK_OEM_3);
    std::vector<Text> defaults(symbolGroups[0].marks.begin(),symbolGroups[0].marks.end());
    auto common=[&](){
        std::vector<Text> marks;
        for(const auto& option:input.choices())marks.push_back(option.text);
        return marks;
    };
    expect(common()==defaults,"the common category starts in its original order");
    input.press(VK_TAB);input.press(VK_TAB);input.press(VK_NEXT);input.press(VK_NEXT);
    expect(input.press('9')==L"︽" && input.pickedSymbol()==L"︽","the bracket category reports the selected symbol");
    input.setRecentSymbols(std::make_shared<const std::vector<Text>>(std::vector<Text>{L"︽",L"😀"}));
    input.press(VK_OEM_3);
    expect(!input.pickedSymbol(),"the next key clears the reported symbol");
    auto expected=defaults;
    expected.insert(expected.begin(),{L"︽",L"😀"});
    expect(common()==expected,"recent symbols precede the default list including a complete emoji");
    input.setRecentSymbols(std::make_shared<const std::vector<Text>>(std::vector<Text>{L"。"}));
    std::swap(defaults[0],defaults[1]);
    expect(common()==defaults,"a recent default appears only once");
    input.press(VK_ESCAPE);input.setRecentSymbols(nullptr);
    input.press(VK_OEM_3);
    expect(input.selecting() && input.listTitle().rfind(L"符號・常用",0)==0 && input.choices().size()>20,"backtick opens the symbol list");
    expect(input.press('2')==L"。" && !input.active(),"symbol from the list commits when idle");
    enter("SU3");input.press(VK_OEM_3);input.press('1');
    expect(input.press(VK_RETURN)==L"你，","symbol from the list joins the sentence");

    input.press(VK_OEM_3);
    expect(input.selecting() && !input.active(),"standalone symbols select without a text composition");
    const wchar_t* categories[]={
        L"常用",L"標點",L"括號",L"箭頭",L"數學",L"單位",L"貨幣",L"圈號數字",L"括號數字",L"點號數字",
        L"羅馬數字",L"中文編號",L"圈號字母",L"圖形",L"標記",L"框線",L"區塊",L"線條",
        L"希臘大寫",L"希臘小寫",L"拼音",L"注音",L"平假名",L"片假名",L"表情"
    };
    for(size_t i=0;i<std::size(categories);++i){
        const Text title=Text(L"符號・")+categories[i]+L" "+std::to_wstring(i+1)+L"/25（Tab 換類別）";
        expect(input.listTitle()==title && !input.choices().empty(),"the next symbol category has the expected name and position");
        input.press(VK_TAB);
    }
    expect(input.listTitle()==L"符號・常用 1/25（Tab 換類別）","Tab wraps from the last category to the first");
    expect(input.wants(shiftKey|VK_TAB),"the symbol list accepts Shift+Tab");
    input.press(shiftKey|VK_TAB);
    expect(input.listTitle()==L"符號・表情 25/25（Tab 換類別）","Shift+Tab wraps from the first category to the last");
    const Text grin=L"😀";
    expect(grin.size()==2 && input.choices().size()==46 && input.displayRuns().active==grin,"the emoji list previews a full UTF-16 surrogate pair");
    expect(input.press(VK_RETURN)==grin && !input.active(),"Enter commits a complete emoji from the standalone symbol table");
    input.press(VK_OEM_3);
    expect(input.press(VK_ESCAPE).empty() && !input.selecting(),"Escape closes the standalone list without committing");
    input.press(VK_OEM_3);
    input.press(VK_RIGHT);
    expect(input.press(VK_RETURN)==L"。" && !input.active() && !input.selecting(),"arrow then Enter commits only the selected symbol");
    expect(input.wants(VK_OEM_PLUS) && input.press(VK_OEM_PLUS).empty() && input.preview()==L"＝","plain equals starts a full-width symbol composition in Standard");
    input.press(VK_DOWN);
    options=input.choices();
    expect(options.size()==18 && options[0].text==L"＝" && options[1].text==L"＋","Down after equals lists equals first and plus second");
    input.press(VK_ESCAPE);
    expect(input.press(VK_RETURN)==L"＝","Enter commits full-width equals");
    expect(input.press(shiftKey|VK_OEM_PLUS).empty() && input.preview()==L"＋" && input.press(VK_RETURN)==L"＋","Shift+equals composes and commits full-width plus");
    const std::pair<WPARAM,const wchar_t*> shiftedSymbols[]={
        {'2',L"＠"},{'3',L"＃"},{'4',L"＄"},{'5',L"％"},{'7',L"＆"},{'8',L"＊"},{VK_OEM_PLUS,L"＋"}
    };
    for(auto layout:{KeyLayout::Standard,KeyLayout::ETen}){
        input.setLayout(layout);
        for(const auto& [key,mark]:shiftedSymbols){
            expect(input.press(shiftKey|key).empty() && input.preview()==mark,"a shifted symbol key starts a composition in either layout");
            input.press(VK_DOWN);
            expect(input.selecting() && input.displayRuns().active==mark,"a shifted symbol key has a similar-symbol list");
            input.press(VK_ESCAPE);
            expect(input.press(VK_RETURN)==mark,"Enter commits the original shifted symbol");
        }
    }
    input.setLayout(KeyLayout::ETen);
    expect(input.wants(VK_OEM_PLUS),"plain equals still joins the Eten syllable");
    input.press(VK_OEM_PLUS);
    expect(input.displayRuns().active==L"ㄦ","plain equals still enters ㄦ in Eten");
    input.clear();input.setLayout(KeyLayout::Standard);

    enter("SU3");input.press(VK_OEM_4);input.press(VK_DOWN);
    options=input.choices();
    expect(input.listTitle()==L"相似符號" && options.size()>5 && options[0].text==L"「" && options[1].text==L"『","Down offers left brackets after a composing left bracket");
    input.press('2');
    expect(input.preview()==L"你『" && input.press(VK_RETURN)==L"你『","choosing a related bracket replaces the old mark only");
    enter("SU3");input.press(VK_OEM_6);input.press(VK_DOWN);
    options=input.choices();
    expect(input.listTitle()==L"相似符號" && options[0].text==L"」" && options[1].text==L"』","Down offers right brackets after a composing right bracket");
    expect(input.press(VK_ESCAPE).empty() && input.preview()==L"你」","cancel keeps the original bracket");
    input.press(VK_UP);
    expect(input.listTitle().rfind(L"符號・常用",0)==0,"Up after a composing symbol opens all categories");
    input.press(VK_TAB);input.press(VK_TAB);input.press(VK_TAB);input.press('1');
    expect(input.press(VK_RETURN)==L"你←","full palette selection replaces the mark at the caret");
    enter("SU3");input.press(VK_OEM_4);enter("CL3");input.press(VK_LEFT);input.press(VK_DOWN);
    auto bracketRuns=input.displayRuns();
    expect(bracketRuns.before==L"你" && bracketRuns.active==L"「" && bracketRuns.after==L"好","in-sentence bracket preview does not duplicate the current mark");
    input.press('2');
    expect(input.press(VK_RETURN)==L"你『好","choose in the middle of the sentence without replacing the next character");

    enter("SU3");input.press(VK_OEM_4);enter("CL3");input.press(VK_LEFT);
    input.press(VK_UP);input.press(shiftKey|VK_TAB);
    const auto emojiRuns=input.displayRuns();
    expect(emojiRuns.before==L"你" && emojiRuns.active==grin && emojiRuns.after==L"好","emoji replacement previews the whole character between neighboring text");
    expect(input.press('1').empty() && input.preview()==L"你😀好" && input.caretOffset()==3,"selecting an emoji replaces one symbol and advances by two UTF-16 units");
    expect(input.press(VK_RETURN)==L"你😀好","Enter commits the whole emoji inside the sentence");
    enter("SU3");input.press(VK_OEM_4);input.press(VK_UP);input.press(shiftKey|VK_TAB);input.press('1');
    input.press(VK_BACK);
    expect(input.preview()==L"你" && input.press(VK_RETURN)==L"你","Backspace at the end deletes both units of an emoji");
    enter("SU3");input.press(VK_OEM_4);enter("CL3");input.press(VK_LEFT);
    input.press(VK_UP);input.press(shiftKey|VK_TAB);input.press('1');input.press(VK_BACK);
    expect(input.preview()==L"你好" && input.press(VK_RETURN)==L"你好","Backspace inside the sentence deletes the full emoji and keeps neighboring text");

    enter("G4RU");input.press(VK_OEM_COMMA);enter("4");
    Text whole=input.preview();
    input.press(VK_TAB);
    Text broken=input.preview();
    input.press(VK_TAB);
    expect(whole==L"世界" && broken.size()==2 && broken!=whole && input.preview()==whole,"Tab forces a break and a second Tab lifts it");
    input.clear();

    enter("SU3");input.press(VK_DOWN);input.press(VK_TAB);
    options=input.choices();
    expect(input.listTitle()==L"近音字" && std::any_of(options.begin(),options.end(),[](const Choice& c){return c.text==L"李";})
        && std::none_of(options.begin(),options.end(),[](const Choice& c){return c.text==L"你";}),"Tab in the list shows near-sounding characters");
    input.press(VK_TAB);
    expect(input.listTitle()==L"注音選字" && input.choices().front().text==L"你","Tab again returns to the same sound");
    input.clear();
    enter("YK4RU04");input.press(VK_DOWN);input.press(VK_TAB);
    expect(input.choices().front().text==L"這","a near sound that makes a word with its neighbour comes first");
    input.clear();
    enter("W83");input.press(VK_DOWN);input.press(VK_TAB);options=input.choices();
    expect(std::any_of(options.begin(),options.end(),[](const Choice& c){return c.text==L"打";}),"near sounds include a key beside the one pressed");
    input.clear();
    auto nearHas=[&](const char* keys,const wchar_t* wanted){
        enter(keys);input.press(VK_DOWN);input.press(VK_TAB);
        const auto list=input.choices();
        input.clear();
        return std::any_of(list.begin(),list.end(),[&](const Choice& c){return c.text==wanted;});
    };
    expect(nearHas("CJ8 ",L"發") && nearHas("Z8 ",L"花"),"near sounds pair ㄏㄨ before a final with ㄈ");
    expect(nearHas("2JI ",L"都"),"near sounds pair ㄡ with ㄨㄛ");
    expect(nearHas("HJ ",L"吃") && nearHas("G ",L"蘇"),"near sounds pair ㄘㄨ and ㄙㄨ with ㄔ and ㄕ");
    expect(nearHas("EK ",L"勾"),"near sounds pair ㄜ with ㄡ");
    input.clear();
    // Fast typing: keys a moment out of order, or a first-tone Space left out.
    enter("J3I");enter("CL3");
    expect(input.preview()==L"我好","a final typed just after its tone joins the syllable before");
    input.clear();
    enter("S3U");
    expect(input.preview()==L"你","a tone pressed before the last key waits for it");
    input.clear();
    enter("RUPWU0 ");
    expect(input.preview()==L"今天","a key that cannot continue a first-tone syllable starts the next one");
    input.clear();
    enter("J30 ");
    expect(input.preview()==L"午安","a final typed with its own Space stays a syllable of its own");
    input.clear();
    enter("2I");
    expect(input.displayRuns().active==L"ㄉㄛ","an initial and a final wait for the medial between them");
    enter("J");
    runs=input.displayRuns();
    expect(runs.before.empty() && runs.active==L"ㄉㄨㄛ","a medial typed after the final goes back between them");
    enter(" ");
    expect(input.preview()==L"多","and the syllable is the one meant");
    input.clear();
    enter("2JI3");
    const Text inOrder=input.preview();
    input.clear();
    enter("2IJ3");
    expect(input.preview().size()==1 && input.preview()==inOrder,"the moved medial keeps the tone typed after it");
    input.clear();
    enter("GIJ CL3");
    expect(input.preview()==L"說好","an initial that is a syllable on its own takes its keys back too");
    input.clear();
    enter("CJ8 ");
    expect(input.preview().size()==1,"keys typed in order are left alone");
    input.clear();
    // The keys of one syllable in any order.
    enter("2JI ");
    const Text many=input.preview();
    input.clear();
    for(const char* keys:{"2IJ ","J2I ","JI2 ","IJ2 "}){
        enter(keys);
        expect(input.preview()==many,"the keys of one syllable are accepted in any order");
        input.clear();
    }
    enter("LC3");
    expect(input.preview()==L"好","a final typed before its initial joins it at the tone");
    input.clear();
    enter("US3LC3");
    expect(input.press(VK_RETURN)==L"你好","each syllable of a sentence may be typed out of order");
    input.clear();
    enter("J2I3");
    expect(input.preview().size()==1,"keys out of order keep the tone typed after them");
    input.clear();
    enter("WJI ");
    const Text drag=input.preview();
    input.clear();
    enter("2WJI ");
    expect(input.preview()==drag,"a second initial replaces the first");
    input.clear();
    enter("2IK6");
    expect(input.preview()==L"得","a second final replaces the first while the keys spell nothing yet");
    input.clear();
    enter("2I ");
    expect(input.displayRuns().active==L"ㄉㄛ" && input.displayRuns().before.empty(),"keys that spell no syllable stay as typed");
    input.clear();
    enter("UWU0 ");
    expect(input.preview()==L"一天","a first-tone syllable without Space still ends before the next initial");
    input.clear();
    enter("8U6");
    expect(input.preview()==L"阿姨","and before a syllable that begins with a medial");
    input.clear();
    enter("C8J ");
    expect(input.preview().size()==2,"a medial after a finished syllable begins the next one");
    input.clear();
    enter("SU3");input.press(VK_LEFT);enter("LC3");
    expect(input.preview()==L"好你","and so may a syllable typed in the middle of a sentence");
    input.clear();
    // Spellings no syllable has are read as the syllable that is said.
    auto type=[&](std::initializer_list<WPARAM> keys){for(const WPARAM key:keys)input.press(key);};
    auto shows=[&](std::initializer_list<WPARAM> typed,std::initializer_list<WPARAM> usual){
        type(usual);
        const Text wanted=input.preview();
        input.clear();
        type(typed);
        const bool same=!wanted.empty() && input.preview()==wanted && input.displayRuns().active.empty();
        input.clear();
        return same;
    };
    expect(shows({'Z','J',VK_OEM_2,VK_SPACE},{'Z',VK_OEM_2,VK_SPACE}),"a medial that the syllable is not spelled with is dropped");
    expect(shows({'1','J','I',VK_SPACE},{'1','I',VK_SPACE}),"and so before the other final it never precedes");
    expect(shows({'A','J',VK_OEM_2,'4'},{'A',VK_OEM_2,'4'}),"and with a tone");
    expect(shows({'V','J',VK_OEM_COMMA,'6'},{'V','M',VK_OEM_COMMA,'6'}),"the rounded medial is read where the plain one cannot follow the initial");
    expect(shows({'R','J','0','4'},{'R','M','0','4'}),"with any final");
    expect(shows({'F','J','4'},{'F','M','4'}),"or none");
    expect(shows({'X','J',VK_OEM_COMMA,'4'},{'X','M',VK_OEM_COMMA,'4'}),"and after an initial that takes both medials, before the final only one of them has");
    expect(shows({'S','U','3','V','J',VK_OEM_COMMA,'6'},{'S','U','3','V','M',VK_OEM_COMMA,'6'}),"in the middle of a sentence too");
    expect(shows({'Z','J',VK_OEM_2,'S','U','3'},{'Z',VK_OEM_2,VK_SPACE,'S','U','3'}),"and when the next syllable ends it");
    expect(shows({'J',VK_OEM_2,'Z',VK_SPACE},{'Z',VK_OEM_2,VK_SPACE}),"and when its keys came out of order");
    expect(shows({'J','V',VK_OEM_COMMA,'6'},{'V','M',VK_OEM_COMMA,'6'}),"with the medial first");
    expect(shows({'V','J','6',VK_OEM_COMMA,'S','U','3'},{'V','M',VK_OEM_COMMA,'6','S','U','3'}),"or the tone a key early");
    type({'Z',VK_OEM_2,'J'});
    expect(input.displayRuns().active==L"ㄈㄥ" && input.displayRuns().before.empty(),"a medial the syllable is said without is left out when it comes last");
    input.clear();
    expect(shows({'Z',VK_OEM_2,'J',VK_SPACE},{'Z',VK_OEM_2,VK_SPACE}),"and the syllable ends as it would without it");
    expect(shows({'1','I','J',VK_SPACE},{'1','I',VK_SPACE}),"after the other final too");
    expect(shows({'Z',VK_OEM_2,'J','2','K','7'},{'Z',VK_OEM_2,VK_SPACE,'2','K','7'}),"and when the next syllable ends it");
    expect(shows({'Z',VK_OEM_2,'J','O','4'},{'Z',VK_OEM_2,VK_SPACE,'J','O','4'}),"unless the key after it goes on from the medial, which then began the next syllable");
    expect(shows({'Z',VK_OEM_2,'J','4'},{'Z',VK_OEM_2,VK_SPACE,'J','4'}),"or a tone makes the medial a syllable of its own");
    enter("ZJ ");
    expect(input.preview().size()==1 && input.preview()!=L"ㄈ","a spelling that is a syllable is left alone");
    input.clear();
    // Keys that are no syllable are not broken into a symbol and a character.
    enter("RK");
    expect(input.displayRuns().active==L"ㄐㄜ" && input.displayRuns().before.empty(),"an initial no key can follow is not taken for a symbol");
    enter("3");
    expect(input.displayRuns().active==L"ㄐㄜˇ" && input.displayRuns().before.empty(),"and the keys stay as typed at the tone");
    enter("SU3");
    expect(input.preview()==L"ㄐㄜˇ你" && input.displayRuns().active.empty(),"and do not hold back the syllable typed after them");
    input.press(VK_BACK);input.press(VK_BACK);
    expect(!input.active(),"one Backspace removes them");
    enter("S3U");
    expect(input.preview()==L"你","a tone typed a key early is still put back");
    input.clear();
    enter("R ");
    expect(input.preview()==L"ㄐ","a lone initial ended with Space is still its own symbol");
    input.clear();

    enter("SU3CL3");input.press(VK_DOWN);
    options=input.choices();
    size_t single=0;while(single<options.size() && !(options[single].count==1 && options[single].text==L"妳"))++single;
    for(size_t p=0;p<single/9;++p)input.press(VK_NEXT);
    input.press('1'+single%9);
    input.press(VK_DOWN);input.press('2');
    auto fresh=input.newWords();
    expect(fresh.size()==1 && fresh[0].reading==L"ㄋㄧˇ-ㄏㄠˇ" && fresh[0].text.size()==2 && fresh[0].text[0]==L'妳',"picked characters are offered as a new word");
    input.clear();
    enter("SU3CL3");
    expect(input.newWords().empty(),"an untouched sentence teaches no word");
    expect(input.press(shiftKey|VK_RETURN)==L"你好" && input.addedWord() && input.addedWord()->reading==L"ㄋㄧˇ-ㄏㄠˇ" && input.addedWord()->text==L"你好","Shift+Enter commits and remembers the word");
    enter("SU3");
    expect(input.press(VK_RETURN)==L"你" && !input.addedWord(),"plain Enter remembers nothing");

    // The caret: move inside the sentence, change one character, type and delete in the middle.
    auto pick=[&](const Text& wanted,size_t count){
        auto list=input.choices();
        size_t at=0;while(at<list.size() && !(list[at].text==wanted && list[at].count==count))++at;
        if(at>=list.size())return false;
        while(input.currentPage()<at/9)input.press(VK_NEXT);
        input.press('1'+at%9);return true;
    };
    input.clear();
    enter("SU3CL3A87");
    input.press(VK_LEFT);
    runs=input.displayRuns();
    expect(runs.before==L"你好" && runs.active.empty() && runs.after==L"嗎" && input.caretOffset()==2 && input.caretInside(),"Left moves the caret inside the sentence");
    input.press(VK_DOWN);
    options=input.choices();
    auto other=std::find_if(options.begin(),options.end(),[](const Choice& c){return c.count==1 && c.text!=L"好";});
    expect(input.selecting() && other!=options.end(),"Down chooses the character left of the caret");
    Text swapped=other->text;
    expect(pick(swapped,1) && input.preview()==L"你"+swapped+L"嗎","changing a middle character keeps its neighbours");
    input.press(VK_DOWN);
    options=input.choices();
    expect(options.front().text==swapped && std::all_of(options.begin(),options.end(),[](const Choice& c){return c.count==1;}),"a settled character can be chosen again");
    expect(pick(L"好",1) && input.preview()==L"你好嗎","and changed back");
    input.press(VK_RIGHT);
    expect(!input.caretInside() && input.caretOffset()==3,"Right past the last character returns to the end");
    input.press(VK_HOME);
    expect(input.caretOffset()==0 && input.displayRuns().after==L"你好嗎","Home goes to the start");
    input.clear();
    enter("SU3A87");input.press(VK_LEFT);enter("CL3");
    expect(input.preview()==L"你好嗎" && input.caretOffset()==2,"typing at the caret inserts a syllable");
    enter("C");
    runs=input.displayRuns();
    expect(runs.before==L"你好" && runs.active==L"ㄏ" && runs.after==L"嗎" && input.preview()==L"你好ㄏ嗎","the reading being typed shows at the caret");
    input.press(VK_BACK);input.press(VK_BACK);
    expect(input.preview()==L"你嗎" && input.caretOffset()==1,"Backspace removes the syllable before the caret");
    input.press(VK_DELETE);
    expect(input.preview()==L"你" && !input.caretInside(),"Delete removes the syllable after the caret");
    input.clear();
    enter("SU3CL3A87");input.press(VK_END);
    options=input.choices();
    expect(input.selecting() && options.front().text==L"嗎","End chooses the last character");
    other=std::find_if(options.begin(),options.end(),[](const Choice& c){return c.count==1 && c.text!=L"嗎";});
    swapped=other==options.end()?Text():other->text;
    expect(!swapped.empty() && pick(swapped,1) && input.preview()==L"你好"+swapped,"and leaves the words before it alone");
    expect(input.press(VK_RETURN)==L"你好"+swapped,"the edited sentence commits whole");
    input.press(VK_OEM_3);input.press(VK_TAB);
    expect(input.listTitle().rfind(L"符號・標點",0)==0 && input.press('1')==L"，","Tab in the symbol list moves to punctuation and can select its first entry");

    input.clear();
    enter("T");input.press(VK_OEM_1);enter("6JP61P3");
    expect(input.preview()==L"長文本","the more common of two same-sounding characters is chosen");
    input.press(VK_DOWN);options=input.choices();
    auto longer=std::find_if(options.begin(),options.end(),[](const Choice& c){return c.text==L"長";});
    auto often=std::find_if(options.begin(),options.end(),[](const Choice& c){return c.text==L"常";});
    expect(longer!=options.end() && often!=options.end() && longer<often,"and the list offers them in that order");
    input.clear();
    input.setPreferences(std::make_shared<const Preferences>(Preferences{{{L"^",L"ㄋㄧˇ"},L"妳"}}));
    enter("SU3");
    expect(input.preview()==L"妳","a choice made at the start of a sentence is remembered");
    enter("CL3");
    expect(input.preview()==L"你好","but it does not break a word that starts the sentence");
    input.clear();input.setPreferences(std::make_shared<const Preferences>());
    enter("SU3");input.press(VK_DOWN);
    options=input.choices();
    size_t second=0;while(second<options.size() && !(options[second].count==1 && options[second].text==L"妳"))++second;
    while(input.currentPage()<second/9)input.press(VK_NEXT);
    input.press('1'+second%9);
    auto opening=input.corrections();
    expect(opening.size()==1 && opening[0].key.first==L"^" && opening[0].choice==L"妳","choosing the first character records a correction for the start");
    // Characters picked before, in any sentence, come first among the single characters in the list.
    input.clear();input.setPreferences(std::make_shared<const Preferences>());
    enter("SU3");input.press(VK_DOWN);
    options=input.choices();
    const Text rare=options.size()>4?options[4].text:Text();
    expect(options.size()>4 && options[4].count==1 && rare!=L"你","the list has a less common character to pick");
    input.press(VK_ESCAPE);input.clear();
    input.setFavorites(std::make_shared<const Favorites>(Favorites{{L"ㄋㄧˇ",{{rare,1}}}}));
    enter("SU3");
    expect(input.preview()==L"你","one pick does not change the character shown");
    input.press(VK_DOWN);options=input.choices();
    expect(options.size()>1 && options[0].text==L"你" && options[1].text==rare,"a character picked once comes right after the first one in the list");
    input.press('2');
    auto again=input.corrections();
    expect(again.size()==1 && again[0].choice==rare,"picking it from its new place still counts as a pick");
    input.clear();
    const Text later=options.size()>6?options[6].text:Text();
    input.setFavorites(std::make_shared<const Favorites>(Favorites{{L"ㄋㄧˇ",{{later,1},{rare,3}}}}));
    enter("SU3");input.press(VK_DOWN);options=input.choices();
    expect(options.size()>2 && options[1].text==later && options[2].text==rare,"the latest pick comes first, then earlier ones");
    input.press('1');
    auto back=input.corrections();
    expect(back.size()==1 && back[0].choice==L"你","going back to the usual character counts too, so the earlier pick was a slip");
    input.clear();
    input.setFavorites(std::make_shared<const Favorites>(Favorites{{L"ㄋㄧˇ",{{rare,2}}}}));
    enter("SU3");
    expect(input.preview()==L"你","picks in other sentences do not change the sentence, only the list");
    input.clear();input.setFavorites(nullptr);
    // Words the user adds while a program is open replace the ones added before, and removing one brings back the bundled word.
    input.setUserWords(d.withUserWords({{L"ㄋㄧˇ-ㄏㄠˇ",L"妳好",userPhraseScore}}));
    enter("SU3CL3");
    expect(input.preview()==L"妳好","a word added while the program runs is used at once");
    input.clear();
    Input otherService=input; // Both views share the same bundled dictionary.
    input.setUserWords(d.withUserWords({{L"ㄋㄧˇ-ㄏㄠˇ",L"你好",userPhraseScore}}));
    enter("SU3CL3");
    expect(input.preview()==L"你好","replacing the added words drops the ones left out");
    input.clear();
    input.setUserWords(d.withUserWords({}));
    for(const char k:std::string("SU3CL3"))otherService.press(WPARAM(k));
    expect(otherService.preview()==L"妳好","refreshing or retiring a user-word snapshot cannot change another active view");
    {
        auto bucket=d.phrases.find(L"ㄋㄧˇ-ㄏㄠˇ");
        auto count=[&](const Text& text){return bucket==d.phrases.end()?0:std::count_if(bucket->second.begin(),bucket->second.end(),[&](const Term& t){return t.text==text && t.score!=userPhraseScore;});};
        expect(count(L"你好")==1 && count(L"妳好")==1 && bucket->second.front().text==L"你好","removing added words that were also bundled keeps the bundled ones as they were");
    }
    enter("SU3CL3");
    expect(input.preview()==L"你好","and the sentence is as before");
    input.clear();
    input.clear();input.setPreferences(nullptr);
    enter("SU3CL3A87");
    expect(input.wants(controlKey|'2') && !input.wants(controlKey|'4') && input.press(controlKey|'2').empty()
        && input.addedWord() && input.addedWord()->text==L"好嗎" && input.addedWord()->reading==L"ㄏㄠˇ-ㄇㄚ˙" && input.preview()==L"你好嗎" && input.active(),
        "Ctrl with a digit keeps the characters before the caret as a word");
    expect(input.press(VK_RETURN)==L"你好嗎" && input.committedSentence() && input.committedSentence()->codes==L"sca" && !input.addedWord(),"a committed sentence carries its first keys");
    enter("SU3");
    expect(input.press(VK_RETURN)==L"你" && !input.committedSentence(),"a single character is not kept as a sentence");
    input.setSentences(std::make_shared<const std::vector<Sentence>>(std::vector<Sentence>{{L"scajb",L"你好嗎我們"},{L"sca",L"你好嗎"},{L"jb",L"我們"}}));
    enter("SC");
    expect(input.displayRuns().active==L"ㄋㄏ" && !input.selecting(),"first keys show as they are typed");
    input.press(VK_SPACE);
    options=input.choices();
    expect(input.selecting() && input.listTitle()==L"打過的句子" && options.size()==2 && options[0].text==L"你好嗎我們" && options[1].text==L"你好嗎","Space recalls sentences that begin with those keys");
    expect(input.press('2')==L"你好嗎" && !input.active() && input.committedSentence() && input.committedSentence()->codes==L"sca","choosing one commits it and refreshes it");
    enter("SCA");input.press(VK_SPACE);input.press(VK_ESCAPE);
    expect(input.active() && !input.selecting(),"Escape closes the list and keeps the keys");
    input.clear();
    enter("SU3");input.press(VK_SPACE);
    expect(!input.selecting() || input.listTitle()!=L"打過的句子","ordinary typing is not taken for a recall");
    input.clear();input.setSentences(nullptr);

    {
        // Word pairs: a word that often follows another is preferred even when a more common one fits.
        wchar_t temp[MAX_PATH];GetTempPathW(MAX_PATH,temp);
        Text file=Text(temp)+L"tingzi-pairs-test.txt";
        {std::ofstream out(file,std::ios::binary);out<<narrow(L"常\t文本\t3.00\nbroken line\n你\t好\t0\n");}
        Dictionary paired;paired.load(Text(argv[1])+L"\\");paired.loadPairs(file);DeleteFileW(file.c_str());
        Input custom(paired);custom.setSegmenter(Segmenter::Path);custom.setLayout(KeyLayout::Standard);custom.setSimplifiedOutput(false);
        custom.press('T');custom.press(VK_OEM_1);for(const char* k="6JP61P3";*k;++k)custom.press((WPARAM)*k);
        expect(custom.preview()==L"常文本","a word pair outweighs the more common single character");
        custom.clear();
        custom.press('T');custom.press(VK_OEM_1);custom.press('6');
        expect(custom.preview()==L"長","and without the following word the common character stays");
        custom.clear();
        for(const char* k="SU3CL3A87";*k;++k)custom.press((WPARAM)*k);
        expect(custom.press(VK_RETURN)==L"你好嗎","sentences without a listed pair convert as before");
    }
    {
        wchar_t temp[MAX_PATH];GetTempPathW(MAX_PATH,temp);
        Text file=Text(temp)+L"tingzi-templates-test.txt";
        {std::ofstream out(file,std::ios::binary);out<<narrow(L"ㄋㄧˇ-ㄏㄠˇ\t您好，這是範本\nno tab here\n");}
        Dictionary own;own.load(Text(argv[1])+L"\\");own.loadTemplates(file);DeleteFileW(file.c_str());
        Input custom(own);custom.setSegmenter(Segmenter::Path);custom.setLayout(KeyLayout::Standard);custom.setSimplifiedOutput(false);
        for(const char* k="SU3CL3";*k;++k)custom.press((WPARAM)*k);
        auto offered=custom.preview();custom.press(VK_DOWN);
        auto list=custom.choices();
        auto entry=std::find_if(list.begin(),list.end(),[](const Choice& c){return c.text==L"您好，這是範本";});
        expect(offered==L"你好" && entry!=list.end(),"a template is offered in the list but not chosen by itself");
        size_t at=size_t(entry-list.begin());
        for(size_t p=0;p<at/9;++p)custom.press(VK_NEXT);
        custom.press('1'+at%9);
        expect(custom.press(VK_RETURN)==L"您好，這是範本","choosing the template commits its text");
    }
    {
        wchar_t temp[MAX_PATH];GetTempPathW(MAX_PATH,temp);
        Text file=Text(temp)+L"tingzi-user-phrases-test.txt";
        {std::ofstream out(file,std::ios::binary);out<<"\xE3\x84\x8B\xE3\x84\xA7\xCB\x87-\xE3\x84\x8F\xE3\x84\xA0\xCB\x87 \xE6\x93\xAC\xE5\xA5\xBD -1.0\nbroken line\n";}
        Dictionary own;own.load(Text(argv[1])+L"\\");own.loadUser(file);DeleteFileW(file.c_str());
        Input custom(own);custom.setSegmenter(Segmenter::Path);custom.setLayout(KeyLayout::Standard);custom.setSimplifiedOutput(false);
        for(const char* k="SU3CL3";*k;++k)custom.press((WPARAM)*k);
        expect(custom.press(VK_RETURN)==L"擬好","a user phrase outranks the bundled word");
    }
    {
        // Characters in doubt: marked, and Shift+Tab goes from one to the next.
        Input custom(d);custom.setSegmenter(Segmenter::Path);custom.setLayout(KeyLayout::Standard);custom.setSimplifiedOutput(false);
        auto type=[&](const char* keys){for(const char* k=keys;*k;++k)custom.press((WPARAM)*k);};
        const WPARAM jump=shiftKey|VK_TAB;
        expect(!custom.wants(jump),"Shift+Tab belongs to the program when nothing is being typed");
        type("5 ");
        expect(custom.doubts().empty(),"one syllable on its own is not marked");
        custom.clear();type("SU3CL3");
        expect(custom.doubts().empty() && custom.wants(jump),"a clear word is not marked");
        custom.press(jump);
        expect(!custom.selecting() && custom.preview()==L"你好","Shift+Tab with nothing in doubt changes nothing");
        custom.clear();type("5K45 ");
        auto found=custom.doubts();
        expect(found.size()==1 && found[0].at==1 && found[0].count==1 && found[0].text==L"隻" && found[0].other==L"支","two characters equally likely are in doubt");
        auto marked=custom.displayRuns();
        expect(marked.before==L"這隻" && marked.doubtsBefore==std::vector<std::pair<size_t,size_t>>{{1,1}} && marked.doubtsAfter.empty(),"the character in doubt is marked where it shows");
        custom.press(VK_HOME);marked=custom.displayRuns();
        expect(marked.doubtsBefore.empty() && marked.doubtsAfter==std::vector<std::pair<size_t,size_t>>{{1,1}},"the mark follows the text after the caret");
        custom.clear();type("5K45 ");custom.press(jump);
        auto list=custom.choices();
        expect(custom.selecting() && list.size()>2 && list[0].text==L"隻" && list[1].text==L"支","the list starts with the text shown and the runner-up");
        custom.press('2');
        expect(!custom.selecting() && custom.preview()==L"這支" && custom.doubts().empty(),"a choice settles the doubt");
        custom.clear();type("5K45 ");custom.press(jump);custom.press('1');
        expect(custom.preview()==L"這隻" && custom.doubts().empty(),"keeping the text shown settles it too");
        auto sister=[&]{
            custom.clear();type("W8 G4JI32K7");
            for(int i=0;i<2;++i){type("RU");custom.press(VK_OEM_COMMA);type("3");}
        };
        sister();found=custom.doubts();
        expect(custom.preview()==L"他是我的姊姊" && found.size()==2 && found[0].at==0 && found[1].at==4 && found[1].count==2 && found[1].other==L"姐姐","characters that change together are one stretch");
        custom.press(jump);auto runs=custom.displayRuns();
        expect(runs.active==L"他" && runs.before.empty() && runs.after==L"是我的姊姊","Shift+Tab opens the first doubt");
        custom.press(jump);runs=custom.displayRuns();
        expect(runs.before==L"他是我的" && runs.active==L"姊姊" && custom.choices()[1].text==L"姐姐","again goes to the next one");
        custom.press(jump);
        expect(custom.displayRuns().active==L"他","after the last it starts over");
        custom.press('1');
        expect(custom.doubts().size()==1 && custom.preview()==L"他是我的姊姊","keeping one leaves the others in doubt");
        custom.press(jump);custom.press('2');
        expect(custom.doubts().empty() && custom.press(VK_RETURN)==L"他是我的姐姐","and only the chosen stretch changes");
        custom.setPreferences(std::make_shared<const Preferences>());
        type("5K45 ");custom.press(jump);custom.press('2');
        const auto edits=custom.corrections();
        expect(edits.size()==1 && edits[0].key==LearnKey{L"這",L"ㄓ"} && edits[0].choice==L"支","a fix made this way is learned like any other");
        custom.clear();custom.setPreferences(std::make_shared<const Preferences>(Preferences{{{L"這",L"ㄓ"},L"支"}}));
        type("5K45 ");
        expect(custom.preview()==L"這支" && custom.doubts().empty(),"what the user taught is not marked");
        custom.clear();
    }
    {
        // Dealing with one stretch in doubt leaves the rest of the sentence and the other marks alone.
        // Which words go together matters here, so the word pairs are loaded as they are when typing.
        Dictionary full;full.load(Text(argv[1])+L"\\");full.loadPairs(Text(argv[1])+L"\\"+L"pairs.txt");
        const WPARAM jump=shiftKey|VK_TAB;
        auto typed=[&](Segmenter mode,const char* keys,bool shorter){
            Input made(full);made.setSegmenter(mode);made.setLayout(KeyLayout::Standard);made.setSimplifiedOutput(false);
            for(const char* k=keys;*k;++k)made.press(*k==';'?VK_OEM_1:*k=='/'?VK_OEM_2:WPARAM(*k));
            if(shorter)made.press(VK_TAB);
            return made;
        };
        const std::pair<const char*,const wchar_t*> sentences[]={
            {"EJ35K62K72U4Z; UL4M/4G6EL EJ42U/4",L"骨折的地方要用石膏固定"},
            {"FU65J/ DL3DJ942L4XK7",L"期中考快到了"},
            {"U G/ RU04U4YJI4CK6H6EJ/45P4RU03T86",L"醫生建議作核磁共振檢查"},
        };
        for(const Segmenter mode:{Segmenter::Path,Segmenter::Staged})for(const auto& [keys,text]:sentences)for(const bool shorter:{false,true}){
            const Input start=typed(mode,keys,shorter);
            const Text sentence=start.preview();
            const auto marks=start.doubts();
            if(mode==Segmenter::Path)expect(!marks.empty() && (shorter || sentence==text),"the sentence has something in doubt");
            for(size_t i=0;i<marks.size();++i){
                Input open=start;
                for(size_t n=0;n<=i;++n)open.press(jump);
                const auto shown=open.displayRuns();
                expect(shown.before+shown.active+shown.after==sentence,"opening the list changes nothing in the sentence");
                Input kept=open,changed=open,similar=open,back=open;
                kept.press('1');
                expect(kept.preview()==sentence,"keeping the text shown changes nothing in the sentence");
                const auto left=kept.doubts();
                bool others=left.size()+1==marks.size();
                for(size_t n=0,m=0;others && n<marks.size();++n)if(n!=i){others=left[m].at==marks[n].at && left[m].text==marks[n].text && left[m].other==marks[n].other;++m;}
                if(mode==Segmenter::Path)expect(others,"the other marks stay as they were");
                changed.press('2');
                Text wanted=sentence;wanted.replace(marks[i].at,marks[i].count,marks[i].other);
                expect(changed.preview()==wanted,"the runner-up replaces only the text it was offered for");
                similar.press(VK_TAB);similar.press('1');
                expect(similar.preview().substr(0,marks[i].at)==sentence.substr(0,marks[i].at) && similar.preview().substr(marks[i].at+1)==sentence.substr(marks[i].at+1),"a near-sounding character replaces only one");
                back.press('1');back.press(VK_BACK);
                if(marks[i].at+marks[i].count<sentence.size())expect(back.preview().size()+1==sentence.size(),"Backspace still deletes the last character at once");
            }
        }
        // 醫生建議作核磁共振檢查: keeping 醫 holds what follows it; Tab still shortens the next free word.
        Input shorter=typed(Segmenter::Path,"U G/ RU04U4YJI4CK6H6EJ/45P4RU03T86",false);
        shorter.press(jump);shorter.press('1');
        const Text beforeTab=shorter.preview();
        bool moved=false;
        for(int i=0;i<4;++i){shorter.press(VK_TAB);if(shorter.preview()!=beforeTab)moved=true;}
        expect(moved,"Tab still forces a word break after text was kept");
        // The caret between two characters in doubt together splits their line.
        Input split(full);split.setSegmenter(Segmenter::Path);split.setLayout(KeyLayout::Standard);
        for(const char* k="2K7RU,3RU,3";*k;++k)split.press(*k==','?VK_OEM_COMMA:WPARAM(*k));
        split.press(VK_LEFT);
        const auto halves=split.displayRuns();
        using Marks=std::vector<std::pair<size_t,size_t>>;
        expect(halves.doubtsBefore==Marks{{1,1}} && halves.doubtsAfter==Marks{{0,1}},"the caret inside a stretch leaves its line on both sides");
    }
    return 0;
}
