#pragma once
#include "service.h"
#include "protocol.h"
#include "diagnostics.h"

// TSF may re-enter the text store to acquire a lock before notifying us.
// Keep the two nearest caller categories across TSF boundaries, never raw
// addresses, paths or stack frames. A caller is evidence, not a root cause.
inline DWORD termination_callers() {
    void *frames[40]{};
    USHORT count = CaptureStackBackTrace(0, ARRAYSIZE(frames), frames, nullptr);
    HMODULE tsf = GetModuleHandleW(L"msctf.dll");
    HMODULE framework = GetModuleHandleW(L"TextInputFramework.dll");
    bool in_tsf = false;
    DWORD callers = 0;
    for (USHORT i = 0; i < count; ++i) {
        MEMORY_BASIC_INFORMATION mem{};
        if (!VirtualQuery(frames[i], &mem, sizeof(mem)) || mem.Type != MEM_IMAGE)
            continue;
        auto base = static_cast<HMODULE>(mem.AllocationBase);
        if (base == tsf || base == framework) {
            in_tsf = true;
            continue;
        }
        if (!in_tsf)
            continue;
        in_tsf = false;
        DWORD source = LV_SOURCE_OTHER;
        if (base == GetModuleHandleW(nullptr))
            source = LV_SOURCE_HOST;
        else if (base == instance)
            source = LV_SOURCE_SELF;
        else if (base == GetModuleHandleW(L"chrome.dll") || base == GetModuleHandleW(L"msedge.dll"))
            source = LV_SOURCE_CHROMIUM;
        else if (base == GetModuleHandleW(L"msftedit.dll") || base == GetModuleHandleW(L"riched20.dll"))
            source = LV_SOURCE_RICHEDIT;
        else if (base == GetModuleHandleW(L"ChsIME.dll") || base == GetModuleHandleW(L"imm32.dll"))
            source = LV_SOURCE_IME;
        else if (base == GetModuleHandleW(L"user32.dll") || base == GetModuleHandleW(L"ntdll.dll") ||
                 base == GetModuleHandleW(L"combase.dll"))
            source = LV_SOURCE_WINDOWS;
        if (callers)
            return callers | (source << 29);
        callers = source << 8;
    }
    return callers;
}

// A transaction is bound to one TSF context. RequestEditSession owns the
// document lock. No HWND messages or keyboard events mutate the document.
class Composition final : public Object, public ITfEditSession, public ITfCompositionSink {
    ComPtr<ITfContext> context;
    ComPtr<ITfComposition> composition;
    TfClientId client;
    TfGuidAtom attribute;
    wchar_t op = 0;
    const wchar_t *text = nullptr;
    LONG size = 0;
    bool editing = false;
    bool terminated = false;
    LVPhase phase = LV_PHASE_IDLE;
    LVRangeState range_state = LV_RANGE_UNKNOWN;
    HWND initial_focus = GetFocus();
    HWND initial_foreground = GetForegroundWindow();
    ULONGLONG last_update = 0;
    DWORD termination = LV_COMPOSITION_ENDED;

    // Read only relative range positions under the existing edit lock.
    // No additional edit requests, notifications or modifications.
    LVRangeState inspect_range(TfEditCookie cookie, ITfComposition *current) {
        ComPtr<ITfRange> span;
        BOOL empty = FALSE;
        if (FAILED(current->GetRange(&span)) || !span || FAILED(span->IsEmpty(cookie, &empty)))
            return LV_RANGE_UNKNOWN;
        if (empty)
            return LV_RANGE_EMPTY;
        TF_SELECTION selection{};
        ULONG count = 0;
        if (FAILED(context->GetSelection(cookie, TF_DEFAULT_SELECTION, 1, &selection, &count)) ||
            count != 1 || !selection.range)
            return LV_RANGE_UNKNOWN;
        ComPtr<ITfRange> caret;
        caret.Attach(selection.range);
        LONG start = 0, end = 0;
        if (FAILED(caret->CompareStart(cookie, span.Get(), TF_ANCHOR_END, &start)) ||
            FAILED(caret->CompareEnd(cookie, span.Get(), TF_ANCHOR_END, &end)))
            return LV_RANGE_UNKNOWN;
        return start || end ? LV_RANGE_MISMATCH : LV_RANGE_ALIGNED;
    }

    HRESULT begin(TfEditCookie cookie) {
        if (composition)
            return E_UNEXPECTED;
        TF_STATUS status{};
        CHECK(context->GetStatus(&status));
        if ((status.dwDynamicFlags & (TF_SD_READONLY | TF_SD_LOADING)) ||
            (status.dwStaticFlags & TS_SS_DISJOINTSEL))
            return TF_E_READONLY;
        ComPtr<ITfContextComposition> owner;
        CHECK(context.As(&owner));
        ComPtr<IEnumITfCompositionView> existing;
        CHECK(owner->EnumCompositions(&existing));
        ComPtr<ITfCompositionView> other;
        ULONG count = 0;
        if (existing->Next(1, &other, &count) == S_OK)
            return TF_E_LOCKED;
        TF_SELECTION selection{};
        CHECK(context->GetSelection(cookie, TF_DEFAULT_SELECTION, 1, &selection, &count));
        if (count != 1)
            return TF_E_NOSELECTION;
        ComPtr<ITfRange> range;
        range.Attach(selection.range);
        BOOL empty = FALSE;
        CHECK(range->IsEmpty(cookie, &empty));
        // Never discard a user's selection when cancelling dictation.
        if (!empty)
            return TF_E_NOSELECTION;
        phase = LV_PHASE_START;
        CHECK(owner->StartComposition(cookie, range.Get(), this, &composition));
        return composition ? S_OK : TF_E_COMPOSITION_REJECTED;
    }
    HRESULT apply(TfEditCookie cookie) {
        if (op == LV_BEGIN)
            return begin(cookie);
        if (!composition || terminated)
            return TF_E_DISCONNECTED;
        ComPtr<ITfComposition> current = composition;
        ComPtr<ITfRange> range;
        CHECK(current->GetRange(&range));
        ComPtr<ITfProperty> style;
        context->GetProperty(GUID_PROP_ATTRIBUTE, &style);
        if (op != LV_CANCEL) {
            TF_SELECTION sel{};
            ULONG count = 0;
            CHECK(context->GetSelection(cookie, TF_DEFAULT_SELECTION, 1, &sel, &count));
            if (!count)
                return TF_E_NOSELECTION;
            ComPtr<ITfRange> caret;
            caret.Attach(sel.range);
            LONG delta = 0;
            CHECK(caret->CompareStart(cookie, range.Get(), TF_ANCHOR_END, &delta));
            if (delta != 0)
                return TF_E_NOSELECTION;
            CHECK(caret->CompareEnd(cookie, range.Get(), TF_ANCHOR_END, &delta));
            if (delta != 0)
                return TF_E_NOSELECTION;
        }
        if (style)
            style->Clear(cookie, range.Get());
        phase = LV_PHASE_TEXT;
        CHECK(range->SetText(cookie, 0, op == LV_CANCEL ? L"" : text, op == LV_CANCEL ? 0 : size));
        if (terminated)
            return TF_E_DISCONNECTED;
        if (op == LV_UPDATE && style && attribute != TF_INVALID_GUIDATOM) {
            VARIANT value{};
            value.vt = VT_I4;
            value.lVal = attribute;
            style->SetValue(cookie, range.Get(), &value);
        }
        if (op != LV_CANCEL) {
            CHECK(range->Collapse(cookie, TF_ANCHOR_END));
            TF_SELECTION selection{range.Get(), {TF_AE_NONE, FALSE}};
            phase = LV_PHASE_SELECTION;
            CHECK(context->SetSelection(cookie, 1, &selection));
        }
        if (op == LV_UPDATE) {
            phase = LV_PHASE_VERIFY;
            if (!terminated && !last_update)
                range_state = inspect_range(cookie, current.Get());
            last_update = GetTickCount64();
            return S_OK;
        }
        phase = LV_PHASE_END;
        CHECK(current->EndComposition(cookie));
        composition.Reset();
        return S_OK;
    }

  public:
    Composition(ITfContext *c, TfClientId id, TfGuidAtom atom)
        : context(c), client(id), attribute(atom) {}
    REFCOUNT
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid, void **pp) override {
        if (!pp)
            return E_POINTER;
        *pp = nullptr;
        if (iid == IID_IUnknown || iid == __uuidof(ITfEditSession))
            *pp = static_cast<ITfEditSession *>(this);
        else if (iid == __uuidof(ITfCompositionSink))
            *pp = static_cast<ITfCompositionSink *>(this);
        else
            return E_NOINTERFACE;
        AddRef();
        return S_OK;
    }
    ITfContext *owner() const { return context.Get(); }
    DWORD termination_reason() const { return termination; }
    bool active() const { return composition && !terminated; }
    HRESULT STDMETHODCALLTYPE OnCompositionTerminated(TfEditCookie, ITfComposition *) override {
        const auto elapsed = last_update ? GetTickCount64() - last_update : 2047ULL;
        const DWORD delay = elapsed < 2047 ? static_cast<DWORD>(elapsed) : 2047;
        const DWORD focus = (GetFocus() == initial_focus ? 1u : 0u) |
                            (GetForegroundWindow() == initial_foreground ? 2u : 0u);
        termination = LV_COMPOSITION_ENDED | termination_callers() |
                      (DWORD(phase) << 11) | (DWORD(range_state) << 14) |
                      (delay << 16) | (focus << 27);
        composition.Reset();
        terminated = true;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE DoEditSession(TfEditCookie cookie) override {
        if (terminated)
            return TF_E_DISCONNECTED;
        HRESULT hr = apply(cookie);
        phase = LV_PHASE_SESSION;
        return hr;
    }
    // Called only from our window's message loop, never in a TSF notification.
    // A synchronous request keeps the input buffer valid until DoEditSession returns.
    HRESULT edit(wchar_t code, const wchar_t *data = L"", LONG length = 0) {
        if (editing)
            return TF_E_LOCKED;
        if (length < 0 || length > LV_LIMIT || (!data && length))
            return E_INVALIDARG;
        editing = true;
        phase = LV_PHASE_SESSION;
        op = code;
        text = data;
        size = length;
        HRESULT result = E_FAIL;
        HRESULT hr =
            context->RequestEditSession(client, this, TF_ES_SYNC | TF_ES_READWRITE, &result);
        text = nullptr;
        phase = LV_PHASE_IDLE;
        editing = false;
        return FAILED(hr) ? hr : result;
    }
    void cancel() {
        if (!active())
            return;
        if (FAILED(edit(LV_CANCEL)) && active()) {
            // The current TSF lock may forbid synchronous writes on focus loss.
            op = LV_CANCEL;
            size = 0;
            text = nullptr;
            HRESULT result = E_FAIL;
            context->RequestEditSession(client, this, TF_ES_ASYNC | TF_ES_READWRITE, &result);
        }
    }
};
