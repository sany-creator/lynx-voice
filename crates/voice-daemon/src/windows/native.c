#define UNICODE
#define _UNICODE
#include <windows.h>
#include <mmsystem.h>
#include <ole2.h>
#include <stdint.h>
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
static HWND receiver;
static DWORD owner, serial;
static int cancelled, ending;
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

int publish_key(UINT vk) {
    return SetPropW(receiver, LV_KEY_PROP, ULongToHandle(vk));
}
int start_receiver(UINT vk) {
    quit = CreateEventW(NULL, TRUE, FALSE, event_name);
    if (!quit || GetLastError() == ERROR_ALREADY_EXISTS)
        return 0;
    CoInitializeEx(NULL, COINIT_APARTMENTTHREADED);
    settings_event = CreateEventW(NULL, FALSE, FALSE, settings_name);
    receiver = CreateWindowW(L"Static", LV_BROKER_NAME, 0, 0, 0, 0, 0, HWND_MESSAGE,
                             NULL, NULL, NULL);
    return settings_event && receiver && publish_key(vk);
}

static HWND focused(HWND w) {
    GUITHREADINFO info = {.cbSize = sizeof(info)};
    DWORD tid = GetWindowThreadProcessId(w, NULL);
    return tid && GetGUIThreadInfo(tid, &info) ? info.hwndFocus : NULL;
}
static int unchanged(void) {
    return !cancelled && target && target == GetForegroundWindow() && focus == focused(target) &&
           WaitForSingleObject(quit, 0) == WAIT_TIMEOUT;
}
int next_press(void) {
    MSG msg;
    while (MsgWaitForMultipleObjects(1, &quit, FALSE, 250, QS_ALLINPUT) == WAIT_OBJECT_0 + 1) {
        while (PeekMessageW(&msg, NULL, 0, 0, PM_REMOVE)) {
            if (msg.hwnd == receiver && msg.message == LV_PRESS) {
                target = GetForegroundWindow();
                focus = target ? focused(target) : NULL;
                owner = (DWORD)msg.wParam;
                serial = (DWORD)msg.lParam;
                if (focus && owner && GetWindowThreadProcessId(focus, NULL) == owner) {
                    cancelled = ending = 0;
                    return 1;
                }
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    return WaitForSingleObject(quit, 0) == WAIT_TIMEOUT ? 2 : 0;
}
// The microphone driver owns each block until WHDR_DONE. Recycle only
// after copying the completed samples. Reset returns the last partial block.
enum { BLOCK = 640, QUEUE = 16 };
static HWAVEIN mic;
static WAVEHDR headers[QUEUE];
static int16_t blocks[QUEUE][BLOCK];
static int head, prepared;
static ULONGLONG began, released;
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
    prepared = head = 0;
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
static void pump(int toggle) {
    MSG m;
    while (PeekMessageW(&m, NULL, 0, 0, PM_REMOVE)) {
        if (m.hwnd == receiver && m.message >= LV_PRESS && m.message <= LV_ABORT) {
            if (m.wParam == owner && (DWORD)m.lParam == serial) {
                if (m.message == LV_ABORT)
                    cancelled = 1;
                else if (m.message == (toggle ? LV_PRESS : LV_RELEASE))
                    ending = 1;
            }
            continue;
        }
        TranslateMessage(&m);
        DispatchMessageW(&m);
    }
}
int recording(int toggle) {
    pump(toggle);
    ULONGLONG now = GetTickCount64();
    if (target == GetForegroundWindow() && focus == focused(target) && !lv_alive())
        return -2;
    if (!unchanged() || now - began >= 60000)
        return -1;
    if (!released && ending) {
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
    DWORD pid = 0;
    if (!unchanged() || GetWindowThreadProcessId(focus, &pid) != owner)
        return 0;
    return lv_begin(pid, owner);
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
    pump(0);
    if (!unchanged()) {
        output_cancel();
        lv_reset_error();
        return 0;
    }
    int ok = lv_write(LV_COMMIT, text);
    lv_close();
    return ok;
}
