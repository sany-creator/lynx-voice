#define _WIN32_WINNT 0x0A00
#include "client.h"
#include "diagnostics.h"
#include <stdio.h>
#include <wchar.h>

// Single writer on the broker's capture thread. Never replay an unacknowledged
// final, because the document may already have accepted it.
static HANDLE channel = INVALID_HANDLE_VALUE;
static HRESULT failure;
HRESULT lv_error(void) { return failure; }
static DWORD operation, closed_reason;
static HANDLE trace_map;
static volatile LONG *trace;
DWORD lv_operation(void) { return operation; }
DWORD lv_reason(void) { return trace ? (DWORD)*trace : closed_reason; }
void lv_reset_error(void) {
    failure = S_OK;
    operation = LV_NONE;
    closed_reason = LV_UNKNOWN;
}
static void open_trace(DWORD pid, DWORD tid) {
    wchar_t name[128];
    lv_trace_name(name, GetCurrentProcessId(), pid, tid);
    trace_map = CreateFileMappingW(INVALID_HANDLE_VALUE, NULL, PAGE_READWRITE, 0, sizeof(LONG), name);
    if (trace_map) {
        trace = MapViewOfFile(trace_map, FILE_MAP_WRITE, 0, 0, sizeof(LONG));
        if (trace)
            InterlockedExchange(trace, LV_UNKNOWN);
    }
}
static int failed(HRESULT hr) {
    failure = hr;
    return 0;
}
// Check the real transport between writes. A disappearing editor cannot
// post key-up or cancel, and diagnostics are optional.
int lv_alive(void) {
    if (channel == INVALID_HANDLE_VALUE)
        return failed(E_HANDLE);
    if (PeekNamedPipe(channel, NULL, 0, NULL, NULL, NULL))
        return 1;
    operation = LV_WAIT;
    return failed(HRESULT_FROM_WIN32(GetLastError()));
}
void lv_close(void) {
    if (trace) {
        closed_reason = (DWORD)*trace;
        UnmapViewOfFile((const void *)trace);
        trace = NULL;
    }
    if (trace_map) {
        CloseHandle(trace_map);
        trace_map = NULL;
    }
    if (channel != INVALID_HANDLE_VALUE)
        CloseHandle(channel);
    channel = INVALID_HANDLE_VALUE;
}
int lv_write(wchar_t op, const wchar_t *text) {
    operation = LV_SEND;
    if (channel == INVALID_HANDLE_VALUE)
        return failed(E_HANDLE);
    size_t n = wcslen(text);
    if (n > LV_LIMIT)
        return failed(E_INVALIDARG);
    wchar_t frame[LV_LIMIT + 1];
    frame[0] = op;
    memcpy(frame + 1, text, n * sizeof(wchar_t));
    DWORD bytes = (DWORD)((n + 1) * sizeof(wchar_t)), written = 0;
    if (!WriteFile(channel, frame, bytes, &written, NULL))
        return failed(HRESULT_FROM_WIN32(GetLastError()));
    if (written != bytes)
        return failed(HRESULT_FROM_WIN32(ERROR_WRITE_FAULT));
    operation = LV_WAIT;
    ULONGLONG limit = GetTickCount64() + 600;
    do {
        DWORD available = 0;
        if (!PeekNamedPipe(channel, NULL, 0, NULL, &available, NULL))
            return failed(HRESULT_FROM_WIN32(GetLastError()));
        if (available >= sizeof(HRESULT)) {
            operation = LV_RECEIVE;
            HRESULT result = E_FAIL;
            if (!ReadFile(channel, &result, sizeof(result), &written, NULL))
                return failed(HRESULT_FROM_WIN32(GetLastError()));
            if (written != sizeof(result))
                return failed(E_UNEXPECTED);
            operation = LV_EDITOR;
            return result == S_OK || failed(result);
        }
        Sleep(2);
    } while (GetTickCount64() < limit);
    operation = LV_TIMEOUT;
    return failed(HRESULT_FROM_WIN32(ERROR_TIMEOUT));
}
int lv_begin(DWORD pid, DWORD tid) {
    lv_close();
    lv_reset_error();
    operation = LV_CONNECT;
    wchar_t name[120];
    swprintf_s(name, 120, LV_PIPE_PATH, pid, tid);
    for (int i = 0; i < 6; ++i) {
        channel = CreateFileW(name, GENERIC_READ | GENERIC_WRITE, 0, NULL, OPEN_EXISTING,
                              SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION, NULL);
        if (channel != INVALID_HANDLE_VALUE)
            break;
        DWORD error = GetLastError();
        if (error == ERROR_FILE_NOT_FOUND)
            return 0;
        failure = HRESULT_FROM_WIN32(error);
        if (error != ERROR_PIPE_BUSY)
            return -1;
        Sleep(10);
    }
    if (channel == INVALID_HANDLE_VALUE)
        return -1;
    lv_reset_error();
    operation = LV_CONNECT;
    ULONG server = 0;
    DWORD mode = PIPE_READMODE_MESSAGE | PIPE_NOWAIT;
    if (!GetNamedPipeServerProcessId(channel, &server) ||
        !SetNamedPipeHandleState(channel, &mode, NULL, NULL))
        failure = HRESULT_FROM_WIN32(GetLastError());
    else if (server != pid)
        failure = E_ACCESSDENIED;
    if (failure == S_OK)
        open_trace(pid, tid);
    if (failure != S_OK || !lv_write(LV_BEGIN, L"")) {
        lv_close();
        return -1;
    }
    return 1;
}
