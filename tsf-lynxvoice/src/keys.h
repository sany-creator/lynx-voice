#pragma once
#include "service.h"
#include "protocol.h"

namespace {
constexpr GUID press_id = {0x9b83fa36, 0x7695, 0x42ca, {0xbe, 0xb2, 0xc5, 0x69, 0x83, 0x2d, 0xbb, 0x08}};
constexpr GUID escape_id = {0xbda36b32, 0x5471, 0x4cd4, {0x84, 0xe8, 0xcf, 0xdd, 0x69, 0xbb, 0x63, 0x5e}};

bool disabled(ITfContext *ctx, REFGUID id) {
    ComPtr<ITfCompartmentMgr> mgr;
    ComPtr<ITfCompartment> compartment;
    if (FAILED(ctx->QueryInterface(IID_PPV_ARGS(&mgr))) ||
        FAILED(mgr->GetCompartment(id, &compartment)))
        return false;
    VARIANT value{};
    bool set = SUCCEEDED(compartment->GetValue(&value)) && value.vt == VT_I4 && value.lVal;
    VariantClear(&value);
    return set;
}

bool editable(ITfContext *ctx) {
    HWND focus = GetFocus();
    TF_STATUS status{};
    if (!ctx || !focus || !IsWindowEnabled(focus) || FAILED(ctx->GetStatus(&status)) ||
        (status.dwDynamicFlags & (TF_SD_READONLY | TF_SD_LOADING)) ||
        (status.dwStaticFlags & TS_SS_DISJOINTSEL) ||
        disabled(ctx, GUID_COMPARTMENT_KEYBOARD_DISABLED) ||
        disabled(ctx, GUID_COMPARTMENT_EMPTYCONTEXT))
        return false;
    wchar_t cls[64]{};
    GetClassNameW(focus, cls, ARRAYSIZE(cls));
    if (!_wcsicmp(cls, L"Edit") || !_wcsnicmp(cls, L"RichEdit", 8))
        return !(GetWindowLongW(focus, GWL_STYLE) & (ES_READONLY | ES_PASSWORD));
    return true;
}

// The speech TIP shares the keyboard with the user's normal IME. Never
// become its foreground key sink or take ownership of ordinary keystrokes.
class VoiceKeys {
    ComPtr<ITfKeystrokeMgr> keys;
    TfClientId client = TF_CLIENTID_NULL;
    HWND broker = nullptr;
    UINT vk = 0;
    bool down = false, escape = false;
    DWORD serial = 0;
    ULONGLONG requested = 0;
    ComPtr<ITfContext> pending;

    bool post(UINT msg) const {
        return broker && PostMessageW(broker, msg, GetCurrentThreadId(), serial);
    }
    void unbind() {
        if (!vk)
            return;
        TF_PRESERVEDKEY press{vk, 0};
        keys->UnpreserveKey(press_id, &press);
        vk = 0;
        down = false;
    }

  public:
    HRESULT advise(ITfThreadMgr *tm, TfClientId id, ITfKeyEventSink *sink) {
        ComPtr<ITfKeystrokeMgr> mgr;
        CHECK(tm->QueryInterface(IID_PPV_ARGS(&mgr)));
        CHECK(mgr->AdviseKeyEventSink(id, sink, FALSE));
        keys = mgr;
        client = id;
        return S_OK;
    }
    void finish() {
        requested = 0;
        pending.Reset();
        if (escape) {
            TF_PRESERVEDKEY cancel{VK_ESCAPE, 0};
            keys->UnpreserveKey(escape_id, &cancel);
            escape = false;
        }
    }
    void abort() {
        if (pending)
            post(LV_ABORT);
        finish();
    }
    void suspend() {
        abort();
        unbind();
        broker = nullptr;
    }
    void detach() {
        suspend();
        if (keys)
            keys->UnadviseKeyEventSink(client);
        keys.Reset();
    }
    void refresh() {
        if (!keys)
            return;
        if (requested && GetTickCount64() - requested > 2000)
            abort();
        HWND next = broker && IsWindow(broker) ? broker :
                    FindWindowExW(HWND_MESSAGE, nullptr, L"Static", LV_BROKER_NAME);
        UINT key = next ? HandleToULong(GetPropW(next, LV_KEY_PROP)) : 0;
        if (broker == next && key == vk)
            return;
        suspend();
        if (!next || key < VK_F1 || key > VK_F11)
            return;
        TF_PRESERVEDKEY press{key, 0};
        if (FAILED(keys->PreserveKey(client, press_id, &press, title, ARRAYSIZE(title) - 1)))
            return;
        vk = key;
        broker = next;
    }
    bool is_trigger(WPARAM key) const { return vk && key == vk; }
    bool active() const { return !!pending; }
    bool consumes(ITfContext *ctx, WPARAM key) const {
        return pending && pending.Get() == ctx && ((down && is_trigger(key)) || key == VK_ESCAPE);
    }
    bool release() {
        if (!down)
            return true;
        down = false;
        return !pending || post(LV_RELEASE);
    }
    bool handle(ITfContext *ctx, REFGUID id) {
        if (id == escape_id)
            return pending && post(LV_ABORT);
        if (id != press_id || !vk || !IsWindow(broker))
            return false;
        if (down)
            return pending && pending.Get() == ctx;
        if (!editable(ctx))
            return false;
        if (!pending) {
            pending = ctx;
            ++serial;
            requested = GetTickCount64();
            TF_PRESERVEDKEY cancel{VK_ESCAPE, 0};
            escape = SUCCEEDED(keys->PreserveKey(client, escape_id, &cancel, title, ARRAYSIZE(title) - 1));
        }
        if (ctx != pending.Get())
            return false;
        if (!post(LV_PRESS)) {
            finish();
            return false;
        }
        down = true;
        return true;
    }
    bool accept(ITfContext *ctx) {
        if (!requested || pending.Get() != ctx || !editable(ctx))
            return false;
        requested = 0;
        return true;
    }
};
} // namespace
