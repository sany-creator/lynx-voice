#include "../src/composition.h"
#include "../src/keys.h"
#include <richedit.h>
#include <olectl.h>
#include <cstdio>
#include <thread>
#include <filesystem>
#include "../src/client.h"
#include "../src/diagnostics.h"
#define VERIFY(statement)                                                                          \
    do {                                                                                           \
        HRESULT hr_ = (statement);                                                                 \
        if (FAILED(hr_)) {                                                                         \
            printf("line %d %s: %08lx\n", __LINE__, #statement, hr_);                              \
            return 1;                                                                              \
        }                                                                                          \
    } while (0)
#define EXPECT(condition)                                                                          \
    do {                                                                                           \
        if (!(condition)) {                                                                        \
            printf("line %d %s failed (%lu)\n", __LINE__, #condition, GetLastError());             \
            return 1;                                                                              \
        }                                                                                          \
    } while (0)

static unsigned aborts;
static void pump() {
    MSG m;
    for (int i = 0; i < 20; i++) {
        while (PeekMessageW(&m, nullptr, 0, 0, PM_REMOVE)) {
            if (m.message == LV_ABORT && m.wParam == GetCurrentThreadId())
                ++aborts;
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        Sleep(5);
    }
}
static std::wstring content(HWND h) {
    wchar_t buf[200]{};
    GetWindowTextW(h, buf, 200);
    return buf;
}
int main(int argc, char **argv) {
    setvbuf(stdout, nullptr, _IONBF, 0);
    const bool installed = argc == 2 && !strcmp(argv[1], "--installed");
    wchar_t name[60];
    swprintf_s(name, L"LynxVoiceTest-%lu", GetCurrentProcessId());
    HDESK desktop = CreateDesktopW(name, nullptr, nullptr, 0, GENERIC_ALL, nullptr);
    EXPECT(desktop && SetThreadDesktop(desktop));
    VERIFY(OleInitialize(nullptr));
    ComPtr<ITfThreadMgr> tm;
    VERIFY(CoCreateInstance(CLSID_TF_ThreadMgr, nullptr, CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&tm)));
    TfClientId client = 0;
    HWND receiver = CreateWindowW(L"Static", LV_BROKER_NAME, 0, 0, 0, 0, 0, HWND_MESSAGE,
                                  nullptr, nullptr, nullptr);
    EXPECT(receiver && SetPropW(receiver, LV_KEY_PROP, ULongToHandle(VK_F8)));
    if (installed) {
        VERIFY(tm->Activate(&client));
    } else {
        ComPtr<ITfThreadMgrEx> isolated;
        VERIFY(tm.As(&isolated));
        VERIFY(isolated->ActivateEx(&client, TF_TMAE_NOACTIVATETIP));
    }
    EXPECT(LoadLibraryW(L"msftedit.dll"));
    HWND parent = CreateWindowW(L"STATIC", L"Test", WS_OVERLAPPEDWINDOW, 0, 0, 600, 120, nullptr,
                                nullptr, nullptr, nullptr);
    HWND edit = CreateWindowW(MSFTEDIT_CLASS, L"", WS_CHILD | WS_VISIBLE | ES_MULTILINE, 0, 0, 480,
                              70, parent, nullptr, nullptr, nullptr);
    EXPECT(parent && edit);
    SendMessageW(edit, EM_SETEDITSTYLE, SES_USECTF, SES_USECTF);
    ShowWindow(parent, SW_SHOW);
    SetActiveWindow(parent);
    SetForegroundWindow(parent);
    SetFocus(edit);
    pump();
    SetWindowTextW(edit, L"甲乙");
    SendMessageW(edit, EM_SETSEL, 1, 1);
    pump();
    ComPtr<ITfDocumentMgr> doc;
    VERIFY(tm->GetFocus(&doc));
    EXPECT(doc);
    ComPtr<ITfContext> ctx;
    VERIFY(doc->GetTop(&ctx));
    EXPECT(ctx);
    TfGuidAtom atom = TF_INVALID_GUIDATOM;
    if (installed) {
        wchar_t endpoint[128];
        swprintf_s(endpoint, LV_PIPE_PATH, GetCurrentProcessId(), GetCurrentThreadId());
        BOOL focus = FALSE;
        tm->IsThreadFocus(&focus);
        wchar_t registered[MAX_PATH]{};
        DWORD size = sizeof(registered);
        EXPECT(RegGetValueW(HKEY_LOCAL_MACHINE,
                            L"SOFTWARE\\Classes\\CLSID\\{12ae3692-4f87-4864-b7c7-194f9133b291}\\InprocServer32",
                            nullptr, RRF_RT_REG_SZ, nullptr, registered, &size) == ERROR_SUCCESS);
        HMODULE installed_dll = GetModuleHandleW(registered);
        printf("TSF thread focus=%d loaded=%d endpoint=%d\n", focus,
               !!installed_dll, !!WaitNamedPipeW(endpoint, 50));
        ComPtr<ITfDisplayAttributeMgr> display;
        ComPtr<ITfDisplayAttributeInfo> info;
        CLSID provider{};
        VERIFY(CoCreateInstance(CLSID_TF_DisplayAttributeMgr, nullptr, CLSCTX_INPROC_SERVER,
                                IID_PPV_ARGS(&display)));
        VERIFY(display->GetDisplayAttributeInfo(underline_id, &info, &provider));
        EXPECT(installed_dll);
        HWND service = nullptr;
        while ((service = FindWindowExW(HWND_MESSAGE, service, L"LynxVoice.Tsf.12ae3692", nullptr))) {
            if (GetWindowThreadProcessId(service, nullptr) == GetCurrentThreadId())
                break;
        }
        EXPECT(service);
        EXPECT(reinterpret_cast<HMODULE>(GetClassLongPtrW(service, GCLP_HMODULE)) == installed_dll);
        puts("TSF STA running on editor thread");
        ComPtr<ITfKeystrokeMgr> keyboard;
        VERIFY(tm.As(&keyboard));
        TF_PRESERVEDKEY k{VK_F8, 0};
        BOOL bound = FALSE;
        VERIFY(keyboard->IsPreservedKey(press_id, &k, &bound));
        printf("TSF trigger registered=%d\n", bound);
        if (focus)
            EXPECT(bound);
        if (info && provider == service_id) {
            ComPtr<ITfCategoryMgr> categories;
            VERIFY(CoCreateInstance(CLSID_TF_CategoryMgr, nullptr, CLSCTX_INPROC_SERVER,
                                    IID_PPV_ARGS(&categories)));
            VERIFY(categories->RegisterGUID(underline_id, &atom));
            puts("registered display attribute OK");
        } else {
            ComPtr<ITfDisplayAttributeProvider> from_com;
            VERIFY(CoCreateInstance(service_id, nullptr, CLSCTX_INPROC_SERVER,
                                    IID_PPV_ARGS(&from_com)));
            VERIFY(from_com->GetDisplayAttributeInfo(underline_id, &info));
            TF_DISPLAYATTRIBUTE attr{};
            VERIFY(info->GetAttributeInfo(&attr));
            EXPECT(attr.lsStyle == TF_LS_DOT);
            puts("provider OK, system display lookup unavailable; using host composition style");
        }
    }
    // A rejected start must not delete or replace an existing selection.
    {
        SendMessageW(edit, EM_SETSEL, 0, 1);
        pump();
        ComPtr<Composition> blocked;
        blocked.Attach(new Composition(ctx.Get(), client, atom));
        EXPECT(blocked->edit(LV_BEGIN) == TF_E_NOSELECTION);
        EXPECT(!blocked->active() && content(edit) == L"甲乙");
        SendMessageW(edit, EM_SETSEL, 1, 1);
        pump();
    }
    for (int i = 0; i < 2; i++) {
        ComPtr<Composition> c;
        c.Attach(new Composition(ctx.Get(), client, atom));
        VERIFY(c->edit(LV_BEGIN));
        VERIFY(c->edit(LV_UPDATE, L"实时", 2));
        pump();
        EXPECT(content(edit) == L"甲实时乙");
        ComPtr<Composition> competing;
        competing.Attach(new Composition(ctx.Get(), client, atom));
        EXPECT(competing->edit(LV_BEGIN) == TF_E_LOCKED);
        EXPECT(!competing->active() && content(edit) == L"甲实时乙");
        VERIFY(c->edit(LV_UPDATE, L"实时识别", 4));
        pump();
        EXPECT(content(edit) == L"甲实时识别乙");
        if (i == 0) {
            c->cancel();
            pump();
            EXPECT(content(edit) == L"甲乙");
        } else {
            VERIFY(c->edit(LV_COMMIT, L"确认", 2));
            pump();
            EXPECT(content(edit) == L"甲确认乙");
        }
    }
    if (installed) {
        ctx.Reset();
        doc.Reset();
        DestroyWindow(parent);
        tm->Deactivate();
        tm.Reset();
        OleUninitialize();
        puts("Installed RichEdit OK");
        return 0;
    }
    // An installed provider of the same name may already be in this process.
    wchar_t exe[MAX_PATH]{};
    EXPECT(GetModuleFileNameW(nullptr, exe, MAX_PATH));
    auto module = std::filesystem::path(exe).parent_path() / L"LynxVoiceTSF.dll";
    HMODULE dll = LoadLibraryExW(module.c_str(), nullptr, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR |
                                                          LOAD_LIBRARY_SEARCH_SYSTEM32);
    EXPECT(dll);
    auto make =
        reinterpret_cast<decltype(&DllGetClassObject)>(GetProcAddress(dll, "DllGetClassObject"));
    EXPECT(make);
    ComPtr<IClassFactory> factory;
    VERIFY(make(service_id, IID_PPV_ARGS(&factory)));
    ComPtr<ITfTextInputProcessor> tip;
    VERIFY(factory->CreateInstance(nullptr, IID_PPV_ARGS(&tip)));
    EXPECT(FindWindowExW(HWND_MESSAGE, nullptr, L"Static", LV_BROKER_NAME) == receiver);
    ComPtr<ITfClientId> ids;
    VERIFY(tm.As(&ids));
    TfClientId serviceClient;
    VERIFY(ids->GetClientId(service_id, &serviceClient));
    ComPtr<ITfKeystrokeMgr> km;
    VERIFY(tm.As(&km));
    auto hr = tip->Activate(tm.Get(), serviceClient);
    // RichEdit can load the installed copy even with TF_TMAE_NOACTIVATETIP.
    // Replace only that copy’s sink on this isolated test thread.
    if (hr == CONNECT_E_ADVISELIMIT) {
        VERIFY(km->UnadviseKeyEventSink(serviceClient));
        VERIFY(tip->Activate(tm.Get(), serviceClient));
    } else {
        VERIFY(hr);
    }
    ComPtr<ITfThreadFocusSink> sink;
    VERIFY(tip.As(&sink));
    VERIFY(sink->OnSetThreadFocus());
    DWORD tid = GetCurrentThreadId();
    // TF_TMAE_NOACTIVATETIP + a private desktop exclude real foreground
    // dispatch. Check the registrations in TSF, then drive its COM sink.
    ComPtr<ITfKeyEventSink> receiverSink;
    VERIFY(tip.As(&receiverSink));
    ComPtr<ITfKeyTraceEventSink> traceSink;
    VERIFY(tip.As(&traceSink));
    auto registered = [&](UINT vk) {
        BOOL yes = FALSE;
        TF_PRESERVEDKEY k{vk, 0};
        return km->IsPreservedKey(press_id, &k, &yes) == S_OK && yes;
    };
    auto key = [&](ITfContext *context, REFGUID id) {
        BOOL eaten = FALSE;
        return receiverSink->OnPreservedKey(context, id, &eaten) == S_OK && eaten;
    };
    auto received = [&](UINT msg) {
        MSG m{};
        return PeekMessageW(&m, receiver, LV_PRESS, LV_ABORT, PM_REMOVE) &&
               m.wParam == tid && m.message == msg;
    };
    auto press = [&]() {
        return traceSink->OnKeyTraceDown(VK_F9, 1) == S_OK && received(LV_PRESS) &&
               traceSink->OnKeyTraceUp(VK_F9, 0xc0000001) == S_OK && received(LV_RELEASE);
    };
    EXPECT(registered(VK_F8));
    EXPECT(!key(nullptr, press_id));
    SendMessageW(edit, EM_SETREADONLY, TRUE, 0);
    EXPECT(!key(ctx.Get(), press_id));
    BOOL eaten = TRUE;
    VERIFY(traceSink->OnKeyTraceDown(VK_F8, 1));
    VERIFY(receiverSink->OnTestKeyDown(ctx.Get(), VK_F8, 1, &eaten));
    EXPECT(!eaten && !received(LV_PRESS));
    SendMessageW(edit, EM_SETREADONLY, FALSE, 0);
    EXPECT(!received(LV_PRESS));
    ComPtr<ITfCompartmentMgr> cm;
    VERIFY(ctx.As(&cm));
    for (GUID id : {GUID_COMPARTMENT_KEYBOARD_DISABLED, GUID_COMPARTMENT_EMPTYCONTEXT}) {
        ComPtr<ITfCompartment> compartment;
        VERIFY(cm->GetCompartment(id, &compartment));
        VARIANT disabled{};
        disabled.vt = VT_I4;
        disabled.lVal = 1;
        VERIFY(compartment->SetValue(client, &disabled));
        EXPECT(!key(ctx.Get(), press_id) && !received(LV_PRESS));
        VERIFY(cm->ClearCompartment(client, id));
    }
    cm.Reset();
    EXPECT(SetPropW(receiver, LV_KEY_PROP, ULongToHandle(VK_F9)));
    pump();
    EXPECT(!registered(VK_F8));
    EXPECT(registered(VK_F9));
    // Autorepeat cannot turn a held trigger into multiple sessions.
    VERIFY(traceSink->OnKeyTraceDown(VK_F9, 1));
    EXPECT(received(LV_PRESS));
    VERIFY(receiverSink->OnTestKeyDown(ctx.Get(), VK_F9, 1, &eaten));
    EXPECT(eaten);
    VERIFY(receiverSink->OnTestKeyDown(ctx.Get(), VK_F8, 1, &eaten));
    EXPECT(!eaten);
    EXPECT(key(ctx.Get(), press_id) && !received(LV_PRESS));
    VERIFY(traceSink->OnKeyTraceUp(VK_F9, 0xc0000001));
    EXPECT(received(LV_RELEASE));
    VERIFY(traceSink->OnKeyTraceUp(VK_F9, 0xc0000001));
    EXPECT(!received(LV_RELEASE));
    std::atomic<int> phase = 0;
    std::thread broker([&]() {
        if (lv_begin(GetCurrentProcessId(), tid) != 1) {
            phase = -1;
            return;
        }
        if (lv_reason() != LV_PAIRED || !lv_write(LV_UPDATE, L"在线")) {
            phase = -2;
            return;
        }
        phase = 1;
        while (phase == 1)
            Sleep(5);
        if (!lv_write(LV_UPDATE, L"在线修订")) {
            phase = -3;
            return;
        }
        if (!lv_write(LV_COMMIT, L"成功")) {
            phase = -4;
            return;
        }
        if (lv_write(LV_COMMIT, L"重复") || lv_error() != TF_E_DISCONNECTED) {
            phase = -5;
            return;
        }
        lv_close();
        phase = 3;
    });
    while (phase == 0)
        pump();
    bool interim = content(edit) == L"甲确认在线乙";
    if (phase == 1)
        phase = 2;
    while (phase == 2)
        pump();
    broker.join();
    pump();
    printf("transport phase %d\n", phase.load());
    EXPECT(phase == 3 && interim && content(edit) == L"甲确认成功乙");
    // Exercise both normal cancellation and loss of the broker.
    for (int mode = 0; mode < 3; ++mode) {
        phase = 0;
        EXPECT(press());
        std::thread second([&]() {
            if (lv_begin(GetCurrentProcessId(), tid) != 1 || !lv_write(LV_UPDATE, L"预输入")) {
                phase = -1;
                return;
            }
            phase = 1;
            while (phase == 1)
                Sleep(5);
            bool ok = mode != 0 || lv_write(LV_CANCEL, L"");
            if (mode == 2)
                ok = !lv_write(LV_UPDATE, L"已失焦") && lv_reason() == LV_FOCUS_LOST;
            lv_close();
            if (mode == 2)
                ok = ok && lv_reason() == LV_FOCUS_LOST;
            phase = ok ? 3 : -2;
        });
        while (phase == 0)
            pump();
        bool shown = content(edit) == L"甲确认成功预输入乙";
        if (mode == 0) {
            EXPECT(key(ctx.Get(), escape_id) && received(LV_ABORT));
        } else if (mode == 2) {
            VERIFY(sink->OnKillThreadFocus());
            EXPECT(!registered(VK_F9) && !key(ctx.Get(), press_id));
        }
        if (phase == 1)
            phase = 2;
        while (phase == 2)
            pump();
        second.join();
        pump();
        printf("cancel mode %d phase %d\n", mode, phase.load());
        EXPECT(shown && phase == 3 && content(edit) == L"甲确认成功乙");
    }
    // Reproduce a host ending composition between the first and second
    // updates, with the same editor, caret, thread, document and foreground.
    VERIFY(sink->OnSetThreadFocus());
    ComPtr<ITfContextOwnerCompositionServices> host;
    VERIFY(ctx.As(&host));
    phase = 0;
    DWORD reason = 0;
    // Hold the key through termination. The broker must stop even without
    // another text update, and the later physical release must not restart it.
    VERIFY(traceSink->OnKeyTraceDown(VK_F9, 1));
    EXPECT(received(LV_PRESS));
    const auto initialAborts = aborts;
    std::thread interrupted([&]() {
        if (lv_begin(GetCurrentProcessId(), tid) != 1 || !lv_write(LV_UPDATE, L"开始")) {
            phase = -1;
            return;
        }
        phase = 1;
        while (phase == 1)
            Sleep(5);
        bool delivered = lv_alive();
        reason = lv_reason();
        lv_close();
        phase = delivered ? -2 : 3;
    });
    while (phase == 0)
        pump();
    HRESULT stop = phase == 1 ? host->TerminateComposition(nullptr) : E_FAIL;
    pump();
    if (phase == 1)
        phase = 2;
    while (phase == 2)
        pump();
    interrupted.join();
    VERIFY(stop);
    EXPECT(aborts == initialAborts + 1);
    VERIFY(traceSink->OnKeyTraceUp(VK_F9, 0xc0000001));
    EXPECT(!received(LV_RELEASE));
    printf("interruption: phase=%d source=%lu range=%lu delay=%lu focus=%lu reason=%08lx hr=%08lx\n",
           phase.load(), LV_REASON_SOURCE(reason), LV_REASON_RANGE(reason), LV_REASON_DELAY(reason),
           LV_REASON_FOCUS(reason), reason, lv_error());
    EXPECT(phase == 3 && LV_REASON_BASE(reason) == LV_COMPOSITION_ENDED);
    EXPECT(LV_REASON_PHASE(reason) == LV_PHASE_IDLE);
    EXPECT(LV_REASON_SOURCE(reason) == LV_SOURCE_HOST || LV_REASON_OUTER(reason) == LV_SOURCE_HOST);
    EXPECT(LV_REASON_RANGE(reason) == LV_RANGE_ALIGNED);
    EXPECT(LV_REASON_FOCUS(reason) == 3);
    // Toggle mode has already released the physical key. End the new
    // session with no preedit updates at all (live text switched off).
    EXPECT(press());
    const auto beforeToggle = aborts;
    phase = 0;
    std::thread toggle([&]() {
        if (lv_begin(GetCurrentProcessId(), tid) != 1 || !lv_alive()) {
            phase = -1;
            return;
        }
        phase = 1;
        while (phase == 1)
            Sleep(5);
        bool stopped = !lv_alive();
        lv_close();
        phase = stopped ? 3 : -2;
    });
    while (phase == 0)
        pump();
    stop = phase == 1 ? host->TerminateComposition(nullptr) : E_FAIL;
    pump();
    if (phase == 1)
        phase = 2;
    toggle.join();
    VERIFY(stop);
    EXPECT(phase == 3 && aborts == beforeToggle + 1);
    puts("Hold and toggle stop without another recognition update");
    host.Reset();
    // The broker stopping must return the shortcut to the application.
    RemovePropW(receiver, LV_KEY_PROP);
    pump();
    EXPECT(!registered(VK_F9));
    EXPECT(!key(ctx.Get(), press_id));
    VERIFY(tip->Deactivate());
    EXPECT(!registered(VK_F9));
    traceSink.Reset();
    receiverSink.Reset();
    DestroyWindow(receiver);
    km.Reset();
    sink.Reset();
    tip.Reset();
    factory.Reset();
    auto unload =
        reinterpret_cast<decltype(&DllCanUnloadNow)>(GetProcAddress(dll, "DllCanUnloadNow"));
    EXPECT(unload && unload() == S_OK);
    FreeLibrary(dll);
    ctx.Reset();
    doc.Reset();
    DestroyWindow(parent);
    tm->Deactivate();
    tm.Reset();
    OleUninitialize();
    puts("RichEdit TSF OK");
}
