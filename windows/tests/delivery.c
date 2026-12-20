// Use a separate mapping so this test never touches a running user's session.
#define LV_DELIVERY_NAME L"Local\\LynxVoice.Tests.Delivery.v3"
#include "../../crates/voice-daemon/src/windows/delivery.c"
#include <stdio.h>

static DWORD64 failure_word(DWORD i) {
    return 0x8007006D40000000ULL | i;
}
int main(int argc, char **argv) {
    if (argc == 2) {
        DWORD last = strtoul(argv[1], NULL, 10);
        Failure entries[MAX_FAILURES];
        int count = delivery_failures(entries, MAX_FAILURES);
        if (delivery_read() != 0x80000000ULL || count != (int)min(MAX_FAILURES, last))
            return 1;
        for (int i = 0; i < count; ++i) {
            Failure f = entries[i];
            if (f.word != failure_word(last - i) || !f.local.wYear ||
                f.sequence != (last - i) * 2 - 1 || f.operation != 3 || f.reason != 4)
                return 2;
        }
        return 0;
    }
    wchar_t exe[MAX_PATH];
    DWORD n = GetModuleFileNameW(NULL, exe, MAX_PATH);
    if (!n || n >= MAX_PATH)
        return 2;
    for (DWORD i = 1; i <= MAX_FAILURES + 2; ++i) {
        delivery_write(0, FALSE, 0, 0);
        delivery_write(failure_word(i), TRUE, 3, 4);
        delivery_write(0, FALSE, 0, 0);
        delivery_write(0x80000000ULL, FALSE, 0, 0);
        if (i != 1 && i != MAX_FAILURES + 2)
            continue;
        STARTUPINFOW si = {.cb = sizeof(si)};
        PROCESS_INFORMATION pi = {0};
        wchar_t cmd[64];
        swprintf_s(cmd, 64, L"reader %lu", i);
        if (!CreateProcessW(exe, cmd, NULL, NULL, FALSE, CREATE_NO_WINDOW, NULL, NULL, &si, &pi))
            return 3;
        DWORD result = 1;
        if (WaitForSingleObject(pi.hProcess, 5000) == WAIT_OBJECT_0)
            GetExitCodeProcess(pi.hProcess, &result);
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
        if (result != 0)
            return 4;
    }
    puts("Failure history: success retention, ordering and capacity OK");
    return 0;
}
