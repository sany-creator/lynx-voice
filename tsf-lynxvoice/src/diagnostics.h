#pragma once
#include <windows.h>
#include <wchar.h>

// Optional, out-of-band status for one paired connection. The pipe's HRESULT
// framing stays compatible with already running hosts. Values are advisory
// only: no delivery or retry decisions may depend on this mapping.
enum LVReason {
    LV_UNKNOWN = 0, LV_PAIRED, LV_FOCUS_LOST, LV_NO_CONTEXT, LV_CONTEXT_CHANGED,
    LV_COMPOSITION_ENDED, LV_IDLE_TIMEOUT, LV_READ_FAILED, LV_INVALID_FRAME,
    LV_ACK_FAILED, LV_DEACTIVATED
};
enum LVOperation {
    LV_NONE = 0, LV_CONNECT, LV_SEND, LV_WAIT, LV_RECEIVE, LV_EDITOR, LV_TIMEOUT
};
static inline void lv_trace_name(wchar_t *name, DWORD broker, DWORD pid, DWORD tid) {
    swprintf_s(name, 128, L"Local\\LynxVoice.TsfTrace.v1.%lu.%lu.%lu", broker, pid, tid);
}

// On a terminated composition, keep the v1 reason in the low byte. Only
// categorical facts leave the editor. No addresses, key codes or document data.
enum LVSource {
    LV_SOURCE_UNKNOWN, LV_SOURCE_HOST, LV_SOURCE_CHROMIUM, LV_SOURCE_RICHEDIT,
    LV_SOURCE_WINDOWS, LV_SOURCE_IME, LV_SOURCE_OTHER, LV_SOURCE_SELF
};
enum LVPhase {
    LV_PHASE_IDLE = 1, LV_PHASE_SESSION, LV_PHASE_START, LV_PHASE_TEXT,
    LV_PHASE_SELECTION, LV_PHASE_END, LV_PHASE_VERIFY
};
enum LVRangeState {
    LV_RANGE_UNKNOWN, LV_RANGE_ALIGNED, LV_RANGE_EMPTY, LV_RANGE_MISMATCH
};
#define LV_REASON_BASE(value) ((value) & 255u)
#define LV_REASON_SOURCE(value) (((value) >> 8) & 7u)
#define LV_REASON_PHASE(value) (((value) >> 11) & 7u)
#define LV_REASON_RANGE(value) (((value) >> 14) & 3u)
#define LV_REASON_DELAY(value) (((value) >> 16) & 2047u)
#define LV_REASON_FOCUS(value) (((value) >> 27) & 3u)
#define LV_REASON_OUTER(value) (((value) >> 29) & 7u)
