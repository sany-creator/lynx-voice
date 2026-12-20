#pragma once
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <msctf.h>
#include <wrl/client.h>
#include <atomic>
#include <new>
#include <string>
#include <utility>

using Microsoft::WRL::ComPtr;
inline constexpr GUID service_id = {
    0x12ae3692, 0x4f87, 0x4864, {0xb7, 0xc7, 0x19, 0x4f, 0x91, 0x33, 0xb2, 0x91}};
inline constexpr GUID profile_id = {
    0x73cb990f, 0x240f, 0x411a, {0xa2, 0xee, 0xe2, 0x02, 0x71, 0xd5, 0x12, 0xa8}};
inline constexpr GUID underline_id = {
    0x7dbdddb2, 0x9536, 0x490b, {0x85, 0x53, 0xbd, 0x50, 0xdf, 0x7c, 0xa2, 0x40}};
inline constexpr LANGID language = MAKELANGID(LANG_CHINESE, SUBLANG_CHINESE_SIMPLIFIED);
inline constexpr wchar_t title[] = L"Lynx Voice";
inline std::atomic<long> objects{};
inline HINSTANCE instance;
#define CHECK(expr)                                                                                \
    do {                                                                                           \
        const HRESULT status_ = (expr);                                                            \
        if (FAILED(status_))                                                                       \
            return status_;                                                                        \
    } while (0)

struct Object {
    Object() { ++objects; }
    virtual ~Object() { --objects; }
    std::atomic<ULONG> refs{1};
    ULONG release() {
        auto n = --refs;
        if (!n)
            delete this;
        return n;
    }
};
#define REFCOUNT                                                                                   \
    ULONG STDMETHODCALLTYPE AddRef() override { return ++refs; }                                   \
    ULONG STDMETHODCALLTYPE Release() override { return release(); }
#define SINGLE_INTERFACE(type)                                                                     \
    REFCOUNT                                                                                       \
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid, void **pp) override {                     \
        if (!pp)                                                                                   \
            return E_POINTER;                                                                      \
        *pp = nullptr;                                                                             \
        if (iid != IID_IUnknown && iid != __uuidof(type))                                          \
            return E_NOINTERFACE;                                                                  \
        *pp = static_cast<type *>(this);                                                           \
        AddRef();                                                                                  \
        return S_OK;                                                                               \
    }

struct Underline final : Object, ITfDisplayAttributeInfo {
    SINGLE_INTERFACE(ITfDisplayAttributeInfo)
    HRESULT STDMETHODCALLTYPE GetGUID(GUID *id) override {
        if (!id)
            return E_POINTER;
        *id = underline_id;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE GetDescription(BSTR *text) override {
        if (!text)
            return E_POINTER;
        *text = SysAllocString(title);
        return *text ? S_OK : E_OUTOFMEMORY;
    }
    HRESULT STDMETHODCALLTYPE GetAttributeInfo(TF_DISPLAYATTRIBUTE *attr) override {
        if (!attr)
            return E_POINTER;
        *attr = {};
        attr->lsStyle = TF_LS_DOT;
        attr->bAttr = TF_ATTR_INPUT;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE SetAttributeInfo(const TF_DISPLAYATTRIBUTE *) override {
        return E_NOTIMPL;
    }
    HRESULT STDMETHODCALLTYPE Reset() override { return S_OK; }
};

struct Attributes final : Object, IEnumTfDisplayAttributeInfo {
    SINGLE_INTERFACE(IEnumTfDisplayAttributeInfo)
    bool done = false;
    HRESULT STDMETHODCALLTYPE Clone(IEnumTfDisplayAttributeInfo **out) override {
        if (!out)
            return E_POINTER;
        auto p = new (std::nothrow) Attributes;
        if (p)
            p->done = done;
        *out = p;
        return p ? S_OK : E_OUTOFMEMORY;
    }
    HRESULT STDMETHODCALLTYPE Next(ULONG count, ITfDisplayAttributeInfo **out,
                                   ULONG *read) override {
        if (!out || (!read && count != 1))
            return E_POINTER;
        if (read)
            *read = 0;
        if (count == 0)
            return S_OK;
        if (done)
            return S_FALSE;
        *out = new (std::nothrow) Underline;
        if (!*out)
            return E_OUTOFMEMORY;
        done = true;
        if (read)
            *read = 1;
        return count == 1 ? S_OK : S_FALSE;
    }
    HRESULT STDMETHODCALLTYPE Reset() override {
        done = false;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE Skip(ULONG count) override {
        if (!count)
            return S_OK;
        bool ok = !done && count == 1;
        done = true;
        return ok ? S_OK : S_FALSE;
    }
};
