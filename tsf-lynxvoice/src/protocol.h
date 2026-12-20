#pragma once
// One local connection per utterance. Each message is one UTF-16 opcode
// followed by 0..8192 code units, with no terminator. Acks are HRESULTs.
#define LV_PIPE_PATH L"\\\\.\\pipe\\LynxVoice.TSF.v1.%lu.%lu"
#define LV_LIMIT 8192
#define LV_BEGIN L'B'
#define LV_UPDATE L'U'
#define LV_COMMIT L'F'
#define LV_CANCEL L'C'
