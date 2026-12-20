#include "composition.h"
#include "keys.h"
#include "diagnostics.h"
#include <sddl.h>
#include <cwchar>
#include <strsafe.h>

// Each STA exposes one local endpoint. Only the installed broker may feed it.
// Messages contain transcripts, never audio or the document's surrounding text.
namespace {
constexpr wchar_t window_class[] = L"LynxVoice.Tsf.12ae3692";
constexpr UINT_PTR timer_id = 1;

bool paired_client(HANDLE pipe) {
    ULONG pid = 0;
    if (!GetNamedPipeClientProcessId(pipe, &pid))
        return false;
    HANDLE proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid);
    if (!proc)
        return false;
    wchar_t image[MAX_PATH], dll[MAX_PATH];
    DWORD n = MAX_PATH;
    bool ok = QueryFullProcessImageNameW(proc, 0, image, &n) != 0;
    CloseHandle(proc);
    DWORD len = GetModuleFileNameW(instance, dll, MAX_PATH);
    if (!ok || !len || len >= MAX_PATH)
        return false;
    auto leaf = wcsrchr(dll, L'\\');
    if (!leaf)
        return false;
    return SUCCEEDED(StringCchCopyW(leaf + 1, MAX_PATH - (leaf + 1 - dll), L"LynxVoice.exe")) &&
           CompareStringOrdinal(dll, -1, image, -1, TRUE) == CSTR_EQUAL;
}
HANDLE open_pipe() {
    wchar_t name[120];
    swprintf_s(name, LV_PIPE_PATH, GetCurrentProcessId(), GetCurrentThreadId());
    PSECURITY_DESCRIPTOR sd = nullptr;
    if (!ConvertStringSecurityDescriptorToSecurityDescriptorW(L"D:P(A;;GA;;;OW)", SDDL_REVISION_1,
                                                              &sd, nullptr))
        return INVALID_HANDLE_VALUE;
    SECURITY_ATTRIBUTES sa{sizeof(sa), sd, FALSE};
    HANDLE h = CreateNamedPipeW(name, PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                                PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_NOWAIT |
                                    PIPE_REJECT_REMOTE_CLIENTS,
                                1, 256, 2 * (LV_LIMIT + 1), 0, &sa);
    LocalFree(sd);
    return h;
}

class Service final : public Object,
                      public ITfTextInputProcessorEx,
                      public ITfDisplayAttributeProvider,
                      public ITfThreadFocusSink,
                      public ITfKeyEventSink,
                      public ITfKeyTraceEventSink {
    VoiceKeys trigger;
    ComPtr<ITfThreadMgr> manager;
    ComPtr<Composition> transaction;
    TfClientId client = TF_CLIENTID_NULL;
    TfGuidAtom attribute = TF_INVALID_GUIDATOM;
    DWORD sink = TF_INVALID_COOKIE, keyTrace = TF_INVALID_COOKIE;
    HWND window = nullptr;
    HANDLE pipe = INVALID_HANDLE_VALUE;
    bool connected = false, complete = false, polling = false, focused = false;
    ULONGLONG activity = 0;

    static LRESULT CALLBACK proc(HWND w, UINT msg, WPARAM wp, LPARAM lp) {
        if (msg == WM_NCCREATE) {
            auto data = reinterpret_cast<CREATESTRUCTW *>(lp);
            SetWindowLongPtrW(w, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(data->lpCreateParams));
        }
        auto self = reinterpret_cast<Service *>(GetWindowLongPtrW(w, GWLP_USERDATA));
        if (self && msg == WM_TIMER && wp == timer_id && !self->polling) {
            self->AddRef();
            self->polling = true;
            self->poll();
            self->polling = false;
            self->Release();
            return 0;
        }
        return DefWindowProcW(w, msg, wp, lp);
    }
    volatile LONG *trace = nullptr;
    void attach_trace() {
        ULONG broker = 0;
        if (trace || !GetNamedPipeClientProcessId(pipe, &broker))
            return;
        wchar_t name[128];
        lv_trace_name(name, broker, GetCurrentProcessId(), GetCurrentThreadId());
        HANDLE map = OpenFileMappingW(FILE_MAP_WRITE, FALSE, name);
        if (!map)
            return;
        trace = static_cast<volatile LONG *>(MapViewOfFile(map, FILE_MAP_WRITE, 0, 0, sizeof(LONG)));
        CloseHandle(map);
        if (trace)
            InterlockedExchange(trace, LV_PAIRED);
    }
    void disconnect(DWORD reason = LV_UNKNOWN) {
        // Publish before closing the pipe. Once disconnected, even a failed
        // write in the broker can still recover the editor-side reason.
        if (trace) {
            InterlockedExchange(trace, reason);
            UnmapViewOfFile(const_cast<const LONG *>(trace));
            trace = nullptr;
        }
        auto old = std::move(transaction);
        if (connected && pipe != INVALID_HANDLE_VALUE)
            DisconnectNamedPipe(pipe);
        connected = false;
        // An editor may end composition before key-up. Notify the recorder
        // even when it is still waiting for its first recognition result.
        if (complete)
            trigger.finish();
        else
            trigger.abort();
        complete = false;
        if (window && focused)
            SetTimer(window, timer_id, 80, nullptr);
        if (old)
            old->cancel();
    }
    HRESULT current(ITfContext **ctx) {
        if (!manager || !focused)
            return TF_E_DISCONNECTED;
        ComPtr<ITfDocumentMgr> doc;
        CHECK(manager->GetFocus(&doc));
        if (!doc)
            return TF_E_EMPTYCONTEXT;
        CHECK(doc->GetTop(ctx));
        return *ctx ? S_OK : TF_E_EMPTYCONTEXT;
    }
    HRESULT dispatch(wchar_t op, const wchar_t *text, LONG n) {
        if (complete)
            return TF_E_DISCONNECTED;
        if (op == LV_CANCEL && !n) {
            if (transaction)
                transaction->cancel();
            transaction.Reset();
            complete = true;
            return S_OK;
        }
        ComPtr<ITfContext> ctx;
        CHECK(current(&ctx));
        if (op == LV_BEGIN && !n && !transaction) {
            if (!trigger.accept(ctx.Get()))
                return TF_E_DISCONNECTED;
            ComPtr<Composition> t;
            t.Attach(new (std::nothrow) Composition(ctx.Get(), client, attribute));
            if (!t)
                return E_OUTOFMEMORY;
            CHECK(t->edit(LV_BEGIN));
            if (!focused || !connected) {
                t->cancel();
                return TF_E_DISCONNECTED;
            }
            transaction = std::move(t);
            return S_OK;
        }
        auto t = transaction;
        if (!t || t->owner() != ctx.Get() || !t->active())
            return TF_E_DISCONNECTED;
        if ((op != LV_UPDATE && op != LV_COMMIT) || n <= 0)
            return E_INVALIDARG;
        for (LONG i = 0; i < n; i++)
            if (text[i] < 0x20)
                return E_INVALIDARG;
        CHECK(t->edit(op, text, n));
        if (op == LV_COMMIT) {
            complete = true;
            transaction.Reset();
        }
        return S_OK;
    }
    void poll() {
        if (pipe == INVALID_HANDLE_VALUE || !focused)
            return;
        if (!connected) {
            trigger.refresh();
            if (!ConnectNamedPipe(pipe, nullptr) && GetLastError() != ERROR_PIPE_CONNECTED)
                return;
            connected = true;
            if (!paired_client(pipe)) {
                disconnect();
                return;
            }
            SetTimer(window, timer_id, 15, nullptr);
            activity = GetTickCount64();
        }
        if (GetTickCount64() - activity > 75000) {
            disconnect(LV_IDLE_TIMEOUT);
            return;
        }
        if (transaction) {
            ComPtr<ITfContext> ctx;
            HRESULT current_hr = current(&ctx);
            if (FAILED(current_hr) || !transaction || transaction->owner() != ctx.Get() ||
                !transaction->active()) {
                DWORD reason = LV_NO_CONTEXT;
                if (SUCCEEDED(current_hr) && transaction)
                    reason = transaction->owner() != ctx.Get() ? DWORD(LV_CONTEXT_CHANGED)
                                                              : transaction->termination_reason();
                disconnect(reason);
                return;
            }
        }
        wchar_t frame[LV_LIMIT + 1];
        DWORD bytes = 0;
        if (!ReadFile(pipe, frame, sizeof(frame), &bytes, nullptr)) {
            if (GetLastError() != ERROR_NO_DATA ||
                !PeekNamedPipe(pipe, nullptr, 0, nullptr, nullptr, nullptr))
                disconnect(LV_READ_FAILED);
            return;
        }
        if (bytes < 2 || bytes % 2) {
            disconnect(LV_INVALID_FRAME);
            return;
        }
        activity = GetTickCount64();
        if (frame[0] == LV_BEGIN && !transaction)
            attach_trace();
        HRESULT hr = dispatch(frame[0], frame + 1, static_cast<LONG>(bytes / 2) - 1);
        if (!connected)
            return;
        if (FAILED(hr)) {
            if (trace && transaction && !transaction->active())
                InterlockedExchange(trace, transaction->termination_reason());
            complete = true;
            auto old = std::move(transaction);
            if (old)
                old->cancel();
        }
        DWORD written = 0;
        if (!WriteFile(pipe, &hr, sizeof(hr), &written, nullptr) || written != sizeof(hr))
            disconnect(LV_ACK_FAILED);
    }

  public:
    REFCOUNT
    HRESULT STDMETHODCALLTYPE QueryInterface(REFIID iid, void **pp) override {
        if (!pp)
            return E_POINTER;
        *pp = nullptr;
        if (iid == IID_IUnknown || iid == __uuidof(ITfTextInputProcessor) ||
            iid == __uuidof(ITfTextInputProcessorEx))
            *pp = static_cast<ITfTextInputProcessorEx *>(this);
        else if (iid == __uuidof(ITfKeyTraceEventSink))
            *pp = static_cast<ITfKeyTraceEventSink *>(this);
        else if (iid == __uuidof(ITfKeyEventSink))
            *pp = static_cast<ITfKeyEventSink *>(this);
        else if (iid == __uuidof(ITfThreadFocusSink))
            *pp = static_cast<ITfThreadFocusSink *>(this);
        else if (iid == __uuidof(ITfDisplayAttributeProvider))
            *pp = static_cast<ITfDisplayAttributeProvider *>(this);
        else
            return E_NOINTERFACE;
        AddRef();
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE EnumDisplayAttributeInfo(IEnumTfDisplayAttributeInfo **out) override {
        if (!out)
            return E_POINTER;
        *out = new (std::nothrow) Attributes;
        return *out ? S_OK : E_OUTOFMEMORY;
    }
    HRESULT STDMETHODCALLTYPE GetDisplayAttributeInfo(REFGUID id,
                                                      ITfDisplayAttributeInfo **out) override {
        if (!out)
            return E_POINTER;
        *out = nullptr;
        if (id != underline_id)
            return E_INVALIDARG;
        *out = new (std::nothrow) Underline;
        return *out ? S_OK : E_OUTOFMEMORY;
    }
    HRESULT STDMETHODCALLTYPE Activate(ITfThreadMgr *tm, TfClientId id) override {
        return ActivateEx(tm, id, 0);
    }
    HRESULT STDMETHODCALLTYPE ActivateEx(ITfThreadMgr *tm, TfClientId id, DWORD flags) override {
        if (!tm || manager)
            return E_INVALIDARG;
        if (flags & TF_TMAE_SECUREMODE)
            return E_ACCESSDENIED;
        WNDCLASSW wc{};
        wc.lpfnWndProc = proc;
        wc.hInstance = instance;
        wc.lpszClassName = window_class;
        if (!RegisterClassW(&wc) && GetLastError() != ERROR_CLASS_ALREADY_EXISTS)
            return HRESULT_FROM_WIN32(GetLastError());
        window = CreateWindowExW(0, window_class, L"", 0, 0, 0, 0, 0, HWND_MESSAGE, nullptr,
                                 instance, this);
        if (!window)
            return HRESULT_FROM_WIN32(GetLastError());
        manager = tm;
        client = id;
        ComPtr<ITfCategoryMgr> cats;
        if (SUCCEEDED(CoCreateInstance(CLSID_TF_CategoryMgr, nullptr, CLSCTX_INPROC_SERVER,
                                       IID_PPV_ARGS(&cats)))) {
            // Some text stores assume a registered atom can always be resolved.
            ComPtr<ITfDisplayAttributeMgr> display;
            ComPtr<ITfDisplayAttributeInfo> info;
            CLSID provider{};
            if (SUCCEEDED(CoCreateInstance(CLSID_TF_DisplayAttributeMgr, nullptr,
                                           CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&display))) &&
                SUCCEEDED(display->GetDisplayAttributeInfo(underline_id, &info, &provider)) &&
                info && provider == service_id)
                cats->RegisterGUID(underline_id, &attribute);
        }
        ComPtr<ITfSource> source;
        HRESULT hr = manager.As(&source);
        if (SUCCEEDED(hr))
            hr = source->AdviseSink(__uuidof(ITfThreadFocusSink),
                                    static_cast<ITfThreadFocusSink *>(this), &sink);
        if (SUCCEEDED(hr))
            hr = source->AdviseSink(__uuidof(ITfKeyTraceEventSink),
                                    static_cast<ITfKeyTraceEventSink *>(this), &keyTrace);
        if (SUCCEEDED(hr))
            hr = trigger.advise(tm, id, this);
        if (FAILED(hr)) {
            Deactivate();
            return hr;
        }
        BOOL active = FALSE;
        if (SUCCEEDED(tm->IsThreadFocus(&active)) && active)
            return OnSetThreadFocus();
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE OnKeyTraceDown(WPARAM key, LPARAM flags) override {
        // The foreground keyboard TIP can own preserved-key dispatch. The
        // thread manager also reports the physical edges to the speech TIP.
        if (key == VK_ESCAPE && trigger.active()) {
            trigger.handle(nullptr, escape_id);
            return S_OK;
        }
        if (!trigger.is_trigger(key))
            return S_OK;
        if ((flags & (1L << 30)) ||
            (GetKeyState(VK_SHIFT) & 0x8000) || (GetKeyState(VK_CONTROL) & 0x8000) ||
            (GetKeyState(VK_MENU) & 0x8000) || (GetKeyState(VK_LWIN) & 0x8000) ||
            (GetKeyState(VK_RWIN) & 0x8000))
            return S_OK;
        ComPtr<ITfContext> ctx;
        const bool accepted = SUCCEEDED(current(&ctx)) && trigger.handle(ctx.Get(), press_id);
        SetPropW(window, L"LynxVoice.LastTrigger", ULongToHandle(accepted ? 2 : 1));
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE OnKeyTraceUp(WPARAM key, LPARAM) override {
        if (trigger.is_trigger(key)) {
            if (!trigger.release())
                disconnect(LV_ACK_FAILED);
            SetPropW(window, L"LynxVoice.LastTrigger", ULongToHandle(trigger.active() ? 3 : 4));
        }
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE OnSetFocus(BOOL) override { return S_OK; }
    HRESULT STDMETHODCALLTYPE OnTestKeyDown(ITfContext *ctx, WPARAM key, LPARAM, BOOL *eaten) override {
        *eaten = trigger.consumes(ctx, key);
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE OnTestKeyUp(ITfContext *, WPARAM, LPARAM, BOOL *eaten) override {
        *eaten = FALSE;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE OnKeyDown(ITfContext *ctx, WPARAM key, LPARAM flags, BOOL *eaten) override {
        return OnTestKeyDown(ctx, key, flags, eaten);
    }
    HRESULT STDMETHODCALLTYPE OnKeyUp(ITfContext *, WPARAM, LPARAM, BOOL *eaten) override {
        *eaten = FALSE;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE OnPreservedKey(ITfContext *ctx, REFGUID id, BOOL *eaten) override {
        *eaten = FALSE;
        ComPtr<ITfContext> top;
        if (SUCCEEDED(current(&top)) && ctx == top.Get())
            *eaten = trigger.handle(ctx, id);
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE OnSetThreadFocus() override {
        if (!window || focused)
            return S_OK;
        pipe = open_pipe();
        if (pipe == INVALID_HANDLE_VALUE)
            return HRESULT_FROM_WIN32(GetLastError());
        focused = true;
        trigger.refresh();
        SetTimer(window, timer_id, 80, nullptr);
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE OnKillThreadFocus() override {
        return stop_endpoint(LV_FOCUS_LOST);
    }
    HRESULT stop_endpoint(LVReason reason) {
        focused = false;
        trigger.suspend();
        if (window)
            KillTimer(window, timer_id);
        disconnect(reason);
        if (pipe != INVALID_HANDLE_VALUE)
            CloseHandle(pipe);
        pipe = INVALID_HANDLE_VALUE;
        return S_OK;
    }
    HRESULT STDMETHODCALLTYPE Deactivate() override {
        ComPtr<ITfSource> source;
        if (manager && sink != TF_INVALID_COOKIE && SUCCEEDED(manager.As(&source)))
            source->UnadviseSink(sink);
        if (source && keyTrace != TF_INVALID_COOKIE)
            source->UnadviseSink(keyTrace);
        keyTrace = TF_INVALID_COOKIE;
        sink = TF_INVALID_COOKIE;
        stop_endpoint(LV_DEACTIVATED);
        trigger.detach();
        if (window) {
            DestroyWindow(window);
            window = nullptr;
            UnregisterClassW(window_class, instance);
        }
        manager.Reset();
        return S_OK;
    }
};

class Factory final : public Object, public IClassFactory {
  public:
    SINGLE_INTERFACE(IClassFactory)
    HRESULT STDMETHODCALLTYPE CreateInstance(IUnknown *outer, REFIID iid, void **out) override {
        if (outer)
            return CLASS_E_NOAGGREGATION;
        auto p = new (std::nothrow) Service;
        if (!p)
            return E_OUTOFMEMORY;
        HRESULT hr = p->QueryInterface(iid, out);
        p->Release();
        return hr;
    }
    HRESULT STDMETHODCALLTYPE LockServer(BOOL lock) override {
        objects += lock ? 1 : -1;
        return S_OK;
    }
};
} // namespace

BOOL WINAPI DllMain(HINSTANCE dll, DWORD reason, LPVOID) {
    if (reason == DLL_PROCESS_ATTACH)
        instance = dll;
    return TRUE;
}
STDAPI DllCanUnloadNow() { return objects ? S_FALSE : S_OK; }
STDAPI DllGetClassObject(REFCLSID cls, REFIID iid, void **out) {
    if (cls != service_id)
        return CLASS_E_CLASSNOTAVAILABLE;
    auto f = new (std::nothrow) Factory;
    if (!f)
        return E_OUTOFMEMORY;
    HRESULT hr = f->QueryInterface(iid, out);
    f->Release();
    return hr;
}
