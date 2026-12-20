#define UNICODE
#define _UNICODE
#include <windows.h>
#include <mmsystem.h>
#include <ole2.h>
#include <stdint.h>
#include <stdlib.h>
#include "client.h"

// All native calls are serialized on the message thread.
static HANDLE quit, settings_event;
static const wchar_t settings_name[] = L"Local\\LynxVoice.UI.Settings.v1";
int open_settings(void) {
    HANDLE h = OpenEventW(EVENT_MODIFY_STATE, FALSE, settings_name);
    if (!h)
        return 0;
    SetEvent(h);
    CloseHandle(h);
    return 1;
}
int settings_requested(void) { return WaitForSingleObject(settings_event, 0) == WAIT_OBJECT_0; }
static HWND target, focus;
static UINT trigger;
static const wchar_t event_name[] = L"Local\\LynxVoice.Windows.Stop.v1";

void notice(const wchar_t *s) {
    MessageBoxW(NULL, s, L"Lynx Voice", MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND);
}

int control(int stop) {
    HANDLE h = OpenEventW(EVENT_MODIFY_STATE, FALSE, event_name);
    if (!h)
        return 0;
    if (stop)
        SetEvent(h);
    CloseHandle(h);
    return 1;
}

int register_trigger(UINT vk) {
    quit = CreateEventW(NULL, TRUE, FALSE, event_name);
    if (!quit || GetLastError() == ERROR_ALREADY_EXISTS)
        return 0;
    CoInitializeEx(NULL, COINIT_APARTMENTTHREADED);
    settings_event = CreateEventW(NULL, FALSE, FALSE, settings_name);
    trigger = vk;
    return RegisterHotKey(NULL, 1, MOD_NOREPEAT, vk);
}

static HWND focused(HWND w) {
    GUITHREADINFO info = {.cbSize = sizeof(info)};
    DWORD tid = GetWindowThreadProcessId(w, NULL);
    return tid && GetGUIThreadInfo(tid, &info) ? info.hwndFocus : NULL;
}
static int held(UINT key) { return (GetAsyncKeyState(key) & 0x8000) != 0; }
static int unchanged(void) {
    return target && target == GetForegroundWindow() && focus == focused(target) &&
           WaitForSingleObject(quit, 0) == WAIT_TIMEOUT;
}
int next_press(void) {
    MSG msg;
    while (MsgWaitForMultipleObjects(1, &quit, FALSE, 250, QS_ALLINPUT) == WAIT_OBJECT_0 + 1) {
        while (PeekMessageW(&msg, NULL, 0, 0, PM_REMOVE)) {
            if (msg.message == WM_HOTKEY && msg.wParam == 1 && held(trigger)) {
                target = GetForegroundWindow();
                focus = focused(target);
                if (target)
                    return 1;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    return WaitForSingleObject(quit, 0) == WAIT_TIMEOUT ? 2 : 0;
}
int rebind(UINT key) {
    if (key == trigger)
        return 1;
    if (!RegisterHotKey(NULL, 2, MOD_NOREPEAT, key))
        return 0;
    UnregisterHotKey(NULL, 1);
    UnregisterHotKey(NULL, 2);
    if (RegisterHotKey(NULL, 1, MOD_NOREPEAT, key)) {
        trigger = key;
        return 1;
    }
    RegisterHotKey(NULL, 1, MOD_NOREPEAT, trigger);
    return 0;
}

// The microphone driver owns each block until WHDR_DONE. Recycle only
// after copying the completed samples. Reset returns the last partial block.
enum { BLOCK = 640, QUEUE = 16 };
static HWAVEIN mic;
static WAVEHDR headers[QUEUE];
static int16_t blocks[QUEUE][BLOCK];
static int head, prepared;
static ULONGLONG began, released;
static int armed;
void mic_close(void) {
    if (!mic)
        return;
    waveInReset(mic);
    for (int i = 0; i < prepared; i++)
        waveInUnprepareHeader(mic, &headers[i], sizeof(WAVEHDR));
    waveInClose(mic);
    mic = NULL;
}
int mic_open(void) {
    WAVEFORMATEX fmt = {WAVE_FORMAT_PCM, 1, 16000, 32000, 2, 16, 0};
    prepared = head = armed = 0;
    released = 0;
    if (waveInOpen(&mic, WAVE_MAPPER, &fmt, 0, 0, CALLBACK_NULL))
        return 0;
    for (int i = 0; i < QUEUE; i++) {
        headers[i] = (WAVEHDR){.lpData = (LPSTR)blocks[i], .dwBufferLength = sizeof(blocks[i])};
        if (waveInPrepareHeader(mic, &headers[i], sizeof(WAVEHDR)))
            goto failed;
        prepared++;
        if (waveInAddBuffer(mic, &headers[i], sizeof(WAVEHDR)))
            goto failed;
    }
    if (waveInStart(mic))
        goto failed;
    began = GetTickCount64();
    return 1;
failed:
    mic_close();
    return 0;
}
int mic_read(int16_t *dst, int flush) {
    if (flush && waveInReset(mic))
        return -1;
    int total = 0;
    for (int j = 0; j < QUEUE; j++) {
        WAVEHDR *b = &headers[head];
        if (!(((volatile WAVEHDR *)b)->dwFlags & WHDR_DONE))
            break;
        if (b->dwBytesRecorded > sizeof(blocks[0]))
            return -1;
        memcpy(dst + total, b->lpData, b->dwBytesRecorded);
        total += b->dwBytesRecorded / 2;
        if (!flush && waveInAddBuffer(mic, b, sizeof(*b)))
            return -1;
        head = (head + 1) % QUEUE;
    }
    return total;
}
static void pump(void) {
    MSG m;
    while (PeekMessage(&m, NULL, 0, 0, PM_REMOVE)) {
        TranslateMessage(&m);
        DispatchMessage(&m);
    }
}
int recording(int toggle) {
    pump();
    ULONGLONG now = GetTickCount64();
    if (!unchanged() || held(VK_ESCAPE) || now - began >= 60000)
        return -1;
    if (!held(trigger))
        armed = 1;
    if (!released && (toggle ? (armed && held(trigger)) : armed)) {
        if (now - began < 200)
            return -1;
        released = now;
    }
    if (released && now - released >= 110)
        return 0;
    Sleep(6);
    return 1;
}

int output_begin(void) {
    lv_reset_error();
    // A newly focused document may not have received OnSetThreadFocus yet.
    // Keep audio queued and retry absence only, never a rejected transaction.
    for (int attempt = 0; attempt < 9; ++attempt) {
        if (!unchanged() || held(VK_ESCAPE))
            return -1;
        DWORD pid = 0;
        DWORD tid = GetWindowThreadProcessId(focus ? focus : target, &pid);
        int result = tid ? lv_begin(pid, tid) : -1;
        if (result != 0)
            return result;
        if (attempt < 8)
            Sleep(20);
    }
    return 0;
}
int output_update(const wchar_t *text) {
    if (!unchanged()) {
        lv_reset_error();
        return 0;
    }
    return lv_write(LV_UPDATE, text);
}
void output_cancel(void) {
    lv_write(LV_CANCEL, L"");
    lv_close();
}
int output_finish(const wchar_t *text) {
    if (!unchanged() || held(VK_ESCAPE)) {
        output_cancel();
        lv_reset_error();
        return 0;
    }
    int ok = lv_write(LV_COMMIT, text);
    lv_close();
    return ok;
}
static INPUT unicode_key(WORD unit, int up) {
    INPUT event = {.type = INPUT_KEYBOARD};
    event.ki.wScan = unit;
    event.ki.dwFlags = KEYEVENTF_UNICODE | (up ? KEYEVENTF_KEYUP : 0);
    return event;
}
int submit(const wchar_t *text) {
    lv_reset_error();
    size_t len = wcslen(text);
    if (!len || len > 8192)
        return -1;
    INPUT *keys = calloc(2 * len, sizeof(INPUT));
    if (!keys)
        return -1;
    for (size_t i = 0; i < len; ++i) {
        keys[2 * i] = unicode_key(text[i], 0);
        keys[2 * i + 1] = unicode_key(text[i], 1);
    }
    int ok = 0;
    if (!held(VK_ESCAPE) && !held(VK_CONTROL) && !held(VK_MENU) && !held(VK_LWIN) &&
        !held(VK_RWIN) && unchanged()) {
        ok = SendInput(2 * len, keys, sizeof(INPUT)) == 2 * len ? 1 : -1;
    }
    free(keys);
    return ok;
}
