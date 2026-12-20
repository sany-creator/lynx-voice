#pragma once
#include <windows.h>
#include "protocol.h"
#ifdef __cplusplus
extern "C" {
#endif
// 1 = TSF owns the session, 0 = no active TIP, -1 = rejected/failed.
// Only 0 permits a single final-only fallback.
int lv_begin(DWORD pid, DWORD tid);
int lv_write(wchar_t op, const wchar_t *text);
void lv_close(void);
HRESULT lv_error(void);
DWORD lv_operation(void);
DWORD lv_reason(void);
void lv_reset_error(void);
#ifdef __cplusplus
}
#endif
