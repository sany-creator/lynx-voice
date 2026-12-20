#include <windows.h>

#ifndef LV_DELIVERY_NAME
#define LV_DELIVERY_NAME L"Local\\LynxVoice.Delivery.v3"
#endif

// One writer (the capture thread), read-only views for diagnostic clients.
// No path, window title, transcript or audio is part of this ABI.
#define MAX_FAILURES 16
typedef struct {
    DWORD64 word;
    SYSTEMTIME local;
    DWORD elapsed_ms;
    DWORD operation;
    DWORD reason;
    DWORD sequence;
} Failure;
typedef struct {
    LONG64 latest;
    LONG version;
    Failure failures[MAX_FAILURES]; // newest first
} Delivery;

static INIT_ONCE once = INIT_ONCE_STATIC_INIT;
// Retain the handle as well as the view so new readers can open the name.
static HANDLE mapping;
static Delivery *stats;
static ULONGLONG began;
static DWORD sequence;

static BOOL CALLBACK initialize(PINIT_ONCE init, PVOID parameter, PVOID *context) {
    (void)init;
    (void)parameter;
    (void)context;
    HANDLE map = CreateFileMappingW(INVALID_HANDLE_VALUE, NULL, PAGE_READWRITE, 0,
                                    sizeof(Delivery), LV_DELIVERY_NAME);
    if (!map)
        return FALSE;
    stats = MapViewOfFile(map, FILE_MAP_WRITE, 0, 0, sizeof(Delivery));
    if (!stats) {
        CloseHandle(map);
        return FALSE;
    }
    mapping = map;
    ZeroMemory(stats, sizeof(*stats));
    return TRUE;
}

void delivery_write(DWORD64 word, BOOL failed, DWORD operation, DWORD reason) {
    if (!InitOnceExecuteOnce(&once, initialize, NULL, NULL))
        return;
    if (!word) {
        began = GetTickCount64();
        ++sequence;
    }
    if (failed) {
        Failure entry = {0};
        entry.word = word;
        GetLocalTime(&entry.local);
        entry.elapsed_ms = (DWORD)(GetTickCount64() - began);
        entry.operation = operation;
        entry.reason = reason;
        entry.sequence = sequence;
        InterlockedIncrement(&stats->version);
        memmove(stats->failures + 1, stats->failures, sizeof(Failure) * (MAX_FAILURES - 1));
        stats->failures[0] = entry;
        InterlockedIncrement(&stats->version);
    }
    InterlockedExchange64(&stats->latest, (LONG64)word);
}

static const volatile Delivery *open_view(void) {
    HANDLE map = OpenFileMappingW(FILE_MAP_READ, FALSE, LV_DELIVERY_NAME);
    if (!map)
        return NULL;
    const volatile Delivery *view = MapViewOfFile(map, FILE_MAP_READ, 0, 0, sizeof(Delivery));
    CloseHandle(map);
    return view;
}

DWORD64 delivery_read(void) {
    const volatile Delivery *view = open_view();
    if (!view)
        return 0;
    DWORD64 word = view->latest;
    UnmapViewOfFile((const void *)view);
    return word;
}

int delivery_failures(Failure *out, DWORD capacity) {
    const volatile Delivery *view = open_view();
    if (!view)
        return 0;
    int result = -1;
    if (capacity > MAX_FAILURES)
        capacity = MAX_FAILURES;
    // Readers must never delay an input transaction. Retry if a write overlaps.
    for (int attempt = 0; attempt < 8; ++attempt) {
        LONG before = view->version;
        MemoryBarrier();
        if (!(before & 1)) {
            DWORD count = 0;
            while (count < capacity && view->failures[count].word) {
                out[count] = view->failures[count];
                ++count;
            }
            MemoryBarrier();
            if (before == view->version) {
                result = (int)count;
                break;
            }
        }
        Sleep(1);
    }
    UnmapViewOfFile((const void *)view);
    return result;
}
