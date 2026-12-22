#pragma once
#include "profile.h"
#include <algorithm>
#include <inputscope.h>
#include <vector>
// Part of a TestContext's text, for edits that must not touch the rest of it.
class TestRange final:public ITfRange {
    long refs=1;
    std::wstring& text;
    const bool& rejectText;
    size_t from,to;
    HRESULT move(size_t& end,LONG by,LONG* moved){
        const LONG at=std::clamp<LONG>(LONG(end)+by,0,LONG(text.size()));
        if(moved)*moved=at-LONG(end);
        end=size_t(at);return S_OK;
    }
public:
    TestRange(std::wstring& all,const bool& reject,size_t begin,size_t end):text(all),rejectText(reject),from(begin),to(end){}
    STDMETHODIMP QueryInterface(REFIID iid,void** out) override {
        if(!out)return E_POINTER;
        *out=nullptr;if(iid!=IID_IUnknown && iid!=IID_ITfRange)return E_NOINTERFACE;
        *out=static_cast<ITfRange*>(this);AddRef();return S_OK;
    }
    STDMETHODIMP_(ULONG) AddRef() override{return InterlockedIncrement(&refs);}
    STDMETHODIMP_(ULONG) Release() override{const long n=InterlockedDecrement(&refs);if(!n)delete this;return n;}
    STDMETHODIMP GetText(TfEditCookie,DWORD,WCHAR* out,ULONG most,ULONG* got) override {
        *got=ULONG(std::min<size_t>(to-from,most));text.copy(out,*got,from);return S_OK;
    }
    STDMETHODIMP SetText(TfEditCookie,DWORD,const WCHAR* value,LONG count) override {
        if(rejectText)return E_FAIL;
        text.replace(from,to-from,value,size_t(count));to=from+size_t(count);return S_OK;
    }
    STDMETHODIMP GetFormattedText(TfEditCookie,IDataObject**) override {return E_NOTIMPL;}
    STDMETHODIMP GetEmbedded(TfEditCookie,REFGUID,REFIID,IUnknown**) override {return E_NOTIMPL;}
    STDMETHODIMP InsertEmbedded(TfEditCookie,DWORD,IDataObject*) override {return E_NOTIMPL;}
    // Moving one end past the other takes both along, as in a real range.
    STDMETHODIMP ShiftStart(TfEditCookie,LONG by,LONG* moved,const TF_HALTCOND*) override {const HRESULT hr=move(from,by,moved);to=std::max(from,to);return hr;}
    STDMETHODIMP ShiftEnd(TfEditCookie,LONG by,LONG* moved,const TF_HALTCOND*) override {const HRESULT hr=move(to,by,moved);from=std::min(from,to);return hr;}
    STDMETHODIMP ShiftStartToRange(TfEditCookie,ITfRange*,TfAnchor) override {return E_NOTIMPL;}
    STDMETHODIMP ShiftEndToRange(TfEditCookie,ITfRange*,TfAnchor) override {return E_NOTIMPL;}
    STDMETHODIMP ShiftStartRegion(TfEditCookie,TfShiftDir,BOOL*) override {return E_NOTIMPL;}
    STDMETHODIMP ShiftEndRegion(TfEditCookie,TfShiftDir,BOOL*) override {return E_NOTIMPL;}
    STDMETHODIMP IsEmpty(TfEditCookie,BOOL* empty) override {*empty=from==to;return S_OK;}
    STDMETHODIMP Collapse(TfEditCookie,TfAnchor where) override {if(where==TF_ANCHOR_START)to=from;else from=to;return S_OK;}
    STDMETHODIMP IsEqualStart(TfEditCookie,ITfRange*,TfAnchor,BOOL*) override {return E_NOTIMPL;}
    STDMETHODIMP IsEqualEnd(TfEditCookie,ITfRange*,TfAnchor,BOOL*) override {return E_NOTIMPL;}
    STDMETHODIMP CompareStart(TfEditCookie,ITfRange*,TfAnchor,LONG*) override {return E_NOTIMPL;}
    STDMETHODIMP CompareEnd(TfEditCookie,ITfRange*,TfAnchor,LONG*) override {return E_NOTIMPL;}
    STDMETHODIMP AdjustForInsert(TfEditCookie,ULONG,BOOL*) override {return E_NOTIMPL;}
    STDMETHODIMP GetGravity(TfGravity*,TfGravity*) override {return E_NOTIMPL;}
    STDMETHODIMP SetGravity(TfEditCookie,TfGravity,TfGravity) override {return E_NOTIMPL;}
    STDMETHODIMP Clone(ITfRange** out) override {*out=new TestRange(text,rejectText,from,to);return S_OK;}
    STDMETHODIMP GetContext(ITfContext**) override {return E_NOTIMPL;}
};
// Says a field takes ordinary text, so the input method may use what it has learned there.
class TestPlainScope final:public ITfReadOnlyProperty,public ITfInputScope {
    long refs=1;
public:
    STDMETHODIMP QueryInterface(REFIID iid,void** out) override {
        if(!out)return E_POINTER;
        *out=nullptr;
        if(iid==IID_IUnknown || iid==IID_ITfReadOnlyProperty)*out=static_cast<ITfReadOnlyProperty*>(this);
        else if(iid==__uuidof(ITfInputScope))*out=static_cast<ITfInputScope*>(this);
        else return E_NOINTERFACE;
        AddRef();return S_OK;
    }
    STDMETHODIMP_(ULONG) AddRef() override{return InterlockedIncrement(&refs);}
    STDMETHODIMP_(ULONG) Release() override{const long n=InterlockedDecrement(&refs);if(!n)delete this;return n;}
    STDMETHODIMP GetType(GUID*) override {return E_NOTIMPL;}
    STDMETHODIMP EnumRanges(TfEditCookie,IEnumTfRanges**,ITfRange*) override {return E_NOTIMPL;}
    STDMETHODIMP GetValue(TfEditCookie,ITfRange*,VARIANT* value) override {
        value->vt=VT_UNKNOWN;value->punkVal=static_cast<ITfInputScope*>(this);AddRef();return S_OK;
    }
    STDMETHODIMP GetContext(ITfContext**) override {return E_NOTIMPL;}
    STDMETHODIMP GetInputScopes(InputScope** types,UINT* count) override {
        *types=static_cast<InputScope*>(CoTaskMemAlloc(sizeof(InputScope)));
        if(!*types)return E_OUTOFMEMORY;
        **types=IS_DEFAULT;*count=1;return S_OK;
    }
    STDMETHODIMP GetPhrase(BSTR**,UINT*) override {return E_NOTIMPL;}
    STDMETHODIMP GetRegularExpression(BSTR*) override {return E_NOTIMPL;}
    STDMETHODIMP GetSRGS(BSTR*) override {return E_NOTIMPL;}
    STDMETHODIMP GetXML(BSTR*) override {return E_NOTIMPL;}
};
class TestContext final:public ITfContext,public ITfInsertAtSelection,public ITfContextComposition,public ITfComposition,public ITfRange,public ITfSource {
public:
    std::wstring text;
    int ended=0,selectionWrites=0;
    bool rejectAsync=false;
    bool rejectSync=false;
    bool rejectText=false;
    bool plainScope=false;
    std::vector<ComPtr<ITfEditSession>> queued;
    STDMETHODIMP QueryInterface(REFIID iid,void** out) override {
        if(!out)return E_POINTER;
        *out=nullptr;
        if(iid==IID_ITfContext)*out=static_cast<ITfContext*>(this);
        if(iid==IID_ITfInsertAtSelection)*out=static_cast<ITfInsertAtSelection*>(this);
        if(iid==IID_ITfContextComposition)*out=static_cast<ITfContextComposition*>(this);
        if(iid==IID_ITfComposition)*out=static_cast<ITfComposition*>(this);
        if(iid==IID_ITfRange)*out=static_cast<ITfRange*>(this);
        if(iid==IID_ITfSource)*out=static_cast<ITfSource*>(this);
        if(iid==IID_IUnknown)*out=static_cast<ITfContext*>(this);
        if(!*out)return E_NOINTERFACE;
        AddRef();return S_OK;
    }
    STDMETHODIMP_(ULONG) AddRef() override{return 2;}
    STDMETHODIMP_(ULONG) Release() override{return 1;}
    void flush(){auto pending=std::move(queued);queued.clear();for(auto& session:pending)session->DoEditSession(1);}
    STDMETHODIMP RequestEditSession(TfClientId tid, ITfEditSession *pes, DWORD dwFlags, HRESULT *phrSession) override {if(dwFlags&TF_ES_SYNC){if(rejectSync){*phrSession=E_FAIL;return E_FAIL;}*phrSession=pes->DoEditSession(1);}else{if(rejectAsync){*phrSession=E_FAIL;return E_FAIL;}queued.emplace_back(pes);*phrSession=TF_S_ASYNC;}return S_OK;}
    STDMETHODIMP InWriteSession(TfClientId tid, BOOL *pfWriteSession) override {return E_NOTIMPL;}
    STDMETHODIMP GetSelection(TfEditCookie ec, ULONG ulIndex, ULONG ulCount, TF_SELECTION *pSelection, ULONG *pcFetched) override {return E_NOTIMPL;}
    STDMETHODIMP SetSelection(TfEditCookie ec, ULONG ulCount, const TF_SELECTION *pSelection) override {++selectionWrites;return S_OK;}
    STDMETHODIMP GetStart(TfEditCookie ec, ITfRange **ppStart) override {return E_NOTIMPL;}
    STDMETHODIMP GetEnd(TfEditCookie ec, ITfRange **ppEnd) override {return E_NOTIMPL;}
    STDMETHODIMP GetActiveView(ITfContextView **ppView) override {return E_NOTIMPL;}
    STDMETHODIMP EnumViews(IEnumTfContextViews **ppEnum) override {return E_NOTIMPL;}
    STDMETHODIMP GetStatus(TF_STATUS *pdcs) override {return E_NOTIMPL;}
    STDMETHODIMP GetProperty(REFGUID guidProp, ITfProperty **ppProp) override {return E_NOTIMPL;}
    STDMETHODIMP GetAppProperty(REFGUID guidProp, ITfReadOnlyProperty **ppProp) override {if(!plainScope)return E_NOTIMPL;*ppProp=new TestPlainScope;return S_OK;}
    STDMETHODIMP TrackProperties(const GUID **prgProp, ULONG cProp, const GUID **prgAppProp, ULONG cAppProp, ITfReadOnlyProperty **ppProperty) override {return E_NOTIMPL;}
    STDMETHODIMP EnumProperties(IEnumTfProperties **ppEnum) override {return E_NOTIMPL;}
    STDMETHODIMP GetDocumentMgr(ITfDocumentMgr **ppDm) override {return E_NOTIMPL;}
    STDMETHODIMP CreateRangeBackup(TfEditCookie ec, ITfRange *pRange, ITfRangeBackup **ppBackup) override {return E_NOTIMPL;}
    STDMETHODIMP InsertTextAtSelection(TfEditCookie ec, DWORD dwFlags, const WCHAR *pchText, LONG cch, ITfRange **ppRange) override {*ppRange=static_cast<ITfRange*>(this);AddRef();return S_OK;}
    STDMETHODIMP InsertEmbeddedAtSelection(TfEditCookie ec, DWORD dwFlags, IDataObject *pDataObject, ITfRange **ppRange) override {return E_NOTIMPL;}
    STDMETHODIMP StartComposition(TfEditCookie ecWrite, ITfRange *pCompositionRange, ITfCompositionSink *pSink, ITfComposition **ppComposition) override {*ppComposition=static_cast<ITfComposition*>(this);AddRef();return S_OK;}
    STDMETHODIMP EnumCompositions(IEnumITfCompositionView **ppEnum) override {return E_NOTIMPL;}
    STDMETHODIMP FindComposition(TfEditCookie ecRead, ITfRange *pTestRange, IEnumITfCompositionView **ppEnum) override {return E_NOTIMPL;}
    STDMETHODIMP TakeOwnership(TfEditCookie ecWrite, ITfCompositionView *pComposition, ITfCompositionSink *pSink, ITfComposition **ppComposition) override {return E_NOTIMPL;}
    STDMETHODIMP GetRange(ITfRange **ppRange) override {*ppRange=static_cast<ITfRange*>(this);AddRef();return S_OK;}
    STDMETHODIMP ShiftStart(TfEditCookie ecWrite, ITfRange *pNewStart) override {return E_NOTIMPL;}
    STDMETHODIMP ShiftEnd(TfEditCookie ecWrite, ITfRange *pNewEnd) override {return E_NOTIMPL;}
    STDMETHODIMP EndComposition(TfEditCookie ecWrite) override {++ended;return S_OK;}
    STDMETHODIMP GetText(TfEditCookie ec, DWORD dwFlags, WCHAR *pchText, ULONG cchMax, ULONG *pcch) override {
        *pcch=ULONG(std::min<size_t>(text.size(),cchMax));text.copy(pchText,*pcch);return S_OK;
    }
    STDMETHODIMP SetText(TfEditCookie ec, DWORD dwFlags, const WCHAR *pchText, LONG cch) override {if(rejectText)return E_FAIL;text.assign(pchText,cch);return S_OK;}
    STDMETHODIMP GetFormattedText(TfEditCookie ec, IDataObject **ppDataObject) override {return E_NOTIMPL;}
    STDMETHODIMP GetEmbedded(TfEditCookie ec, REFGUID rguidService, REFIID riid, IUnknown **ppunk) override {return E_NOTIMPL;}
    STDMETHODIMP InsertEmbedded(TfEditCookie ec, DWORD dwFlags, IDataObject *pDataObject) override {return E_NOTIMPL;}
    STDMETHODIMP ShiftStart(TfEditCookie ec, LONG cchReq, LONG *pcch, const TF_HALTCOND *pHalt) override {return E_NOTIMPL;}
    STDMETHODIMP ShiftEnd(TfEditCookie ec, LONG cchReq, LONG *pcch, const TF_HALTCOND *pHalt) override {return E_NOTIMPL;}
    STDMETHODIMP ShiftStartToRange(TfEditCookie ec, ITfRange *pRange, TfAnchor aPos) override {return E_NOTIMPL;}
    STDMETHODIMP ShiftEndToRange(TfEditCookie ec, ITfRange *pRange, TfAnchor aPos) override {return E_NOTIMPL;}
    STDMETHODIMP ShiftStartRegion(TfEditCookie ec, TfShiftDir dir, BOOL *pfNoRegion) override {return E_NOTIMPL;}
    STDMETHODIMP ShiftEndRegion(TfEditCookie ec, TfShiftDir dir, BOOL *pfNoRegion) override {return E_NOTIMPL;}
    STDMETHODIMP IsEmpty(TfEditCookie ec, BOOL *pfEmpty) override {return E_NOTIMPL;}
    STDMETHODIMP Collapse(TfEditCookie ec, TfAnchor aPos) override {return S_OK;}
    STDMETHODIMP IsEqualStart(TfEditCookie ec, ITfRange *pWith, TfAnchor aPos, BOOL *pfEqual) override {return E_NOTIMPL;}
    STDMETHODIMP IsEqualEnd(TfEditCookie ec, ITfRange *pWith, TfAnchor aPos, BOOL *pfEqual) override {return E_NOTIMPL;}
    STDMETHODIMP CompareStart(TfEditCookie ec, ITfRange *pWith, TfAnchor aPos, LONG *plResult) override {return E_NOTIMPL;}
    STDMETHODIMP CompareEnd(TfEditCookie ec, ITfRange *pWith, TfAnchor aPos, LONG *plResult) override {return E_NOTIMPL;}
    STDMETHODIMP AdjustForInsert(TfEditCookie ec, ULONG cchInsert, BOOL *pfInsertOk) override {return E_NOTIMPL;}
    STDMETHODIMP GetGravity(TfGravity *pgStart, TfGravity *pgEnd) override {return E_NOTIMPL;}
    STDMETHODIMP SetGravity(TfEditCookie ec, TfGravity gStart, TfGravity gEnd) override {return E_NOTIMPL;}
    STDMETHODIMP Clone(ITfRange **ppClone) override {*ppClone=new TestRange(text,rejectText,0,text.size());return S_OK;}
    STDMETHODIMP GetContext(ITfContext **ppContext) override {return E_NOTIMPL;}
    STDMETHODIMP AdviseSink(REFIID riid, IUnknown *punk, DWORD *pdwCookie) override {*pdwCookie=1;return S_OK;}
    STDMETHODIMP UnadviseSink(DWORD dwCookie) override {return S_OK;}
};
